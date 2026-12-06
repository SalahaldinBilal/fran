//! Git through Fran's own connections, against real servers. Only the jump host's port is published, so the git server
//! is reached through it: over ssh with a key from the vault, or over http through a proxy Fran runs for the one git
//! command. A WireGuard server serves git on its tunnel address only. Signing is checked with git's own
//! `verify-commit`. Needs `fran-git`, which is built here, and `fran-vpn` for the VPN case.

use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use fran_lib::connections::{PASSPHRASE_SLOT, PASSWORD_SLOT, PRIVATE_KEY_SLOT, SecretOwner};
use fran_lib::forge::accounts::AccountStore;
use fran_lib::git::SharedHelper;
use fran_lib::git::remote::{Asks, LoginSources, RemoteEvent, asked, asking, window_prompts};
use fran_lib::git::ssh_host::SshHosts;
use fran_lib::git::transport::{SignatureCheck, Transport, check_signature};
use git_engine::commit::{CommitOptions, Picked};
use git_engine::helper::{Credential, CredentialQuery, HelperHandler};
use fran_lib::git_store::RepositoryStore;
use fran_lib::ssh::keys::{KeyAlgorithm, generate};
use fran_lib::ssh::known_hosts::KnownHosts;
use fran_lib::ssh_store::SshStore;
use fran_lib::vault::Vault;
use fran_lib::vpn::manager::{self as vpn_manager, VpnManager};
use fran_lib::vpn::wireguard;
use fran_lib::vpn_store::VpnStore;
use git_engine::helper::Signing;
use git_engine::remotes::{PushOptions, clone_into};
use git_engine::run::Cancel;
use git_engine::{Checkout, Git};
use libtest_mimic::{Failed, Trial};
use russh::keys::ssh_key::LineEnding;
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use testcontainers::{Container, GenericImage, ImageExt, core::IntoContainerPort, core::WaitFor, runners::SyncRunner};

use crate::support::TestResult;

const ROOT_PASSWORD: &str = "fran-e2e";
const CASE_TIMEOUT: Duration = Duration::from_secs(150);
const READY_TIMEOUT: Duration = Duration::from_secs(180);
const VPN_ADDRESS: &str = "10.99.0.1";

// Root logs in with a password and forwarding is on, which a real server should never allow. Fine for a throwaway container.
const JUMP: &str = "apk add --no-cache openssh >/dev/null \
    && ssh-keygen -A \
    && echo 'root:fran-e2e' | chpasswd \
    && exec /usr/sbin/sshd -D -e -o PermitRootLogin=yes -o PasswordAuthentication=yes -o AllowTcpForwarding=yes";

/// A bare repository with one commit at /srv/app.git, served over http by `git http-backend` as the `git` user, on
/// `$HTTP_ADDRESS`.
const GIT_SERVER: &str = "apk add --no-cache git git-daemon busybox-extras >/dev/null \
    && adduser -D -s /bin/sh git \
    && echo 'git:unused-password' | chpasswd \
    && git config --system safe.directory '*' \
    && git init --quiet --bare -b main /srv/app.git \
    && git -C /srv/app.git config http.receivepack true \
    && git clone --quiet /srv/app.git /tmp/seed 2>/dev/null \
    && printf 'seeded\\n' > /tmp/seed/README \
    && git -C /tmp/seed add README \
    && git -C /tmp/seed -c user.name=Lab -c user.email=lab@example.com commit --quiet -m seed \
    && git -C /tmp/seed push --quiet origin HEAD:main \
    && chown -R git:git /srv \
    && mkdir -p /www/cgi-bin \
    && printf '#!/bin/sh\\nexport GIT_PROJECT_ROOT=/srv GIT_HTTP_EXPORT_ALL=1 REMOTE_USER=lab\\nexec /usr/libexec/git-core/git-http-backend\\n' > /www/cgi-bin/git \
    && chmod 755 /www/cgi-bin/git";

/// The git server over ssh too, logging in the `git` user with `$AUTHORIZED_KEY` only.
fn gitbox_script() -> String {
    format!(
        "apk add --no-cache openssh >/dev/null && ssh-keygen -A && {GIT_SERVER} \
        && mkdir -p /home/git/.ssh && printf '%s\\n' \"$AUTHORIZED_KEY\" > /home/git/.ssh/authorized_keys \
        && chmod 700 /home/git/.ssh && chmod 600 /home/git/.ssh/authorized_keys && chown -R git:git /home/git/.ssh \
        && busybox-extras httpd -p 8080 -h /www -u git \
        && exec /usr/sbin/sshd -D -e -o PasswordAuthentication=no -o AllowTcpForwarding=yes"
    )
}

fn wireguard_script() -> String {
    format!(
        "apk add --no-cache wireguard-tools iproute2 >/dev/null && {GIT_SERVER} \
        && printf '%s' \"$SERVER_KEY\" > /server.key \
        && ip link add wg0 type wireguard \
        && wg set wg0 listen-port 51820 private-key /server.key peer \"$CLIENT_PUBLIC\" allowed-ips 10.99.0.2/32 \
        && ip address add 10.99.0.1/24 dev wg0 \
        && ip link set wg0 up \
        && busybox-extras httpd -p {VPN_ADDRESS}:8080 -h /www -u git \
        && echo wireguard-ready \
        && exec sleep infinity"
    )
}

struct VpnLab {
    host: String,
    port: u16,
    server_public: String,
    client_private: String,
    _container: Container<GenericImage>,
}

pub struct Lab {
    jump_host: String,
    jump_port: u16,
    gitbox: String,
    /// The key the git server lets in, as OpenSSH text.
    key_private: String,
    key_public: String,
    fran_git: PathBuf,
    vpn: Result<VpnLab, String>,
    _containers: Vec<Container<GenericImage>>,
    _docker: crate::docker::DockerHost,
}

/// `fran-git` is another package's binary, so it's built here into the same target folder. The test runs from a
/// folder somewhere under the profile's, which holds it.
fn build_fran_git() -> Result<PathBuf, String> {
    let built = Command::new(env!("CARGO")).args(["build", "--quiet", "-p", "git-helper"]).status().map_err(|error| format!("Couldn't run cargo: {error}"))?;
    if !built.success() {
        return Err("cargo couldn't build fran-git".to_string());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let name = format!("fran-git{}", std::env::consts::EXE_SUFFIX);
    exe.ancestors().map(|dir| dir.join(&name)).find(|path| path.is_file()).ok_or_else(|| format!("{name} wasn't found above {}", exe.display()))
}

fn start_vpn() -> Result<VpnLab, String> {
    let (server_private, server_public) = wireguard::generate();
    let (client_private, client_public) = wireguard::generate();
    let container = GenericImage::new("alpine", "3.22")
        .with_exposed_port(51820.udp())
        .with_wait_for(WaitFor::message_on_stdout("wireguard-ready"))
        .with_env_var("SERVER_KEY", server_private.as_str())
        .with_env_var("CLIENT_PUBLIC", client_public)
        .with_cmd(["sh", "-c", &wireguard_script()])
        .with_privileged(true)
        .with_label("fran-e2e", "git")
        .with_startup_timeout(READY_TIMEOUT)
        .start()
        .map_err(|error| format!("The WireGuard git server didn't start: {error}"))?;
    let port = container.get_host_port_ipv4(51820.udp()).map_err(|error| format!("No mapped port: {error}"))?;
    let host = crate::vpn::lab_host(&container)?;
    Ok(VpnLab { host, port, server_public, client_private: client_private.to_string(), _container: container })
}

fn start_lab() -> Result<Lab, String> {
    let fran_git = build_fran_git()?;
    let docker = crate::docker::prepare()?;
    let id = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let network = format!("fran-e2e-git-{id}");
    let key = generate(KeyAlgorithm::Ed25519, "git-lab").map_err(|error| error.message)?;
    let key_public = key.public_key().to_openssh().map_err(|error| error.to_string())?;
    let key_private = key.to_openssh(LineEnding::LF).map_err(|error| error.to_string())?.to_string();

    let gitbox = format!("fran-e2e-gitbox-{id}");
    let jump = GenericImage::new("alpine", "3.20")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd(["sh", "-c", JUMP])
        .with_network(network.clone())
        .with_container_name(format!("fran-e2e-gitjump-{id}"))
        .with_label("fran-e2e", "git")
        .with_startup_timeout(READY_TIMEOUT)
        .start()
        .map_err(|error| format!("The jump host didn't start: {error}"))?;
    let server = GenericImage::new("alpine", "3.20")
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd(["sh", "-c", &gitbox_script()])
        .with_env_var("AUTHORIZED_KEY", key_public.clone())
        .with_network(network.clone())
        .with_container_name(&gitbox)
        .with_label("fran-e2e", "git")
        .with_startup_timeout(READY_TIMEOUT)
        .start()
        .map_err(|error| format!("The git server didn't start: {error}"))?;
    let jump_host = match jump.get_host().map_err(|error| error.to_string())?.to_string() {
        host if host == "localhost" => "127.0.0.1".to_string(),
        host => host,
    };
    let jump_port = jump.get_host_port_ipv4(22).map_err(|error| error.to_string())?;
    let vpn = start_vpn();
    if let Err(error) = &vpn {
        eprintln!("\nThe WireGuard git server isn't available, its case will fail:\n  {error}\n");
    }
    Ok(Lab { jump_host, jump_port, gitbox, key_private, key_public, fran_git, vpn, _containers: vec![jump, server], _docker: docker })
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("fran-e2e").join(format!("git-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Fran's stores for one case, in a folder of its own, with a saved jump host (root with a password) and the git
/// server behind it (`git` with a key in the vault).
struct Fixture {
    dir: PathBuf,
    git: Arc<Git>,
    vault: Arc<Vault>,
    ssh_store: Arc<SshStore>,
    repositories: Arc<RepositoryStore>,
    accounts: Arc<AccountStore>,
    known_hosts: Arc<KnownHosts>,
    helper: Arc<SharedHelper>,
    asks: Arc<Asks>,
    /// Every question the window got, in order.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    async fn new(lab: &Lab, name: &str, vault: Option<Arc<Vault>>) -> TestResult<Self> {
        let dir = scratch(name);
        let vault = vault.unwrap_or_else(|| Arc::new(Vault::for_tests(dir.join("secrets.vault"))));
        vault.set(&SecretOwner::Key("k1".into()).secret_id(PRIVATE_KEY_SLOT), &lab.key_private)?;
        let ssh_store = Arc::new(SshStore::load(dir.join("ssh.json")));
        let file = json!({
            "version": 1,
            "hosts": [
                { "id": "jump", "label": "Jump", "host": lab.jump_host, "port": lab.jump_port, "identityId": "root" },
                { "id": "gitbox", "label": "Git server", "host": lab.gitbox, "port": 22, "identityId": "git", "jumps": ["jump"] }
            ],
            "identities": [
                { "id": "root", "label": "root", "user": "root", "auth": { "kind": "password" } },
                { "id": "git", "label": "git", "user": "git", "auth": { "kind": "key", "keyId": "k1" } }
            ],
            "keys": [{ "id": "k1", "label": "Lab key", "algorithm": "ed25519", "publicKey": lab.key_public, "fingerprint": "", "storage": { "kind": "vault" }, "created": 0 }],
            "proxies": [], "forwards": [], "groupOrder": []
        });
        ssh_store.update(|saved| {
            *saved = serde_json::from_value(file)?;
            Ok(())
        })?;
        let fixture = Self {
            git: Git::find(&[]).await?,
            repositories: Arc::new(RepositoryStore::load(dir.join("repositories.json"))),
            accounts: Arc::new(AccountStore::load(dir.join("git_accounts.json"))),
            known_hosts: Arc::new(KnownHosts::load(dir.join("known_hosts.json"))),
            helper: Arc::new(SharedHelper::at(lab.fran_git.clone())),
            asked: Arc::default(),
            asks: Arc::new(Asks::default()),
            dir,
            vault,
            ssh_store,
        };
        Ok(fixture.with_new_transport())
    }

    /// A new `Transport`, so no connection from before is kept.
    fn with_new_transport(mut self) -> Self {
        let transport = Arc::new(Transport::new(self.ssh_store.clone(), self.vault.clone(), self.known_hosts.clone()));
        let logins = LoginSources { accounts: self.accounts.clone(), vault: self.vault.clone(), repositories: self.repositories.clone(), transport };
        self.asks = Arc::new(Asks::with_logins(self.helper.clone(), logins));
        self
    }

    fn save_repository(&self, id: &str, through: Option<Value>) -> TestResult {
        let repository = serde_json::from_value(json!({ "id": id, "name": id, "connectThrough": through }))?;
        self.repositories.update(|file| {
            file.repositories.retain(|known| known.id != id);
            file.repositories.push(repository);
            Ok(())
        })?;
        Ok(())
    }

    fn save_jump_password(&self) -> TestResult {
        self.vault.set(&SecretOwner::Identity("root".into()).secret_id(PASSWORD_SLOT), ROOT_PASSWORD)?;
        Ok(())
    }

    /// Answers like a user who trusts every host key and knows the jump host's password.
    fn window(&self) -> Channel<RemoteEvent> {
        let (asks, asked) = (Arc::downgrade(&self.asks), self.asked.clone());
        Channel::new(move |body| {
            if let InvokeResponseBody::Json(json) = body
                && let Ok(event) = serde_json::from_str::<Value>(&json)
                && event["kind"] == "ask"
            {
                let prompt = event["prompt"].as_str().unwrap_or_default().to_string();
                let answer = if event["ask"] == "yesNo" { "yes" } else { ROOT_PASSWORD };
                asked.lock().unwrap().push(prompt);
                if let (Some(asks), Some(id)) = (asks.upgrade(), event["id"].as_u64()) {
                    asks.answer(id, Some(answer.to_string()));
                }
            }
            Ok(())
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// Clones with the window answering, or as background work that may ask nothing.
    async fn clone(&self, url: &str, repository: Option<&str>, interactive: bool) -> TestResult<PathBuf> {
        let into = self.dir.join(format!("clone-{}", uuid::Uuid::new_v4().simple()));
        let events = interactive.then(|| self.window());
        let access = self.asks.access(url, repository);
        asked(&self.asks, events, Cancel::default(), access, async |asking| clone_into(&self.git, url, &into, asking, |_| {}).await).await?;
        Ok(into)
    }

    /// Commits a file on a new branch and pushes it through Fran, then fetches it back through Fran.
    async fn push_new_branch(&self, folder: &Path, url: &str, repository: &str) -> TestResult<String> {
        let branch = format!("e2e-{}", uuid::Uuid::new_v4().simple());
        std::fs::write(folder.join(format!("{branch}.txt")), "pushed through Fran\n")?;
        for args in [vec!["switch", "--quiet", "-c", &branch], vec!["add", "--all"], vec!["-c", "user.name=E2E", "-c", "user.email=e2e@example.com", "commit", "--quiet", "-m", "pushed"]] {
            self.git.command(folder).args(args).run().await?;
        }
        let checkout = Checkout::open(self.git.clone(), folder).await?;
        // The app's checkouts are always followed. This one reads its branch once.
        checkout.refresh().await?;
        let options = PushOptions { remote: Some("origin".to_string()), ..PushOptions::default() };
        checkout.push(options, asking(&self.asks, Some(self.window()), Cancel::default(), self.asks.access(url, Some(repository))).await?, |_| {}).await?;

        let fresh = self.clone(url, Some(repository), false).await?;
        let checkout = Checkout::open(self.git.clone(), &fresh).await?;
        let mine = self.git.command(folder).args(["rev-parse", "HEAD"]).text().await?;
        let theirs = checkout.command().args(["rev-parse", &format!("origin/{branch}")]).text().await?;
        assert_eq!(mine.trim(), theirs.trim(), "the server has the pushed commit");
        Ok(branch)
    }
}

/// Without carriage returns, since the computer's own `core.autocrlf` applies to the clones.
fn read(folder: &Path, file: &str) -> String {
    std::fs::read_to_string(folder.join(file)).unwrap_or_default().replace("\r\n", "\n")
}

fn host_key_questions(asked: &[String]) -> usize {
    asked.iter().filter(|prompt| prompt.contains("authenticity of host")).count()
}

async fn ssh_clone_and_push_go_through_the_saved_host_and_its_jump(lab: &Lab) -> TestResult {
    let fixture = Fixture::new(lab, "ssh", None).await?;
    fixture.save_repository("r1", None)?;
    let url = format!("ssh://git@{}/srv/app.git", lab.gitbox);
    let folder = fixture.clone(&url, Some("r1"), true).await?;
    assert_eq!(read(&folder, "README"), "seeded\n");
    let asked = fixture.asked();
    assert_eq!(host_key_questions(&asked), 2, "the jump host's key and the git server's: {asked:?}");
    assert_eq!(asked.iter().filter(|prompt| prompt.contains("assword")).count(), 1, "the jump host's password: {asked:?}");

    fixture.push_new_branch(&folder, &url, "r1").await?;
    assert_eq!(fixture.asked().len(), asked.len(), "the push and the fetch after it reused the connection: {:?}", fixture.asked());
    Ok(())
}

async fn work_nobody_started_never_asks_and_says_what_is_missing(lab: &Lab) -> TestResult {
    let fixture = Fixture::new(lab, "background", None).await?;
    let url = format!("ssh://git@{}/srv/app.git", lab.gitbox);

    let refused = fixture.clone(&url, None, false).await.err().ok_or("logged in without the jump host's password")?;
    assert!(refused.to_string().contains("is needed"), "{refused}");

    fixture.save_jump_password()?;
    let refused = fixture.clone(&url, None, false).await.err().ok_or("cloned past an unknown host key")?;
    assert!(refused.to_string().contains("Fetch by hand once"), "{refused}");
    assert!(fixture.asked().is_empty());

    // Trusts both host keys by hand, then starts over without the connection that's kept.
    fixture.clone(&url, None, true).await?;
    assert_eq!(host_key_questions(&fixture.asked()), 2, "{:?}", fixture.asked());
    let fixture = fixture.with_new_transport();
    let folder = fixture.clone(&url, None, false).await?;
    assert_eq!(read(&folder, "README"), "seeded\n");
    Ok(())
}

async fn an_http_remote_goes_through_the_repositorys_ssh_host(lab: &Lab) -> TestResult {
    let fixture = Fixture::new(lab, "http-ssh", None).await?;
    fixture.save_repository("r1", Some(json!({ "kind": "sshHost", "id": "jump" })))?;
    let url = format!("http://{}:8080/cgi-bin/git/app.git", lab.gitbox);

    let unreachable = fixture.clone(&url, None, false).await;
    assert!(unreachable.is_err(), "the git server's name only resolves behind the jump host");

    // Git only hears that the proxy refused, so the error says what Fran was missing.
    let refused = fixture.clone(&url, Some("r1"), false).await.err().ok_or("the proxy logged in without the jump host's password")?.to_string();
    assert!(refused.contains("Couldn't connect through") && refused.contains("is needed"), "{refused}");
    fixture.save_jump_password()?;

    let folder = fixture.clone(&url, Some("r1"), true).await?;
    assert_eq!(read(&folder, "README"), "seeded\n");
    assert_eq!(host_key_questions(&fixture.asked()), 1, "only the jump host is logged in to: {:?}", fixture.asked());
    fixture.push_new_branch(&folder, &url, "r1").await?;
    Ok(())
}

async fn an_http_remote_goes_through_the_repositorys_vpn(lab: &Lab) -> TestResult {
    let vpn = lab.vpn.as_ref().map_err(|error| error.clone())?;
    static MANAGER: OnceLock<(Arc<Vault>, Arc<VpnStore>)> = OnceLock::new();
    let (vault, store) = MANAGER.get_or_init(|| {
        let dir = scratch("vpn-manager");
        let vault = Arc::new(Vault::for_tests(dir.join("secrets.vault")));
        let store = Arc::new(VpnStore::load(dir.join("vpn.json")));
        vpn_manager::install(VpnManager::new(store.clone(), vault.clone()));
        (vault, store)
    });
    let profile = json!({
        "id": "wg", "label": "Lab", "kind": "wireGuard",
        "remotes": [{ "host": vpn.host, "port": vpn.port, "proto": "udp" }],
        "wireGuard": { "peerPublicKey": vpn.server_public, "allowedIps": ["10.99.0.0/24"], "addresses": ["10.99.0.2/24"] }
    });
    store.update(|file| {
        file.profiles = vec![serde_json::from_value(profile)?];
        Ok(())
    })?;
    vault.set(&SecretOwner::Vpn("wg".into()).secret_id(PRIVATE_KEY_SLOT), &vpn.client_private)?;

    let fixture = Fixture::new(lab, "http-vpn", Some(vault.clone())).await?;
    fixture.save_repository("r1", Some(json!({ "kind": "vpn", "id": "wg" })))?;
    let url = format!("http://{VPN_ADDRESS}:8080/cgi-bin/git/app.git");
    let folder = fixture.clone(&url, Some("r1"), true).await?;
    assert_eq!(read(&folder, "README"), "seeded\n");
    fixture.push_new_branch(&folder, &url, "r1").await?;
    assert!(fixture.asked().is_empty(), "{:?}", fixture.asked());
    Ok(())
}

/// Git asks Fran to sign, and git itself then accepts the signature with an allowed signers file.
async fn commits_signed_with_a_vault_key_pass_gits_own_check(lab: &Lab) -> TestResult {
    let fixture = Fixture::new(lab, "signing", None).await?;
    let repo = fixture.dir.join("repo");
    std::fs::create_dir_all(&repo)?;
    let nothing = fixture.dir.join("no-config");
    let git = |args: &[&str]| fixture.git.command(&repo).env("GIT_CONFIG_GLOBAL", &nothing).env("GIT_CONFIG_SYSTEM", &nothing).args(args.to_vec());
    git(&["init", "--quiet", "-b", "main"]).run().await?;
    for (name, value) in [("user.name", "E2E"), ("user.email", "e2e@example.com")] {
        git(&["config", name, value]).run().await?;
    }

    let transport = Transport::new(fixture.ssh_store.clone(), fixture.vault.clone(), fixture.known_hosts.clone());
    let server = fixture.helper.get().await?;
    let (public_key, signer) = transport.signer("k1");
    let signing = Signing { server: server.clone(), public_key, signer };
    git(&["commit", "--quiet", "--allow-empty", "-m", "signed"]).signed_by(signing).run().await?;

    let allowed = fixture.dir.join("allowed_signers");
    std::fs::write(&allowed, format!("e2e@example.com namespaces=\"git\" {}\n", lab.key_public))?;
    let allowed = allowed.to_string_lossy().replace('\\', "/");
    let verified = git(&["-c", &format!("gpg.ssh.allowedSignersFile={allowed}"), "verify-commit", "HEAD"]).output().await?;
    assert!(verified.status.success(), "git refused the signature: {}", verified.stderr);
    let status = git(&["-c", &format!("gpg.ssh.allowedSignersFile={allowed}"), "log", "-1", "--format=%G?"]).text().await?;
    assert_eq!(status.trim(), "G");

    let checkout = Checkout::open(fixture.git.clone(), &repo).await?;
    let head = git(&["rev-parse", "HEAD"]).text().await?;
    let signature = checkout.commit_signature(head.trim()).await?.ok_or("no signature read")?;
    assert!(matches!(check_signature(&signature, &fixture.ssh_store.snapshot()?), SignatureCheck::Good { key: Some(name), .. } if name == "Lab key"));

    // A key file with a passphrase that isn't saved fails the commit instead of asking or leaving it unsigned.
    let locked = generate(KeyAlgorithm::Ed25519, "locked")?;
    let encrypted = locked.encrypt(&mut rand::rng(), "open sesame")?.to_openssh(LineEnding::LF)?;
    let key_file = fixture.dir.join("locked_key");
    std::fs::write(&key_file, encrypted.as_bytes())?;
    let public = locked.public_key().to_openssh()?;
    let key_path = key_file.to_string_lossy().into_owned();
    fixture.ssh_store.update(|file| {
        file.keys.push(serde_json::from_value(json!({ "id": "k2", "label": "Locked key", "algorithm": "ed25519", "publicKey": public, "fingerprint": "", "storage": { "kind": "file", "path": key_path }, "created": 0 }))?);
        Ok(())
    })?;
    let (public_key, signer) = transport.signer("k2");
    let refused = git(&["commit", "--quiet", "--allow-empty", "-m", "locked"]).signed_by(Signing { server: server.clone(), public_key: public_key.clone(), signer }).run().await;
    let message = refused.err().ok_or("signed without the passphrase")?.to_string();
    assert!(message.contains("needs its passphrase"), "{message}");

    fixture.vault.set(&SecretOwner::Key("k2".into()).secret_id(PASSPHRASE_SLOT), "open sesame")?;
    let (public_key, signer) = transport.signer("k2");
    git(&["commit", "--quiet", "--allow-empty", "-m", "unlocked"]).signed_by(Signing { server, public_key, signer }).run().await?;
    Ok(())
}

/// Answers a running git on the host the way a person and Fran's editor would.
struct OnTheHost {
    edited: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl HelperHandler for OnTheHost {
    async fn password(&self, prompt: String) -> Option<zeroize::Zeroizing<String>> {
        prompt.contains("Password for the test").then(|| zeroize::Zeroizing::new("typed in Fran".to_string()))
    }

    async fn credential(&self, query: CredentialQuery) -> Option<Credential> {
        (query.host == "git.example.com").then(|| Credential { username: "me".into(), password: zeroize::Zeroizing::new("token".to_string()) })
    }

    async fn edit(&self, name: String, text: String) -> Option<String> {
        self.edited.lock().unwrap().push(name);
        Some(text.replacen("pick", "drop", 1))
    }
}

/// A repository in a folder on the git server, opened through its saved host: git runs there, files go over SFTP, and
/// git's questions, editor and signing come back to Fran over a port the server forwards. The server has no bash, so
/// the helper script talks through busybox's `nc`.
async fn a_repository_on_an_ssh_host_works_there(lab: &Lab) -> TestResult {
    let fixture = Fixture::new(lab, "on-host", None).await?;
    fixture.save_jump_password()?;
    let transport = Arc::new(Transport::new(fixture.ssh_store.clone(), fixture.vault.clone(), fixture.known_hosts.clone()));
    let hosts = Arc::new(SshHosts::new(transport.clone(), fixture.helper.clone(), fixture.ssh_store.clone()));
    let prompts = window_prompts(&fixture.asks, Some(fixture.window()));
    let remote = hosts.host("gitbox", prompts.as_ref()).await?;
    assert_eq!(host_key_questions(&fixture.asked()), 2, "both host keys, asked once: {:?}", fixture.asked());
    let git = Git::on_ssh(remote).await?;

    let folder_there = format!("/home/git/work-{}", uuid::Uuid::new_v4().simple());
    let folder = git_engine::remote::path_on("gitbox", &folder_there);
    let cloned = asked(&fixture.asks, Some(fixture.window()), Cancel::default(), Default::default(), async |asking| clone_into(&git, "/srv/app.git", &folder, asking, |_| {}).await).await;
    cloned?;
    let checkout = Checkout::open(git.clone(), &folder).await?;
    assert_eq!(checkout.root(), folder.as_path());
    for (name, value) in [("user.name", "E2E"), ("user.email", "e2e@example.com")] {
        checkout.command().args(["config", name, value]).run().await?;
    }
    assert_eq!(git_engine::fs::read_to_string(folder.join("README"))?, "seeded\n", "read over SFTP");

    // A signed commit of a file written over SFTP, signed by Fran with the vault key and checked by git there.
    git_engine::fs::write(folder.join("notes.txt"), "written from Fran\n")?;
    checkout.refresh().await?;
    let server = fixture.helper.get().await?;
    let (public_key, signer) = transport.signer("k1");
    checkout.sign_with(Some(Signing { server: server.clone(), public_key, signer }));
    let picked = Picked { whole: vec![b"notes.txt".to_vec()], parts: Vec::new() };
    checkout.commit(CommitOptions { message: "signed on the host".into(), amend: false, sign_off: false, skip_hooks: false }, picked).await?;
    checkout.sign_with(None);
    git_engine::fs::write(folder.join(".git/allowed_signers"), format!("e2e@example.com namespaces=\"git\" {}\n", lab.key_public))?;
    let verified = checkout.command().args(["-c", "gpg.ssh.allowedSignersFile=.git/allowed_signers", "log", "-1", "--format=%G?"]).text().await?;
    assert_eq!(verified.trim(), "G", "git on the host accepts the signature");

    // A password prompt and a credential, asked of the window through the helper.
    let handler = Arc::new(OnTheHost { edited: Mutex::new(Vec::new()) });
    let session = server.session(handler.clone())?.with_credentials();
    let typed = checkout.command().config("alias.ask", "!\"$GIT_ASKPASS\" 'Password for the test: '").arg("ask").helper(&session).text().await?;
    assert_eq!(typed.trim(), "typed in Fran");
    let filled = checkout.command().args(["credential", "fill"]).stdin(b"protocol=https\nhost=git.example.com\n\n".to_vec()).helper(&session).text().await?;
    assert!(filled.contains("username=me") && filled.contains("password=token"), "{filled}");
    drop(session);

    // The rebase plan goes through Fran's editor, which drops the commit.
    let session = server.session(handler.clone())?.with_editor();
    checkout.command().args(["rebase", "--interactive", "HEAD~1"]).helper(&session).run().await?;
    assert_eq!(*handler.edited.lock().unwrap(), ["git-rebase-todo"]);
    assert!(!git_engine::fs::exists(folder.join("notes.txt")), "the dropped commit's file is gone");
    drop(session);

    // A run that's stopped stops git on the host too.
    let slow = checkout.command().config("alias.slow", "!sleep 2; touch stopped.txt").arg("slow");
    assert!(tokio::time::timeout(Duration::from_millis(800), slow.run()).await.is_err());
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!git_engine::fs::exists(folder.join("stopped.txt")), "git kept running on the host after it was stopped");

    checkout.close().await;
    git_engine::fs::remove_dir_all(&folder)?;
    Ok(())
}

type LabCase = for<'a> fn(&'a Lab) -> Pin<Box<dyn Future<Output = TestResult> + 'a>>;

macro_rules! lab_cases {
    ($($name:ident),* $(,)?) => {
        vec![$((stringify!($name), (|lab| Box::pin($name(lab))) as LabCase)),*]
    };
}

fn cases() -> Vec<(&'static str, LabCase)> {
    lab_cases![
        ssh_clone_and_push_go_through_the_saved_host_and_its_jump,
        work_nobody_started_never_asks_and_says_what_is_missing,
        an_http_remote_goes_through_the_repositorys_ssh_host,
        an_http_remote_goes_through_the_repositorys_vpn,
        commits_signed_with_a_vault_key_pass_gits_own_check,
        a_repository_on_an_ssh_host_works_there,
    ]
}

fn run(lab: &Result<Arc<Lab>, String>, case: LabCase) -> Result<(), Failed> {
    let lab = lab.as_ref().map_err(|error| Failed::from(format!("the git lab isn't available: {error}")))?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(Failed::from)?;
    runtime.block_on(async {
        match tokio::time::timeout(CASE_TIMEOUT, case(lab)).await {
            Ok(result) => result.map_err(|error| Failed::from(error.to_string())),
            Err(_) => Err(Failed::from(format!("didn't finish within {} s", CASE_TIMEOUT.as_secs()))),
        }
    })
}

/// Trials named `git::<case>`. The lab only starts when one of them is selected. Registered after `vpn::trials`,
/// which sets the worker path.
pub fn trials(selected: impl Fn(&str) -> bool, list_only: bool) -> (Vec<Trial>, Option<Arc<Result<Arc<Lab>, String>>>) {
    let cases = cases();
    let wanted = !list_only && cases.iter().any(|(name, _)| selected(&format!("git::{name}")));
    let lab = wanted.then(|| Arc::new(start_lab().map(Arc::new)));
    if let Some(Err(error)) = lab.as_deref() {
        eprintln!("\nThe git lab isn't available, its tests will fail:\n  {error}\n");
    }
    let trials = cases
        .into_iter()
        .map(|(name, case)| {
            let lab = lab.clone();
            Trial::test(format!("git::{name}"), move || match lab {
                Some(lab) => run(&lab, case),
                None => Err(Failed::from("the git lab wasn't started")),
            })
        })
        .collect();
    (trials, lab)
}
