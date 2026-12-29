//! Fetch, pull and push, with git's questions (passwords, passphrases, unknown host keys) asked in the window.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use git_engine::Checkout;
use git_engine::helper::{Credential, CredentialQuery, HelperHandler, HelperServer, SshAnswer, SshQuery};
use git_engine::remotes::{Asking, Progress, PushOptions, Remote, clone_into, folder_for};
use git_engine::GitResult;
use git_engine::run::Cancel;
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::ipc::Channel;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::SharedHelper;
use super::commands::{noting_submodules, pending_tags};
use super::manager::{GitManager, OpenRepo};
use super::transport::{Prompts, ProxyFailure, RunProxy, Transport, is_http_url};
use crate::error::{AppError, AppResult};
use crate::forge::NewRepo;
use crate::forge::accounts::{AccountStore, Login, login_for, same_host};
use crate::forge::commands::{Forges, create_repository};
use crate::git_store::{ConnectThrough, GitLocalStore, RepositoryStore, RepositoryView, note_remotes, place, remember};
use crate::vault::Vault;

const UNPUSHED_SHOWN: usize = 1000;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AskKind {
    /// Shown as a password field.
    Secret,
    Text,
    /// Git wants `yes`, like for a host key seen the first time.
    YesNo,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteEvent {
    Progress { progress: Progress },
    Ask { id: u64, prompt: String, ask: AskKind },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotesInfo {
    remotes: Vec<Remote>,
    /// What fetch and a first push go to.
    default: Option<String>,
    /// Milliseconds since 1970.
    last_fetched: Option<u64>,
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Option<Zeroizing<String>>>>>>;

/// Where git's passwords come from when Fran has an account for the remote's host, and what carries its connections.
pub struct LoginSources {
    pub accounts: Arc<AccountStore>,
    pub vault: Arc<Vault>,
    pub repositories: Arc<RepositoryStore>,
    pub transport: Arc<Transport>,
}

/// How git reaches one address: the account that signs in, and what Fran carries its connections through.
#[derive(Default)]
pub struct Access {
    url: String,
    login: Option<Login>,
    through: Option<ConnectThrough>,
}

/// The questions waiting for the window, the `fran-git` end that git asks through, and what's running, by the id the
/// window gave it, so it can be stopped.
#[derive(Default)]
pub struct Asks {
    helper: Arc<SharedHelper>,
    waiting: Waiting,
    next: Arc<AtomicU64>,
    running: Mutex<HashMap<String, Cancel>>,
    logins: Option<LoginSources>,
}

/// Forgets the operation when it ends, however it ends.
pub(super) struct Running<'a> {
    asks: &'a Asks,
    id: String,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Ok(mut running) = self.asks.running.lock() {
            running.remove(&self.id);
        }
    }
}

impl Asks {
    pub fn with_logins(helper: Arc<SharedHelper>, logins: LoginSources) -> Self {
        Self { helper, logins: Some(logins), ..Self::default() }
    }

    /// An address of a saved repository, whose picked account wins and whose connections go where it says.
    pub fn access(&self, url: &str, repository: Option<&str>) -> Access {
        let saved = repository.and_then(|id| self.logins.as_ref()?.repositories.read(|file| file.repositories.iter().find(|saved| saved.id == id).cloned()).ok().flatten());
        let picked = saved.as_ref().and_then(|saved| saved.account.clone());
        let mut access = self.access_as(url, picked.as_deref());
        access.through = saved.and_then(|saved| saved.connect_through);
        access
    }

    /// With the account named, as long as it's for the address's host, else the first one for it.
    pub fn access_as(&self, url: &str, account: Option<&str>) -> Access {
        let login = self.logins.as_ref().and_then(|sources| sources.accounts.read(|file| login_for(file, &sources.vault, url, account)).ok().flatten());
        Access { url: url.to_string(), login, through: None }
    }

    /// For an open repository's default remote, or the one named.
    fn access_of(&self, repo: &OpenRepo, remote: Option<&str>) -> Access {
        let checkout = repo.checkout();
        let url = remote.map(str::to_string).or_else(|| checkout.default_remote()).and_then(|name| checkout.remotes().into_iter().find(|found| found.name == name)).map(|found| found.url);
        match url {
            Some(url) => self.access(&url, Some(&repo.repository)),
            None => Access::default(),
        }
    }

    fn transport(&self) -> Option<&Arc<Transport>> {
        self.logins.as_ref().map(|sources| &sources.transport)
    }

    pub(super) fn start(&self, id: String) -> (Cancel, Running<'_>) {
        let cancel = Cancel::default();
        if let Ok(mut running) = self.running.lock() {
            running.insert(id.clone(), cancel.clone());
        }
        (cancel, Running { asks: self, id })
    }

    pub fn cancel(&self, id: &str) {
        if let Some(cancel) = self.running.lock().ok().and_then(|running| running.get(id).cloned()) {
            cancel.cancel();
        }
    }

    pub(super) async fn server(&self) -> AppResult<Arc<HelperServer>> {
        self.helper.get().await
    }

    pub fn answer(&self, id: u64, value: Option<String>) {
        let sender = self.waiting.lock().ok().and_then(|mut waiting| waiting.remove(&id));
        if let Some(sender) = sender {
            let _ = sender.send(value.map(Zeroizing::new));
        }
    }
}

/// Asks the window for one running command, or declines everything for work nobody started by hand.
struct WindowPrompts {
    events: Option<Channel<RemoteEvent>>,
    waiting: Waiting,
    next: Arc<AtomicU64>,
    mine: Mutex<Vec<u64>>,
}

/// Answers `fran-git` for one running command.
struct WindowAsker {
    prompts: Arc<WindowPrompts>,
    login: Option<Login>,
    transport: Option<Arc<Transport>>,
    through: Option<ConnectThrough>,
    /// Lives as long as the command, so its proxy does too.
    _proxy: Option<RunProxy>,
}

fn ask_kind(prompt: &str) -> AskKind {
    if prompt.contains("(yes/no") {
        AskKind::YesNo
    } else if prompt.starts_with("Username") {
        AskKind::Text
    } else {
        AskKind::Secret
    }
}

#[async_trait]
impl HelperHandler for WindowAsker {
    /// Only the account's own host gets its token, so a redirect or a submodule elsewhere never sees it.
    async fn credential(&self, query: CredentialQuery) -> Option<Credential> {
        let login = self.login.as_ref().filter(|login| same_host(&query.host, &login.host))?;
        Some(Credential { username: login.username.clone(), password: login.token.clone() })
    }

    async fn password(&self, prompt: String) -> Option<Zeroizing<String>> {
        self.prompts.ask(prompt).await
    }

    async fn ssh(&self, query: SshQuery) -> SshAnswer {
        match &self.transport {
            Some(transport) => transport.run_ssh(query, self.through.clone(), self.prompts.as_ref()).await,
            None => SshAnswer::Elsewhere { through: false },
        }
    }

    async fn connect(&self, host: String, port: u16) -> SshAnswer {
        match &self.transport {
            Some(transport) => transport.carry(host, port, self.through.clone(), self.prompts.as_ref()).await,
            None => SshAnswer::Failed("Fran doesn't carry connections for this command".to_string()),
        }
    }
}

#[async_trait]
impl Prompts for WindowPrompts {
    async fn ask(&self, prompt: String) -> Option<Zeroizing<String>> {
        let events = self.events.as_ref()?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.waiting.lock().ok()?.insert(id, sender);
        if let Ok(mut mine) = self.mine.lock() {
            mine.push(id);
        }
        let ask = ask_kind(&prompt);
        events.send(RemoteEvent::Ask { id, prompt: prompt.trim().to_string(), ask }).ok()?;
        receiver.await.ok().flatten()
    }
}

impl Drop for WindowPrompts {
    fn drop(&mut self) {
        let mine = self.mine.lock().map(|mine| mine.clone()).unwrap_or_default();
        if let Ok(mut waiting) = self.waiting.lock() {
            for id in mine {
                waiting.remove(&id);
            }
        }
    }
}

/// Questions asked in the window for one command, or declined when there's no window to ask in.
pub fn window_prompts(asks: &Asks, events: Option<Channel<RemoteEvent>>) -> Arc<dyn Prompts> {
    Arc::new(WindowPrompts { events, waiting: asks.waiting.clone(), next: asks.next.clone(), mine: Mutex::new(Vec::new()) })
}

/// With a login, git gets the account's token and the user's own credential helpers aren't asked. An ssh address on a
/// saved host, or a repository that connects through one, has git's ssh come to Fran, and an http one through a
/// saved host or VPN gets a proxy for this run.
pub async fn asking(asks: &Asks, events: Option<Channel<RemoteEvent>>, cancel: Cancel, access: Access) -> AppResult<Asking> {
    asking_with(asks, events, cancel, access, ProxyFailure::default()).await
}

/// Runs `work` with an `Asking` for `access`. When the run's proxy refused a connection, the error says why, since git
/// only knows it was refused.
pub async fn asked<T>(asks: &Asks, events: Option<Channel<RemoteEvent>>, cancel: Cancel, access: Access, work: impl AsyncFnOnce(Asking) -> GitResult<T>) -> AppResult<T> {
    let failure = ProxyFailure::default();
    let asking = asking_with(asks, events, cancel, access, failure.clone()).await?;
    work(asking).await.map_err(|error| {
        let mut error = AppError::from(error);
        if let Some(reason) = failure.lock().ok().and_then(|mut failure| failure.take()) {
            error.message = format!("Couldn't connect through the repository's SSH host or VPN: {reason}");
        }
        error
    })
}

async fn asking_with(asks: &Asks, events: Option<Channel<RemoteEvent>>, cancel: Cancel, access: Access, failure: ProxyFailure) -> AppResult<Asking> {
    let interactive = events.is_some();
    let Access { url: address, login, through } = access;
    let url = address.as_str();
    let prompts = Arc::new(WindowPrompts { events, waiting: asks.waiting.clone(), next: asks.next.clone(), mine: Mutex::new(Vec::new()) });
    let transport = asks.transport().cloned();
    let ssh = transport.as_ref().is_some_and(|transport| transport.wants_ssh(url, through.as_ref()));
    let proxy = match (&transport, &through) {
        (Some(transport), Some(through)) if is_http_url(url) => Some(transport.proxy(through.clone(), prompts.clone(), failure).await?),
        _ => None,
    };
    let proxy_url = proxy.as_ref().map(|proxy| proxy.url.clone());
    let signs_in = login.is_some();
    let handler = WindowAsker { prompts, login, transport, through, _proxy: proxy };
    let mut session = asks.server().await?.session(Arc::new(handler))?;
    if signs_in {
        session = session.with_credentials();
    }
    if ssh {
        session = session.with_ssh();
    }
    if let Some(proxy_url) = proxy_url {
        session = session.with_proxy(proxy_url, url);
    }
    Ok(Asking { session: Some(session), interactive, cancel: Some(cancel) })
}

/// Sends a step only when it differs from the last one, since git redraws the same line many times a second.
pub(super) fn progress_to(events: Option<Channel<RemoteEvent>>) -> impl FnMut(Progress) + Send + 'static {
    let mut last: Option<Progress> = None;
    move |progress| {
        if last.as_ref() == Some(&progress) {
            return;
        }
        last = Some(progress.clone());
        if let Some(events) = &events {
            let _ = events.send(RemoteEvent::Progress { progress });
        }
    }
}

fn remotes_info(repo: &Arc<OpenRepo>) -> RemotesInfo {
    let checkout = repo.checkout();
    let last_fetched = checkout.last_fetched().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map(|since| since.as_millis() as u64);
    RemotesInfo { remotes: checkout.remotes(), default: checkout.default_remote(), last_fetched }
}

#[tauri::command]
pub async fn git_remotes(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<RemotesInfo> {
    Ok(remotes_info(&manager.get(&checkout)?))
}

/// Asks the default remote which tags it has, never asking the user anything. Unknown again when that fails.
async fn refresh_remote_tags(asks: &Asks, repo: &Arc<OpenRepo>) {
    refresh_remote_tags_asking(asks, repo, None, Cancel::default()).await;
}

/// With `events`, git's questions are asked in the window, like for the push this comes before.
async fn refresh_remote_tags_asking(asks: &Asks, repo: &Arc<OpenRepo>, events: Option<Channel<RemoteEvent>>, cancel: Cancel) {
    let found = match repo.checkout().default_remote() {
        Some(remote) => match asking(asks, events, cancel, asks.access_of(repo, Some(&remote))).await {
            Ok(asking) => repo.checkout().remote_tags(&remote, asking).await.ok(),
            Err(_) => None,
        },
        None => None,
    };
    if let Ok(mut known) = repo.remote_tags.lock() {
        *known = found;
    }
}

/// For a repository just opened, whose remote wasn't asked yet.
#[tauri::command]
pub async fn git_refresh_remote_tags(manager: State<'_, Arc<GitManager>>, asks: State<'_, Asks>, checkout: String) -> AppResult<()> {
    refresh_remote_tags(&asks, &manager.get(&checkout)?).await;
    Ok(())
}

/// The current branch's commits that a push would send, so History can mark them.
#[tauri::command]
pub async fn git_unpushed_commits(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<String>> {
    Ok(manager.get(&checkout)?.checkout().unpushed(UNPUSHED_SHOWN).await.map_err(AppError::from)?)
}

/// In the `background` nothing is asked and no window opens, for a fetch nobody started by hand. `operation` is the
/// window's id for it, for `git_cancel`.
#[tauri::command]
pub async fn git_fetch(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    checkout: String,
    background: bool,
    operation: String,
    events: Channel<RemoteEvent>,
) -> AppResult<RemotesInfo> {
    let repo = manager.get(&checkout)?;
    let (cancel, _running) = asks.start(operation);
    // Progress shows on the button either way, questions only for a fetch started by hand.
    let progress = progress_to(Some(events.clone()));
    let events = (!background).then_some(events);
    let remote = repo.checkout().default_remote().ok_or_else(|| AppError::general("This repository has no remote to fetch from"))?;
    let access = asks.access_of(&repo, Some(&remote));
    asked(&asks, events, cancel, access, async |asking| repo.checkout().fetch(&remote, asking, progress).await).await?;
    refresh_remote_tags(&asks, &repo).await;
    Ok(remotes_info(&repo))
}

/// Only the fetch can be stopped. The merge or rebase after it runs to its end.
#[tauri::command]
pub async fn git_pull(manager: State<'_, Arc<GitManager>>, asks: State<'_, Asks>, checkout: String, operation: String, events: Channel<RemoteEvent>) -> AppResult<RemotesInfo> {
    let repo = manager.get(&checkout)?;
    let (cancel, _running) = asks.start(operation);
    let progress = progress_to(Some(events.clone()));
    let access = asks.access_of(&repo, None);
    let pulling = asked(&asks, Some(events), cancel, access, async |asking| repo.checkout().pull(asking, progress).await);
    repo.done(noting_submodules(&repo, pulling).await?);
    refresh_remote_tags(&asks, &repo).await;
    Ok(remotes_info(&repo))
}

/// With `with_tags`, the remote's tags change with the branch: new ones go, ones deleted here are taken off it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_push(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    local: State<'_, Arc<GitLocalStore>>,
    checkout: String,
    options: PushOptions,
    with_tags: bool,
    operation: String,
    events: Channel<RemoteEvent>,
) -> AppResult<RemotesInfo> {
    let repo = manager.get(&checkout)?;
    let (cancel, _running) = asks.start(operation);
    let mut options = options;
    if with_tags {
        // Unknown when the remote needs a password only the window can give, so it's asked here with the push's prompts.
        if repo.remote_tags.lock().is_ok_and(|known| known.is_none()) {
            refresh_remote_tags_asking(&asks, &repo, Some(events.clone()), cancel.clone()).await;
        }
        (options.tags, options.delete_tags) = pending_tags(&repo, &local).await?;
    }
    let progress = progress_to(Some(events.clone()));
    let access = asks.access_of(&repo, options.remote.as_deref());
    asked(&asks, Some(events), cancel, access, async |asking| repo.checkout().push(options, asking, progress).await).await?;
    if with_tags {
        refresh_remote_tags(&asks, &repo).await;
    }
    Ok(remotes_info(&repo))
}

/// One tag, or every tag when `name` is None, to the default remote.
#[tauri::command]
pub async fn git_push_tags(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    checkout: String,
    name: Option<String>,
    operation: String,
    events: Channel<RemoteEvent>,
) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let (cancel, _running) = asks.start(operation);
    let progress = progress_to(Some(events.clone()));
    let remote = repo.checkout().default_remote().ok_or_else(|| AppError::general("This repository has no remote to push to"))?;
    let access = asks.access_of(&repo, Some(&remote));
    asked(&asks, Some(events), cancel, access, async |asking| repo.checkout().push_tags(&remote, name, asking, progress).await).await?;
    refresh_remote_tags(&asks, &repo).await;
    Ok(())
}

/// Sets up and checks out the recorded commit of these submodules, all of them when `paths` is empty, nested ones too.
#[tauri::command]
pub async fn git_update_submodules(manager: State<'_, Arc<GitManager>>, asks: State<'_, Asks>, checkout: String, paths: Vec<String>, operation: String, events: Channel<RemoteEvent>) -> AppResult<RemotesInfo> {
    let repo = manager.get(&checkout)?;
    let (cancel, _running) = asks.start(operation);
    let progress = progress_to(Some(events.clone()));
    let access = asks.access_of(&repo, None);
    asked(&asks, Some(events), cancel, access, async |asking| repo.checkout().update_submodules(paths, asking, progress).await).await?;
    Ok(remotes_info(&repo))
}

#[tauri::command]
pub async fn git_add_submodule(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    checkout: String,
    url: String,
    path: String,
    operation: String,
    events: Channel<RemoteEvent>,
) -> AppResult<RemotesInfo> {
    let repo = manager.get(&checkout)?;
    let (cancel, _running) = asks.start(operation);
    let progress = progress_to(Some(events.clone()));
    let mut access = asks.access(&url, Some(&repo.repository));
    access.login = asks.access_as(&url, None).login;
    asked(&asks, Some(events), cancel, access, async |asking| repo.checkout().add_submodule(url, path, asking, progress).await).await?;
    Ok(remotes_info(&repo))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishRequest {
    account: String,
    repository: NewRepo,
    operation: String,
}

/// Makes the repository on the account's forge, adds it as `origin` and pushes the current branch to it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_publish(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    vault: State<'_, Arc<Vault>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    checkout: String,
    request: PublishRequest,
    events: Channel<RemoteEvent>,
) -> AppResult<RemotesInfo> {
    let repo = manager.get(&checkout)?;
    if repo.checkout().remotes().iter().any(|remote| remote.name == "origin") {
        return Err(AppError::general("This repository already has a remote named origin"));
    }
    if repo.checkout().snapshot().branch.name.is_none() {
        return Err(AppError::general("Switch to a branch to publish it"));
    }
    if repo.checkout().reads().info(b"HEAD").await?.is_none() {
        return Err(AppError::general("Make a commit first, then publish it"));
    }
    let made = create_repository(&forges, &accounts, &vault, &request.account, &request.repository).await?;
    repo.checkout().add_remote("origin", &made.clone_url).await?;
    manager.config_changed(repo.checkout().common_dir()).await;
    // A submodule's place is no saved repository's id, so its parent's remotes and account stay.
    note_remotes(&repositories, &repo.place, repo.checkout())?;
    let (id, account) = (repo.place.clone(), request.account.clone());
    repositories.update(move |file| {
        if let Some(saved) = file.repositories.iter_mut().find(|saved| saved.id == id) {
            saved.account = Some(account);
        }
        Ok(())
    })?;
    let (cancel, _running) = asks.start(request.operation);
    let progress = progress_to(Some(events.clone()));
    let mut access = asks.access(&made.clone_url, Some(&repo.repository));
    access.login = asks.access_as(&made.clone_url, Some(&request.account)).login;
    let options = PushOptions { remote: Some("origin".to_string()), ..PushOptions::default() };
    asked(&asks, Some(events), cancel, access, async |asking| repo.checkout().push(options, asking, progress).await).await?;
    Ok(remotes_info(&repo))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneRequest {
    url: String,
    /// The folder the clone becomes, missing or empty.
    into: String,
    operation: String,
    /// A saved repository that isn't on this computer yet. The clone becomes its folder.
    #[serde(default)]
    repository: Option<String>,
    /// The account whose list it was picked from, which signs in for the clone and stays the repository's pick.
    #[serde(default)]
    account: Option<String>,
}

/// Clones and saves it as a repository, or as the folder of a saved one.
#[tauri::command]
pub async fn git_clone(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    request: CloneRequest,
    events: Channel<RemoteEvent>,
) -> AppResult<RepositoryView> {
    let CloneRequest { url, into, operation, repository, account } = request;
    let into = PathBuf::from(into.trim());
    let on_host = git_engine::remote::split(&into).map(|(host, _)| host);
    if !into.is_absolute() && on_host.is_none() {
        return Err(AppError::general("Pick the folder to clone into"));
    }
    // The first login to the host may need a password, asked like the clone's own questions.
    let git = match &on_host {
        Some(host) => manager.ssh_git(host, window_prompts(&asks, Some(events.clone())).as_ref()).await?,
        None => manager.git_for(&into).await?,
    };
    if let Some(parent) = into.parent() {
        let made = parent.to_path_buf();
        git_engine::fs::off_thread(move || git_engine::fs::create_dir_all(made)).await.map_err(|error| AppError::general(format!("{} couldn't be made: {error}", parent.display())))?;
    }
    let (cancel, _running) = asks.start(operation);
    let progress = progress_to(Some(events.clone()));
    let mut access = asks.access(&url, repository.as_deref());
    if let Some(account) = &account {
        access.login = asks.access_as(&url, Some(account)).login;
    }
    asked(&asks, Some(events), cancel, access, async |asking| clone_into(&git, &url, &into, asking, progress).await).await?;
    let checkout = Checkout::open(git, &into).await?;
    let mut saved = match repository {
        Some(id) => place(&repositories, &local, &id, &checkout)?,
        None => remember(&repositories, &local, &checkout)?,
    };
    // Another account for the same host would otherwise sign in for its fetches and pushes.
    if let Some(account) = account {
        let id = saved.repository.id.clone();
        let picked = account.clone();
        repositories.update(move |file| {
            if let Some(repository) = file.repositories.iter_mut().find(|repository| repository.id == id) {
                repository.account = Some(picked);
            }
            Ok(())
        })?;
        saved.repository.account = Some(account);
    }
    Ok(saved)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneStart {
    /// Where clones go when the "Clone into" setting is empty: Fran in Documents.
    default_folder: Option<String>,
    /// The folder name the address gives, when it gives one.
    name: Option<String>,
}

#[tauri::command]
pub fn git_clone_start(url: String) -> CloneStart {
    let default_folder = dirs::document_dir().map(|documents| documents.join("Fran").to_string_lossy().into_owned());
    CloneStart { default_folder, name: folder_for(&url) }
}

#[tauri::command]
pub fn git_cancel(asks: State<'_, Asks>, operation: String) {
    asks.cancel(&operation);
}

/// What the user typed for a question, or None when they cancelled it.
#[tauri::command]
pub fn git_answer(asks: State<'_, Asks>, id: u64, value: Option<String>) {
    asks.answer(id, value);
}
