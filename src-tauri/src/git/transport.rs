//! How git reaches remotes with what Fran has: a saved SSH host's login for ssh remotes on its address, and a saved
//! host or VPN carrying the rest. Also signing with a saved key.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use git_engine::helper::{RemoteOutput, RemoteRun, Signer, SshAnswer, SshQuery};
use git_engine::history::CommitSignature;
use russh::ChannelMsg;
use russh::keys::ssh_key::{LineEnding, SshSig};
use russh::keys::{HashAlg, PrivateKey, PublicKey};
use serde::Serialize;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use zeroize::Zeroizing;

use crate::connections::prepare::resolve_slots;
use crate::connections::{PASSPHRASE_SLOT, SecretBag, SecretOwner};
use crate::error::{AppError, AppResult, ErrorDetail};
use crate::git_store::ConnectThrough;
use crate::secrets::fill::Filler;
use crate::ssh::known_hosts::KnownHosts;
use crate::ssh::policy::ChannelPolicy;
use crate::ssh::route::{key_passphrase_slot, load_key_file, load_saved_key};
use crate::ssh::{SshConnection, connect_saved_host, socks};
use crate::ssh_store::{KeyMeta, KeyStorage, SshFile, SshStore};
use crate::vault::Vault;
use crate::vpn::manager::{self as vpn_manager, VpnLease, VpnPlan};

/// How long a connection stays open after its last use, so a fetch with submodules logs in once.
const KEEP_FOR: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const MOST_TRIES: usize = 6;
const DEFAULT_SSH_PORT: u16 = 22;

/// Asks the window for one running git command. None when nobody can answer, like for a background fetch.
#[async_trait]
pub trait Prompts: Send + Sync {
    async fn ask(&self, prompt: String) -> Option<Zeroizing<String>>;
}

enum Pooled {
    Ssh(Arc<SshConnection>),
    Vpn(Arc<VpnLease>),
}

struct Kept {
    pooled: Pooled,
    used: Instant,
}

pub struct Transport {
    ssh_store: Arc<SshStore>,
    vault: Arc<Vault>,
    known_hosts: Arc<KnownHosts>,
    kept: Mutex<HashMap<String, Kept>>,
    /// One login at a time per saved host or VPN, so runs started together share it. A login waiting for an answer
    /// never holds up another host.
    opening: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

/// User, host and port of an ssh address, `ssh://user@host:port/path` or `user@host:path`.
pub fn ssh_address(url: &str) -> Option<(Option<String>, String, u16)> {
    let url = url.trim();
    let authority = match url.split_once("://") {
        Some((scheme, rest)) if matches!(scheme.to_ascii_lowercase().as_str(), "ssh" | "git+ssh" | "ssh+git") => rest.split('/').next()?.to_string(),
        Some(_) => return None,
        None => {
            let (authority, _) = url.split_once(':')?;
            // `C:\repo` and `./a:b` are paths.
            if authority.len() <= 1 || authority.contains(['/', '\\']) {
                return None;
            }
            authority.to_string()
        }
    };
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((user, rest)) => (Some(user.to_string()), rest),
        None => (None, authority.as_str()),
    };
    let (host, port) = match host_port.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        Some((host, rest)) => (host, rest.strip_prefix(':').and_then(|port| port.parse().ok())),
        None => match host_port.rsplit_once(':') {
            Some((host, port)) if url.contains("://") => (host, port.parse().ok()),
            _ => (host_port, None),
        },
    };
    (!host.is_empty()).then(|| (user, host.to_lowercase(), port.unwrap_or(DEFAULT_SSH_PORT)))
}

pub fn is_http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// The saved host that logs in for this address: same address and port, and the identity's user when the address
/// names one. `preferred` wins when it's one of them.
fn saved_host_in(file: &SshFile, user: Option<&str>, host: &str, port: u16, preferred: Option<&str>) -> Option<String> {
    let matches = |saved: &&crate::ssh_store::SshHost| {
        let identity_user = saved.identity_id.as_deref().and_then(|id| file.identity(id)).map(|identity| identity.user.as_str());
        saved.host.trim().eq_ignore_ascii_case(host) && saved.port == port && user.is_none_or(|user| identity_user == Some(user))
    };
    let found: Vec<&crate::ssh_store::SshHost> = file.hosts.iter().filter(matches).collect();
    found.iter().find(|saved| Some(saved.id.as_str()) == preferred).or(found.first()).map(|saved| saved.id.clone())
}

fn secrets_hint(label: &str) -> String {
    format!("{label} is needed. Run this by hand once to type it, or save it in Fran.")
}

impl Transport {
    pub fn new(ssh_store: Arc<SshStore>, vault: Arc<Vault>, known_hosts: Arc<KnownHosts>) -> Self {
        Self { ssh_store, vault, known_hosts, kept: Mutex::new(HashMap::new()), opening: Mutex::new(HashMap::new()) }
    }

    fn opening(&self, key: &str) -> Arc<AsyncMutex<()>> {
        match self.opening.lock() {
            Ok(mut opening) => opening.entry(key.to_string()).or_default().clone(),
            Err(_) => Arc::default(),
        }
    }

    fn preferred(through: Option<&ConnectThrough>) -> Option<&str> {
        match through {
            Some(ConnectThrough::SshHost { id }) => Some(id),
            _ => None,
        }
    }

    fn saved_host(&self, user: Option<&str>, host: &str, port: u16, through: Option<&ConnectThrough>) -> Option<String> {
        let file = self.ssh_store.snapshot().ok()?;
        saved_host_in(&file, user, host, port, Self::preferred(through))
    }

    /// Whether git's ssh should come to Fran for this address.
    pub fn wants_ssh(&self, url: &str, through: Option<&ConnectThrough>) -> bool {
        let Some((user, host, port)) = ssh_address(url) else {
            return false;
        };
        through.is_some() || self.saved_host(user.as_deref(), &host, port, through).is_some()
    }

    /// Runs git's ssh command on Fran's own connection, or sends it back to the system's ssh.
    pub async fn run_ssh(self: &Arc<Self>, query: SshQuery, through: Option<ConnectThrough>, prompts: &dyn Prompts) -> SshAnswer {
        let port = query.port.unwrap_or(DEFAULT_SSH_PORT);
        let Some(host_id) = self.saved_host(query.user.as_deref(), &query.host.to_lowercase(), port, through.as_ref()) else {
            return SshAnswer::Elsewhere { through: through.is_some() };
        };
        let key = format!("ssh:{host_id}");
        let connection = match self.ssh_connection(&host_id, prompts).await {
            Ok(connection) => connection,
            Err(message) => return SshAnswer::Failed(message),
        };
        match self.exec(connection, key, &query).await {
            Ok(run) => SshAnswer::Connected(run),
            Err(error) => SshAnswer::Failed(error.message),
        }
    }

    /// A plain connection for the system's ssh, through the repository's saved host or VPN.
    pub async fn carry(self: &Arc<Self>, host: String, port: u16, through: Option<ConnectThrough>, prompts: &dyn Prompts) -> SshAnswer {
        let Some(through) = through else {
            return SshAnswer::Failed("This repository doesn't connect through anything".to_string());
        };
        match self.open_stream(&through, &host, port, prompts).await {
            Ok(stream) => SshAnswer::Connected(self.relay(stream, through_key(&through))),
            Err(message) => SshAnswer::Failed(message),
        }
    }

    async fn exec(self: &Arc<Self>, connection: Arc<SshConnection>, key: String, query: &SshQuery) -> AppResult<RemoteRun> {
        let channel = connection.target().channel_open_session().await.map_err(|error| AppError::ssh(format!("Couldn't open a channel: {error}")))?;
        if let Some(protocol) = &query.protocol {
            // Servers that don't accept the variable fall back to protocol version 0, which works too.
            let _ = channel.set_env(false, "GIT_PROTOCOL", protocol.clone()).await;
        }
        channel.exec(true, query.command.clone()).await.map_err(|error| AppError::ssh(format!("Couldn't run git on the server: {error}")))?;
        let (mut read, write) = channel.split();
        let input = Box::new(write.make_writer());
        let (sender, output) = mpsc::channel(32);
        let transport = self.clone();
        tauri::async_runtime::spawn(async move {
            let _write = write;
            let _connection = connection;
            let mut code = None;
            while let Some(message) = read.wait().await {
                let sent = match message {
                    ChannelMsg::Data { data } => sender.send(RemoteOutput::Output(data.to_vec())).await,
                    ChannelMsg::ExtendedData { data, ext: 1 } => sender.send(RemoteOutput::Errors(data.to_vec())).await,
                    ChannelMsg::ExitStatus { exit_status } => {
                        code = Some(exit_status);
                        Ok(())
                    }
                    ChannelMsg::Close => break,
                    _ => Ok(()),
                };
                if sent.is_err() {
                    break;
                }
            }
            let _ = sender.send(RemoteOutput::Exit(code.unwrap_or(255))).await;
            transport.used(&key);
        });
        Ok(RemoteRun { input, output })
    }

    fn relay(self: &Arc<Self>, stream: Box<dyn Stream>, key: String) -> RemoteRun {
        let (mut reader, writer) = tokio::io::split(stream);
        let (sender, output) = mpsc::channel(32);
        let transport = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut buffer = vec![0u8; 32 * 1024];
            while let Ok(read) = reader.read(&mut buffer).await {
                if read == 0 || sender.send(RemoteOutput::Output(buffer[..read].to_vec())).await.is_err() {
                    break;
                }
            }
            let _ = sender.send(RemoteOutput::Exit(0)).await;
            transport.used(&key);
        });
        RemoteRun { input: Box::new(writer), output }
    }

    async fn open_stream(self: &Arc<Self>, through: &ConnectThrough, host: &str, port: u16, prompts: &dyn Prompts) -> Result<Box<dyn Stream>, String> {
        match through {
            ConnectThrough::SshHost { id } => {
                let connection = self.ssh_connection(id, prompts).await?;
                let channel = connection
                    .target()
                    .channel_open_direct_tcpip(host.to_string(), u32::from(port), "127.0.0.1", 0)
                    .await
                    .map_err(|error| format!("The SSH host couldn't open a connection to {host}:{port}: {error}"))?;
                Ok(Box::new(Held { stream: channel.into_stream(), _keep: Pooled::Ssh(connection) }))
            }
            ConnectThrough::Vpn { id } => {
                let lease = self.vpn_lease(id, prompts).await?;
                let stream = lease.connect(host, port, vpn_manager::connect_timeout()).await.map_err(|error| format!("Couldn't reach {host}:{port} through the VPN: {error}"))?;
                Ok(Box::new(Held { stream, _keep: Pooled::Vpn(lease) }))
            }
        }
    }

    /// A SOCKS5 proxy for one git run, with a login only that run knows. Stops when dropped. Git only learns that a
    /// connection was refused, so why is kept in `failure` for the run's error.
    pub async fn proxy(self: &Arc<Self>, through: ConnectThrough, prompts: Arc<dyn Prompts>, failure: ProxyFailure) -> io::Result<RunProxy> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
        let port = listener.local_addr()?.port();
        let password = Zeroizing::new(random_hex(16)?);
        let url = Zeroizing::new(format!("socks5h://git:{}@127.0.0.1:{port}", password.as_str()));
        let transport = self.clone();
        let task = tauri::async_runtime::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (transport, through, prompts, password, failure) = (transport.clone(), through.clone(), prompts.clone(), password.clone(), failure.clone());
                tauri::async_runtime::spawn(async move {
                    let Ok(Ok((host, port))) = tokio::time::timeout(Duration::from_secs(10), socks::handshake_with(&mut socket, Some(("git", password.as_str())))).await else {
                        return;
                    };
                    match transport.open_stream(&through, &host, port, prompts.as_ref()).await {
                        Ok(mut remote) => {
                            if socks::reply(&mut socket, socks::SUCCEEDED).await.is_ok() {
                                let _ = tokio::io::copy_bidirectional(&mut socket, &mut remote).await;
                            }
                        }
                        Err(message) => {
                            if let Ok(mut failure) = failure.lock() {
                                *failure = Some(message);
                            }
                            let _ = socks::reply(&mut socket, socks::CONNECTION_REFUSED).await;
                        }
                    }
                    transport.used(&through_key(&through));
                });
            }
        });
        Ok(RunProxy { url, task })
    }

    pub(crate) async fn ssh_connection(self: &Arc<Self>, host_id: &str, prompts: &dyn Prompts) -> Result<Arc<SshConnection>, String> {
        let key = format!("ssh:{host_id}");
        let opening = self.opening(&key);
        let _opening = opening.lock().await;
        if let Some(Pooled::Ssh(connection)) = self.reuse(&key) {
            return Ok(connection);
        }
        let connection = Arc::new(
            self.with_prompts(prompts, |provided| async move {
                connect_saved_host(host_id, provided, &self.vault, &self.ssh_store, &self.known_hosts, Arc::new(ChannelPolicy::default()), CONNECT_TIMEOUT).await
            })
            .await?,
        );
        self.keep(key, Pooled::Ssh(connection.clone()));
        Ok(connection)
    }

    async fn vpn_lease(self: &Arc<Self>, profile_id: &str, prompts: &dyn Prompts) -> Result<Arc<VpnLease>, String> {
        let key = format!("vpn:{profile_id}");
        let opening = self.opening(&key);
        let _opening = opening.lock().await;
        if let Some(Pooled::Vpn(lease)) = self.reuse(&key) {
            return Ok(lease);
        }
        let lease = Arc::new(
            self.with_prompts(prompts, |provided| async move {
                let leg = {
                    let filler = Filler::new(&self.vault, &provided)?;
                    let plan = VpnPlan::for_profile(profile_id, &filler)?;
                    let secrets = resolve_slots(&filler, &self.vault, None, &self.ssh_store, provided.clone(), plan.required_secrets(), Vec::new())?;
                    plan.resolve(&secrets)
                };
                leg.acquire().await
            })
            .await?,
        );
        self.keep(key, Pooled::Vpn(lease.clone()));
        Ok(lease)
    }

    /// Asks for missing passwords and unknown host keys the way git asks, then tries again.
    async fn with_prompts<T, F, Fut>(&self, prompts: &dyn Prompts, mut attempt: F) -> Result<T, String>
    where
        F: FnMut(HashMap<String, String>) -> Fut,
        Fut: Future<Output = AppResult<T>>,
    {
        let mut provided = HashMap::new();
        for _ in 0..MOST_TRIES {
            let error = match attempt(provided.clone()).await {
                Ok(done) => return Ok(done),
                Err(error) => error,
            };
            match error.detail {
                ErrorDetail::SecretsRequired { slots } => {
                    for slot in slots {
                        let value = prompts.ask(format!("{}:", slot.label)).await.ok_or_else(|| secrets_hint(&slot.label))?;
                        provided.insert(slot.id.clone(), value.to_string());
                    }
                }
                ErrorDetail::UnknownHostKey { key, .. } => {
                    let prompt = format!(
                        "The authenticity of host '{}:{}' can't be established.\n{} key fingerprint is {}.\nAre you sure you want to continue connecting (yes/no)?",
                        key.host, key.port, key.algorithm, key.fingerprint
                    );
                    let answer = prompts.ask(prompt).await.ok_or_else(|| format!("{}:{} has a host key Fran doesn't know yet. Fetch by hand once to check it.", key.host, key.port))?;
                    if !answer.trim().eq_ignore_ascii_case("yes") {
                        return Err(format!("The host key of {}:{} wasn't trusted", key.host, key.port));
                    }
                    self.known_hosts.trust(key).map_err(|error| error.message)?;
                }
                _ => return Err(error.message),
            }
        }
        Err("Too many tries to connect".to_string())
    }

    fn reuse(&self, key: &str) -> Option<Pooled> {
        let mut kept = self.kept.lock().ok()?;
        let entry = kept.get_mut(key)?;
        let alive = match &entry.pooled {
            Pooled::Ssh(connection) => !connection.is_closed(),
            Pooled::Vpn(_) => true,
        };
        if !alive {
            kept.remove(key);
            return None;
        }
        entry.used = Instant::now();
        Some(match &entry.pooled {
            Pooled::Ssh(connection) => Pooled::Ssh(connection.clone()),
            Pooled::Vpn(lease) => Pooled::Vpn(lease.clone()),
        })
    }

    fn keep(self: &Arc<Self>, key: String, pooled: Pooled) {
        if let Ok(mut kept) = self.kept.lock() {
            kept.insert(key.clone(), Kept { pooled, used: Instant::now() });
        }
        self.used(&key);
    }

    /// Marks the connection used now, and lets it go once nothing used it for a while.
    fn used(self: &Arc<Self>, key: &str) {
        if let Ok(mut kept) = self.kept.lock()
            && let Some(entry) = kept.get_mut(key)
        {
            entry.used = Instant::now();
        }
        let transport = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(KEEP_FOR + Duration::from_secs(1)).await;
            if let Some(transport) = transport.upgrade() {
                transport.sweep();
            }
        });
    }

    fn sweep(&self) {
        let Ok(mut kept) = self.kept.lock() else {
            return;
        };
        kept.retain(|_, entry| {
            let in_use = match &entry.pooled {
                Pooled::Ssh(connection) => Arc::strong_count(connection) > 1,
                Pooled::Vpn(lease) => Arc::strong_count(lease) > 1,
            };
            in_use || entry.used.elapsed() < KEEP_FOR
        });
    }

    /// Signs with a saved key, for an author profile. A key that's gone fails every signing, so commits aren't quietly
    /// made unsigned.
    pub fn signer(&self, key_id: &str) -> (String, Arc<dyn Signer>) {
        let found = self.ssh_store.snapshot().ok().and_then(|file| file.keys.into_iter().find(|key| key.id == key_id));
        match found {
            Some(key) => (key.public_key.clone(), Arc::new(VaultSigner { key, vault: self.vault.clone() })),
            None => (GONE_KEY.to_string(), Arc::new(KeyGone)),
        }
    }
}

/// Stands in for a deleted key. Git only hands it back to Fran, it never checks it.
const GONE_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

struct KeyGone;

#[async_trait]
impl Signer for KeyGone {
    async fn sign(&self, _namespace: String, _data: Vec<u8>) -> Result<String, String> {
        Err("The author profile's signing key isn't in Fran's SSH keys anymore. Pick another one in Settings > Git.".to_string())
    }
}

fn through_key(through: &ConnectThrough) -> String {
    match through {
        ConnectThrough::SshHost { id } => format!("ssh:{id}"),
        ConnectThrough::Vpn { id } => format!("vpn:{id}"),
    }
}

fn random_hex(bytes: usize) -> io::Result<String> {
    let mut random = Zeroizing::new(vec![0u8; bytes]);
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(hex::encode(&*random))
}

trait Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Stream for T {}

/// A stream that keeps the connection it goes through open.
struct Held<S> {
    stream: S,
    _keep: Pooled,
}

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Held<S> {
    fn poll_read(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Held<S> {
    fn poll_write(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &[u8]) -> std::task::Poll<io::Result<usize>> {
        std::pin::Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// Why the run's proxy last refused a connection.
pub type ProxyFailure = Arc<Mutex<Option<String>>>;

/// A run's SOCKS5 proxy. Dropping it stops listening.
pub struct RunProxy {
    pub url: Zeroizing<String>,
    task: tauri::async_runtime::JoinHandle<()>,
}

impl Drop for RunProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct VaultSigner {
    key: KeyMeta,
    vault: Arc<Vault>,
}

impl VaultSigner {
    /// A key file's passphrase only comes from the vault, since a commit has no window to ask in.
    fn private_key(&self) -> AppResult<PrivateKey> {
        match &self.key.storage {
            KeyStorage::Vault => load_saved_key(&self.key, &SecretBag::new(HashMap::new()), &self.vault),
            KeyStorage::File { path } => {
                let passphrase = self.vault.get(&SecretOwner::Key(self.key.id.clone()).secret_id(PASSPHRASE_SLOT))?;
                load_key_file(path, passphrase.as_ref().map(|value| value.as_str()), || key_passphrase_slot(&self.key))
            }
        }
    }
}

#[async_trait]
impl Signer for VaultSigner {
    async fn sign(&self, namespace: String, data: Vec<u8>) -> Result<String, String> {
        let key = self.private_key().map_err(|error| match error.detail {
            ErrorDetail::SecretsRequired { .. } => format!("The key {} needs its passphrase, and it isn't saved. Save it with the key in Fran's SSH keys, then try again.", self.key.label),
            _ => error.message,
        })?;
        let signature = key.sign(&namespace, HashAlg::Sha512, &data).map_err(|error| format!("Couldn't sign with the key {}: {error}", self.key.label))?;
        signature.to_pem(LineEnding::LF).map_err(|error| error.to_string())
    }
}

/// What a commit's signature says, as far as Fran can tell without GPG.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SignatureCheck {
    /// `key` is the saved key's name, None for a key Fran doesn't have.
    Good { key: Option<String>, fingerprint: String },
    /// Doesn't match the commit, or can't be read.
    Bad { fingerprint: Option<String> },
    Gpg,
    /// X.509 or anything else.
    Other,
}

pub fn check_signature(signature: &CommitSignature, file: &SshFile) -> SignatureCheck {
    let text = signature.armored.trim();
    if text.starts_with("-----BEGIN PGP SIGNATURE-----") {
        return SignatureCheck::Gpg;
    }
    if !text.starts_with("-----BEGIN SSH SIGNATURE-----") {
        return SignatureCheck::Other;
    }
    let Ok(sig) = SshSig::from_pem(text) else {
        return SignatureCheck::Bad { fingerprint: None };
    };
    let public = PublicKey::from(sig.public_key().clone());
    let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
    if sig.namespace() != "git" || public.verify("git", &signature.payload, &sig).is_err() {
        return SignatureCheck::Bad { fingerprint: Some(fingerprint) };
    }
    let key = file.keys.iter().find(|saved| PublicKey::from_openssh(saved.public_key.trim()).is_ok_and(|known| known.key_data() == public.key_data())).map(|saved| saved.label.clone());
    SignatureCheck::Good { key, fingerprint }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::keys::{KeyAlgorithm, generate};

    fn file_with(key: &PrivateKey) -> SshFile {
        serde_json::from_value(serde_json::json!({
            "version": 1, "hosts": [], "identities": [], "proxies": [], "forwards": [], "groupOrder": [],
            "keys": [{ "id": "k", "label": "Laptop", "algorithm": "ed25519", "publicKey": key.public_key().to_openssh().unwrap(), "fingerprint": "", "storage": { "kind": "vault" }, "created": 0 }]
        }))
        .unwrap()
    }

    #[test]
    fn a_signature_made_like_frans_checks_against_the_saved_key() {
        let saved = generate(KeyAlgorithm::Ed25519, "laptop").unwrap();
        let other = generate(KeyAlgorithm::Ed25519, "elsewhere").unwrap();
        let file = file_with(&saved);
        let payload = b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\nauthor A <a@example.com> 1 +0000\ncommitter A <a@example.com> 1 +0000\n\nsigned\n".to_vec();
        let signed = |key: &PrivateKey| CommitSignature { armored: key.sign("git", HashAlg::Sha512, &payload).unwrap().to_pem(LineEnding::LF).unwrap(), payload: payload.clone() };

        assert!(matches!(check_signature(&signed(&saved), &file), SignatureCheck::Good { key: Some(name), .. } if name == "Laptop"));
        assert!(matches!(check_signature(&signed(&other), &file), SignatureCheck::Good { key: None, .. }));

        let mut edited = signed(&saved);
        edited.payload = payload.iter().copied().map(|byte| if byte == b'A' { b'B' } else { byte }).collect();
        assert!(matches!(check_signature(&edited, &file), SignatureCheck::Bad { fingerprint: Some(_) }));

        let elsewhere = CommitSignature { armored: saved.sign("file", HashAlg::Sha512, &payload).unwrap().to_pem(LineEnding::LF).unwrap(), payload: payload.clone() };
        assert!(matches!(check_signature(&elsewhere, &file), SignatureCheck::Bad { .. }), "signed for another use");

        let gpg = CommitSignature { armored: "-----BEGIN PGP SIGNATURE-----\n\niQEz\n-----END PGP SIGNATURE-----\n".into(), payload };
        assert_eq!(check_signature(&gpg, &file), SignatureCheck::Gpg);
    }

    #[test]
    fn ssh_addresses_as_remotes_write_them() {
        assert_eq!(ssh_address("git@github.com:team/app.git"), Some((Some("git".into()), "github.com".into(), 22)));
        assert_eq!(ssh_address("ssh://deploy@Git.Example.com:2222/srv/app.git"), Some((Some("deploy".into()), "git.example.com".into(), 2222)));
        assert_eq!(ssh_address("ssh://[::1]:2200/app.git"), Some((None, "::1".into(), 2200)));
        assert_eq!(ssh_address("server:repos/app"), Some((None, "server".into(), 22)));
        assert_eq!(ssh_address("https://github.com/team/app.git"), None);
        assert_eq!(ssh_address(r"C:\repos\app"), None);
        assert_eq!(ssh_address("./a:b"), None);
    }

    #[test]
    fn the_saved_host_for_an_address_needs_its_user_too() {
        let file: SshFile = serde_json::from_value(serde_json::json!({
            "version": 1,
            "hosts": [
                { "id": "work", "label": "Work", "host": "github.com", "port": 22, "identityId": "w", "jumps": [], "keepaliveSecs": 30, "agentForwarding": false, "clipboardWrite": false },
                { "id": "own", "label": "Own", "host": "GitHub.com", "port": 22, "identityId": "o", "jumps": [], "keepaliveSecs": 30, "agentForwarding": false, "clipboardWrite": false },
                { "id": "box", "label": "Box", "host": "build.example.com", "port": 2222, "identityId": "d", "jumps": [], "keepaliveSecs": 30, "agentForwarding": false, "clipboardWrite": false }
            ],
            "identities": [
                { "id": "w", "label": "w", "user": "git", "auth": { "kind": "agent", "socket": "" } },
                { "id": "o", "label": "o", "user": "git", "auth": { "kind": "agent", "socket": "" } },
                { "id": "d", "label": "d", "user": "deploy", "auth": { "kind": "agent", "socket": "" } }
            ],
            "keys": [], "proxies": [], "forwards": [], "groupOrder": []
        }))
        .unwrap();
        assert_eq!(saved_host_in(&file, Some("git"), "github.com", 22, None).as_deref(), Some("work"));
        assert_eq!(saved_host_in(&file, Some("git"), "github.com", 22, Some("own")).as_deref(), Some("own"));
        assert_eq!(saved_host_in(&file, Some("deploy"), "build.example.com", 22, None), None, "another port");
        assert_eq!(saved_host_in(&file, Some("root"), "build.example.com", 2222, None), None, "another user");
        assert_eq!(saved_host_in(&file, None, "build.example.com", 2222, None).as_deref(), Some("box"));
    }
}
