use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::State;
use zeroize::Zeroizing;

use super::accounts::{AccountStore, AccountsFile, ForgeAccount, KeyUse, SigningRule, TokenKind, owner, save_grant, token};
use super::avatars::Avatars;
use super::github::{self, Endpoints, GitHub, Grant, Poll};
use super::http::Kept;
use super::{BranchAccess, Forge, ForgeKind, ForgeRepo, ForgeUser, Issue, NewRepo, RepoRef, SigningKeyAdded, account_for, host_of, kind_of, repo_ref};
use crate::error::{AppError, AppResult};
use crate::git::manager::GitManager;
use crate::git::settings::repository_checkout;
use crate::git_store::{ConnectThrough, GitLocalStore, Repository, RepositoryStore, note_remotes};
use crate::ssh_store::SshStore;
use crate::vault::Vault;

/// Waiting for the user to enter a code in the browser, by the id the window got.
struct Pending {
    device_code: Zeroizing<String>,
    web: String,
    host: String,
    interval: u64,
    until: Instant,
}

pub struct Forges {
    /// Finds the repository the commands are asked about, which can be an open submodule.
    pub(super) manager: Arc<GitManager>,
    kept: Arc<Kept>,
    avatars: Avatars,
    pending: Mutex<HashMap<String, Pending>>,
    /// Pictures from descriptions and comments as data addresses, by address. None when it wasn't a picture.
    pub(super) pictures: Mutex<HashMap<String, Option<String>>>,
    pub(super) poller: super::notifications::Poller,
}

impl Forges {
    pub fn new(cache: PathBuf, manager: Arc<GitManager>) -> AppResult<Self> {
        Ok(Self {
            manager,
            kept: Arc::new(Kept::default()),
            avatars: Avatars::new(cache.join("avatars"))?,
            pending: Mutex::new(HashMap::new()),
            pictures: Mutex::new(HashMap::new()),
            poller: super::notifications::Poller::default(),
        })
    }

    pub fn forge(&self, kind: ForgeKind, host: &str, account: Option<&ForgeAccount>, vault: &Vault) -> AppResult<Box<dyn Forge>> {
        let token = account.map(|account| token(vault, account)).transpose()?;
        match kind {
            ForgeKind::Github => Ok(Box::new(GitHub::new(Endpoints::for_host(host), token, account.map(|account| account.id.clone()), self.kept.clone())?)),
        }
    }
}

fn clean_host(host: &str) -> AppResult<String> {
    let host = host.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_lowercase();
    let valid = !host.is_empty() && host.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | ':'));
    valid.then_some(host).ok_or_else(|| AppError::general("Enter a server name, like github.example.com"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountsView {
    #[serde(flatten)]
    file: AccountsFile,
    /// Ids of accounts whose token isn't on this computer.
    signed_out: Vec<String>,
    /// Signing in through the browser is set up in this build.
    device_sign_in: bool,
}

fn view(accounts: &AccountStore, vault: &Vault) -> AppResult<AccountsView> {
    let file = accounts.read(Clone::clone)?;
    let signed_out = file.accounts.iter().filter(|account| token(vault, account).is_err()).map(|account| account.id.clone()).collect();
    Ok(AccountsView { file, signed_out, device_sign_in: !github::CLIENT_ID.is_empty() })
}

/// Accounts saved before they carried an email get it here, once their token is on this computer.
#[tauri::command]
pub async fn forge_accounts(manager: State<'_, Arc<GitManager>>, forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, vault: State<'_, Arc<Vault>>) -> AppResult<AccountsView> {
    let missing: Vec<ForgeAccount> = accounts.read(|file| file.accounts.iter().filter(|account| account.email.is_none()).cloned().collect())?;
    let mut found = Vec::new();
    for account in missing.iter().filter(|account| token(&vault, account).is_ok()) {
        if let Ok(email) = forges.forge(account.kind, &account.host, Some(account), &vault)?.commit_email().await {
            found.push((account.id.clone(), email));
        }
    }
    if !found.is_empty() {
        accounts.update(|file| {
            for (id, email) in found {
                if let Some(account) = file.accounts.iter_mut().find(|account| account.id == id) {
                    account.email = Some(email);
                }
            }
            Ok(())
        })?;
        manager.apply_authors().await;
    }
    view(&accounts, &vault)
}

/// Saves the account behind a token, or gives an account already saved for that login its new token.
async fn save_account(forge: &GitHub, accounts: &AccountStore, vault: &Vault, host: &str, grant: &Grant, token_kind: TokenKind) -> AppResult<ForgeAccount> {
    let user: ForgeUser = forge.viewer().await?;
    let email = forge.commit_email().await.ok();
    let existing = accounts.read(|file| file.accounts.iter().find(|account| account.host == host && account.login.eq_ignore_ascii_case(&user.login)).cloned())?;
    let signing_key = existing.as_ref().and_then(|account| account.signing_key.clone());
    let id = existing.map(|account| account.id).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let token_expires_at = save_grant(vault, &id, grant)?;
    let account = ForgeAccount {
        id,
        kind: ForgeKind::Github,
        host: host.to_string(),
        login: user.login,
        name: user.name,
        avatar_url: user.avatar_url,
        token_kind,
        token_expires_at,
        email,
        signing_key,
    };
    let saved = account.clone();
    accounts.update(move |file| {
        match file.accounts.iter_mut().find(|known| known.id == saved.id) {
            Some(known) => *known = saved,
            None => file.accounts.push(saved),
        }
        Ok(())
    })?;
    Ok(account)
}

#[tauri::command]
pub async fn forge_add_token(
    manager: State<'_, Arc<GitManager>>,
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    vault: State<'_, Arc<Vault>>,
    host: String,
    token: String,
) -> AppResult<ForgeAccount> {
    let host = clean_host(&host)?;
    let token = Zeroizing::new(token.trim().to_string());
    if token.is_empty() || token.contains(char::is_whitespace) {
        return Err(AppError::general("Paste the whole token"));
    }
    let forge = GitHub::new(Endpoints::for_host(&host), Some(token.clone()), None, forges.kept.clone())?;
    let saved = save_account(&forge, &accounts, &vault, &host, &Grant { token, refresh: None, expires_in: None }, TokenKind::Pasted).await;
    let saved = saved.map_err(|error| if error.message.contains("didn't accept") { AppError::general("GitHub didn't accept that token") } else { error })?;
    manager.apply_authors().await;
    Ok(saved)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStart {
    id: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
}

#[tauri::command]
pub async fn forge_device_start(forges: State<'_, Arc<Forges>>) -> AppResult<DeviceStart> {
    let host = github::PUBLIC_HOST.to_string();
    let web = Endpoints::for_host(&host).web;
    let code = github::device_start(&web, github::CLIENT_ID).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let pending = Pending { device_code: code.device_code, web, host, interval: code.interval, until: Instant::now() + Duration::from_secs(code.expires_in) };
    forges.pending.lock().map_err(|_| AppError::general("Signing in is stuck"))?.insert(id.clone(), pending);
    Ok(DeviceStart { id, user_code: code.user_code, verification_uri: code.verification_uri, expires_in: code.expires_in })
}

/// Waits until the code is entered in the browser, then saves the account. Ends early with `forge_device_cancel`.
#[tauri::command]
pub async fn forge_device_finish(
    manager: State<'_, Arc<GitManager>>,
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    vault: State<'_, Arc<Vault>>,
    id: String,
) -> AppResult<Option<ForgeAccount>> {
    loop {
        let (device_code, web, host, interval, until) = {
            let pending = forges.pending.lock().map_err(|_| AppError::general("Signing in is stuck"))?;
            let Some(waiting) = pending.get(&id) else {
                return Ok(None);
            };
            (waiting.device_code.clone(), waiting.web.clone(), waiting.host.clone(), waiting.interval, waiting.until)
        };
        if Instant::now() >= until {
            forges.pending.lock().ok().map(|mut pending| pending.remove(&id));
            return Err(AppError::general("The sign-in code expired. Start again."));
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
        let polled = github::device_poll(&web, github::CLIENT_ID, &device_code).await;
        let grant = match polled {
            Ok(Poll::Waiting) => continue,
            Ok(Poll::SlowDown) => {
                if let Ok(mut pending) = forges.pending.lock()
                    && let Some(waiting) = pending.get_mut(&id)
                {
                    waiting.interval += 5;
                }
                continue;
            }
            Ok(Poll::Token(grant)) => grant,
            Err(error) => {
                forges.pending.lock().ok().map(|mut pending| pending.remove(&id));
                return Err(error);
            }
        };
        let cancelled = forges.pending.lock().map(|mut pending| pending.remove(&id).is_none()).unwrap_or(true);
        if cancelled {
            return Ok(None);
        }
        let forge = GitHub::new(Endpoints::for_host(&host), Some(grant.token.clone()), None, forges.kept.clone())?;
        let saved = save_account(&forge, &accounts, &vault, &host, &grant, TokenKind::Device).await?;
        manager.apply_authors().await;
        return Ok(Some(saved));
    }
}

#[tauri::command]
pub fn forge_device_cancel(forges: State<'_, Arc<Forges>>, id: String) {
    if let Ok(mut pending) = forges.pending.lock() {
        pending.remove(&id);
    }
}

/// Forgets the account and its token here and, through sync, everywhere. Repositories that picked it go back to the
/// first account for their host.
#[tauri::command]
pub async fn forge_remove_account(
    manager: State<'_, Arc<GitManager>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    id: String,
) -> AppResult<()> {
    let removing = id.clone();
    accounts.update(move |file| {
        file.accounts.retain(|account| account.id != removing);
        Ok(())
    })?;
    vault.remove_prefix(&owner(&id).prefix())?;
    let uses = repositories.read(|file| file.repositories.iter().any(|repository| repository.account.as_deref() == Some(id.as_str())))?;
    if uses {
        repositories.update(|file| {
            for repository in file.repositories.iter_mut().filter(|repository| repository.account.as_deref() == Some(id.as_str())) {
                repository.account = None;
            }
            Ok(())
        })?;
    }
    manager.apply_authors().await;
    Ok(())
}

fn account(accounts: &AccountStore, id: &str) -> AppResult<ForgeAccount> {
    accounts.read(|file| file.account(id).cloned())?.ok_or_else(|| AppError::not_found("This account is gone"))
}

/// Adds a saved SSH key to the account as a signing key, named after the key in Fran.
#[tauri::command]
pub async fn forge_add_signing_key(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    ssh_store: State<'_, Arc<SshStore>>,
    vault: State<'_, Arc<Vault>>,
    account_id: String,
    key_id: String,
) -> AppResult<SigningKeyAdded> {
    let account = account(&accounts, &account_id)?;
    let key = ssh_store.snapshot()?.keys.into_iter().find(|key| key.id == key_id).ok_or_else(|| AppError::not_found("That key isn't in Fran's SSH keys anymore"))?;
    let title = format!("{} (Fran)", key.label);
    forges.forge(account.kind, &account.host, Some(&account), &vault)?.add_signing_key(&title, &key.public_key).await
}

#[tauri::command]
pub async fn forge_repositories(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, vault: State<'_, Arc<Vault>>, account_id: String) -> AppResult<Vec<ForgeRepo>> {
    let account = account(&accounts, &account_id)?;
    forges.forge(account.kind, &account.host, Some(&account), &vault)?.repositories().await
}

#[tauri::command]
pub async fn forge_owners(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, vault: State<'_, Arc<Vault>>, account_id: String) -> AppResult<Vec<String>> {
    let account = account(&accounts, &account_id)?;
    forges.forge(account.kind, &account.host, Some(&account), &vault)?.owners().await
}

/// Makes the repository on the forge, for publishing a local one.
pub async fn create_repository(forges: &Forges, accounts: &AccountStore, vault: &Vault, account_id: &str, new: &NewRepo) -> AppResult<ForgeRepo> {
    let account = account(accounts, account_id)?;
    if new.name.trim().is_empty() {
        return Err(AppError::general("The repository needs a name"));
    }
    forges.forge(account.kind, &account.host, Some(&account), vault)?.create_repository(new).await
}

/// A saved repository's place on a forge: the first remote on a forge Fran knows, and the account it signs in with.
pub struct Target {
    pub remote: String,
    pub url: String,
    pub host: String,
    pub kind: ForgeKind,
    pub repo: RepoRef,
    pub account: Option<ForgeAccount>,
}

pub fn target_of(file: &AccountsFile, repository: &Repository) -> Option<Target> {
    repository.remotes.iter().find_map(|remote| {
        let host = host_of(&remote.url)?;
        let kind = kind_of(&host, file)?;
        let repo = repo_ref(&remote.url)?;
        let account = account_for(file, &host, repository.account.as_deref()).cloned();
        Some(Target { remote: remote.name.clone(), url: remote.url.clone(), host, kind, repo, account })
    })
}

/// Where change requests of a repository live: a remote named `upstream` on a known forge first, since a fork's own
/// change requests are rarely what's wanted, then like `target_of`.
pub fn change_target_of(file: &AccountsFile, repository: &Repository) -> Option<Target> {
    let upstream = repository.remotes.iter().position(|remote| remote.name == "upstream");
    let mut ordered = repository.clone();
    if let Some(at) = upstream {
        let first = ordered.remotes.remove(at);
        ordered.remotes.insert(0, first);
    }
    target_of(file, &ordered)
}

fn target(forges: &Forges, accounts: &AccountStore, repositories: &RepositoryStore, place: &str) -> AppResult<Option<Target>> {
    let repository = forges.manager.repository_at(repositories, place)?;
    accounts.read(|file| target_of(file, &repository))
}

/// What the window needs to know about a repository's forge. None when no remote is on a forge Fran knows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeInfo {
    kind: ForgeKind,
    host: String,
    owner: String,
    name: String,
    remote: String,
    account: Option<String>,
    web_url: String,
}

#[tauri::command]
pub async fn forge_info(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, repositories: State<'_, Arc<RepositoryStore>>, repository: String) -> AppResult<Option<ForgeInfo>> {
    Ok(target(&forges, &accounts, &repositories, &repository)?.map(|target| {
        let web_url = format!("{}/{}/{}", Endpoints::for_host(&target.host).web, target.repo.owner, target.repo.name);
        ForgeInfo { kind: target.kind, host: target.host, owner: target.repo.owner, name: target.repo.name, remote: target.remote, account: target.account.map(|account| account.id), web_url }
    }))
}

#[tauri::command]
pub async fn forge_issues(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
) -> AppResult<Vec<Issue>> {
    let Some(target) = target(&forges, &accounts, &repositories, &repository)? else {
        return Ok(Vec::new());
    };
    forges.forge(target.kind, &target.host, target.account.as_ref(), &vault)?.issues(&target.repo).await
}

#[tauri::command]
pub async fn forge_people(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
) -> AppResult<Vec<ForgeUser>> {
    let Some(target) = target(&forges, &accounts, &repositories, &repository)? else {
        return Ok(Vec::new());
    };
    forges.forge(target.kind, &target.host, target.account.as_ref(), &vault)?.people(&target.repo).await
}

/// None without an account for the repository's forge, since GitHub only tells an account what it may do.
#[tauri::command]
pub async fn forge_branch_access(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    branch: String,
) -> AppResult<Option<BranchAccess>> {
    let Some(target) = target(&forges, &accounts, &repositories, &repository)? else {
        return Ok(None);
    };
    let Some(account) = target.account.as_ref() else {
        return Ok(None);
    };
    forges.forge(target.kind, &target.host, Some(account), &vault)?.branch_access(&target.repo, &branch).await.map(Some)
}

/// The author's picture as a data address. Only GitHub.com's pictures are asked for, and only for a repository whose
/// remote is there, so an email never goes to a host the repository doesn't use.
#[tauri::command]
pub async fn forge_avatar(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, repositories: State<'_, Arc<RepositoryStore>>, repository: String, email: String) -> AppResult<Option<String>> {
    let email = email.trim().to_lowercase();
    if email.is_empty() || !email.contains('@') {
        return Ok(None);
    }
    let on_github = target(&forges, &accounts, &repositories, &repository)?.is_some_and(|target| target.host == github::PUBLIC_HOST);
    if !on_github {
        return Ok(None);
    }
    forges.avatars.get(&email, &github::avatar_url(&email, 64)).await
}

/// Forks the repository's remote into the account, makes the fork `origin` and the original `upstream`, and has the
/// current branch push to the fork. `checkout` is the tab's, whose branch that is, and has to be open for a submodule.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_fork(
    forges: State<'_, Arc<Forges>>,
    manager: State<'_, Arc<GitManager>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    checkout: Option<String>,
) -> AppResult<ForgeRepo> {
    let target = target(&forges, &accounts, &repositories, &repository)?.ok_or_else(|| AppError::general("This repository's remote isn't on a forge Fran knows"))?;
    let account = target.account.clone().ok_or_else(|| AppError::general(format!("Sign in to {} first", target.host)))?;
    let checkout = match checkout {
        Some(id) => {
            let repo = manager.get(&id)?;
            if repo.place != repository {
                return Err(AppError::general("The tab has another repository open now"));
            }
            repo.checkout().clone()
        }
        None => {
            let checkout = repository_checkout(&manager, &local, &repository).await?;
            checkout.refresh().await?;
            checkout
        }
    };
    let fork = forges.forge(target.kind, &target.host, Some(&account), &vault)?.fork(&target.repo).await?;
    let remotes = checkout.remotes();
    let taken = |name: &str| target.remote != name && remotes.iter().any(|remote| remote.name == name);
    if taken("upstream") || taken("origin") {
        return Err(AppError::general(format!("The fork is made at {}. This repository already has remotes named origin or upstream, so add the fork as a remote yourself.", fork.web_url)));
    }
    let ssh = target.url.contains('@') && !target.url.to_ascii_lowercase().starts_with("http");
    let fork_url = if ssh && !fork.ssh_url.is_empty() { fork.ssh_url.clone() } else { fork.clone_url.clone() };
    let branch = checkout.snapshot().branch.name.clone();
    let changed = async {
        if target.remote != "upstream" {
            checkout.rename_remote(&target.remote, "upstream").await?;
        }
        checkout.add_remote("origin", &fork_url).await?;
        match &branch {
            Some(branch) => checkout.follow_remote(branch, "origin").await,
            None => Ok(()),
        }
    }
    .await;
    manager.config_changed(checkout.common_dir()).await;
    changed?;
    note_remotes(&repositories, &repository, &checkout)?;
    Ok(fork)
}

#[tauri::command]
pub async fn git_set_repository_account(manager: State<'_, Arc<GitManager>>, repositories: State<'_, Arc<RepositoryStore>>, id: String, account: Option<String>) -> AppResult<()> {
    repositories.update(move |file| {
        let repository = file.repositories.iter_mut().find(|repository| repository.id == id).ok_or_else(|| AppError::not_found("This repository is gone"))?;
        repository.account = account;
        Ok(())
    })?;
    manager.apply_authors().await;
    Ok(())
}

#[tauri::command]
pub async fn git_set_repository_connect_through(repositories: State<'_, Arc<RepositoryStore>>, id: String, through: Option<ConnectThrough>) -> AppResult<()> {
    repositories.update(move |file| {
        let repository = file.repositories.iter_mut().find(|repository| repository.id == id).ok_or_else(|| AppError::not_found("This repository is gone"))?;
        repository.connect_through = through;
        Ok(())
    })
}

/// For accounts, keys and repositories that came from another computer.
#[tauri::command]
pub async fn git_apply_authors(manager: State<'_, Arc<GitManager>>) -> AppResult<()> {
    manager.apply_authors().await;
    Ok(())
}

fn saved_key(ssh_store: &SshStore, key: Option<String>) -> AppResult<Option<String>> {
    let key = key.filter(|key| !key.is_empty());
    match &key {
        Some(id) if !ssh_store.snapshot()?.keys.iter().any(|saved| &saved.id == id) => Err(AppError::not_found("That key isn't in Fran's SSH keys anymore")),
        _ => Ok(key),
    }
}

/// The saved SSH key the account's commits are signed with. None signs nothing unless a key of the user's own does.
#[tauri::command]
pub async fn forge_set_account_signing_key(
    manager: State<'_, Arc<GitManager>>,
    accounts: State<'_, Arc<AccountStore>>,
    ssh_store: State<'_, Arc<SshStore>>,
    account_id: String,
    key: Option<String>,
) -> AppResult<()> {
    let key = saved_key(&ssh_store, key)?;
    accounts.update(move |file| {
        let account = file.accounts.iter_mut().find(|account| account.id == account_id).ok_or_else(|| AppError::not_found("This account is gone"))?;
        account.signing_key = key;
        Ok(())
    })?;
    manager.apply_authors().await;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningRuleDraft {
    /// None for a new one.
    id: Option<String>,
    key: String,
    #[serde(rename = "use")]
    use_as: KeyUse,
    #[serde(default)]
    groups: Vec<String>,
}

#[tauri::command]
pub async fn forge_save_signing_key(manager: State<'_, Arc<GitManager>>, accounts: State<'_, Arc<AccountStore>>, ssh_store: State<'_, Arc<SshStore>>, draft: SigningRuleDraft) -> AppResult<SigningRule> {
    let key = saved_key(&ssh_store, Some(draft.key))?.ok_or_else(|| AppError::general("Pick a key"))?;
    let mut groups: Vec<String> = draft.groups.into_iter().map(|group| group.trim().to_string()).filter(|group| !group.is_empty()).collect();
    groups.dedup();
    let rule = SigningRule { id: draft.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()), key, use_as: draft.use_as, groups };
    let saved = rule.clone();
    accounts.update(move |file| {
        match file.signing_keys.iter_mut().find(|known| known.id == saved.id) {
            Some(known) => *known = saved,
            None => file.signing_keys.push(saved),
        }
        Ok(())
    })?;
    manager.apply_authors().await;
    Ok(rule)
}

#[tauri::command]
pub async fn forge_delete_signing_key(manager: State<'_, Arc<GitManager>>, accounts: State<'_, Arc<AccountStore>>, id: String) -> AppResult<()> {
    accounts.update(move |file| {
        file.signing_keys.retain(|rule| rule.id != id);
        Ok(())
    })?;
    manager.apply_authors().await;
    Ok(())
}
