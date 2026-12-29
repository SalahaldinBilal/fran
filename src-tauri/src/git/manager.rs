use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use git_engine::checkout::Watching;
use git_engine::diff::open::Diffs;
use git_engine::discarded::Discarded;
use git_engine::helper::Signing;
use git_engine::operation::Operation;
use git_engine::history::{CommitFiles, CommitMatches, RENAME_LIMIT, Renames, matching_commits};
use git_engine::log::{HistoryQuery, HistoryReading, HistoryRow};
use git_engine::selection::{Included, Selection};
use git_engine::status::{Section, Snapshot};
use git_engine::undo::Step;
use git_engine::{Checkout, Git, Host};
use serde::Serialize;
use tauri::async_runtime::JoinHandle;
use tauri::ipc::Channel;
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::SharedHelper;
use super::commands::{ChangesOrder, change_of, ordered};
use super::ssh_host::{NoPrompts, SshHosts};
use super::transport::{Prompts, Transport};
use super::tree::TreeCache;
use super::undo::Journal;
use crate::error::{AppError, AppResult};
use crate::forge::accounts::AccountStore;
use crate::git_store::{Repository, RepositoryStore, remotes_of};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchState {
    /// None on a detached HEAD.
    pub name: Option<String>,
    /// None before the first commit.
    pub commit: Option<String>,
    pub upstream: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub stashes: u32,
    pub operation: Option<Operation>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoneChange {
    pub path: String,
    pub original: Option<String>,
    pub change: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSummary {
    /// Goes up with every new list, so rows asked for an older one can be told apart.
    pub version: u64,
    pub branch: BranchState,
    pub conflicts: usize,
    /// Rows of the one list.
    pub all: usize,
    /// Rows that go into the next commit, wholly or in part.
    pub included: usize,
    /// The row, when only one goes in.
    pub lone: Option<LoneChange>,
    /// Rows with only some of their lines in.
    pub partly: usize,
    pub folded: bool,
    /// False while it's the list saved the last time, before git was asked.
    pub fresh: bool,
    /// What Undo would take back, like `commit "Fix the build"`.
    pub undo: Option<String>,
    /// What Redo would do again, named the same way.
    pub redo: Option<String>,
    /// How long git took for the last whole status, 0 before the first one.
    pub status_millis: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GitEvent {
    Status { status: StatusSummary },
    /// Something on disk may have changed, so an open diff of the working folder is out of date.
    Edited,
    /// None once refreshing works again.
    RefreshFailed { message: Option<String> },
    /// The system's limit on watched folders was reached, so edits only show after a refresh. `polled` when the
    /// folder sends no change events at all (WSL), so the window refreshes it every few seconds while it shows.
    WatchLimited { polled: bool },
}

pub struct OpenRepo {
    pub repository: String,
    /// What its remotes, tags and forge are known by: the repository's id, a worktree's too, or `checkout_key` of a
    /// submodule, which has its own.
    pub place: String,
    pub diffs: Arc<Diffs>,
    pub discarded: Arc<Discarded>,
    /// What goes into the next commit.
    pub selection: Arc<Mutex<Selection>>,
    pub journal: Arc<Mutex<Journal>>,
    /// Goes up when the journal changed, so the window hears the new Undo label.
    journal_changes: Arc<watch::Sender<u64>>,
    current: Arc<Mutex<(u64, Arc<Snapshot>)>>,
    fresh: Arc<AtomicBool>,
    /// Set once the first refresh is done. Dropping it stops the watcher.
    _watching: Arc<Mutex<Option<Watching>>>,
    forwarding: JoinHandle<()>,
    /// The files of the last commits looked at, newest last, by commit and how renames were looked for.
    commit_files: Mutex<VecDeque<KeptFiles>>,
    /// The files of stashes looked at, by id.
    stash_files: Mutex<HashMap<String, Arc<CommitFiles>>>,
    /// The history list being read or read last, with a number of its own, which the search ranks over too.
    history: AsyncMutex<Option<(u64, Arc<HistoryReading>)>>,
    readings: AtomicU64,
    /// Blames still running, by the number the window got, so closing the view stops git.
    pub blames: Mutex<HashMap<u64, JoinHandle<()>>>,
    /// The last search, by list and text, so asking for its next rows doesn't search again.
    last_search: Mutex<Option<LastSearch>>,
    /// The one list in the last order asked for, by list version, so scrolling doesn't sort again.
    last_order: Mutex<Option<(u64, ChangesOrder, Arc<Vec<u32>>)>>,
    pub trees: Mutex<TreeCache>,
    /// The tag names the default remote had when last asked. None until it was asked, or when asking failed.
    pub remote_tags: Mutex<Option<BTreeSet<String>>>,
    /// Submodules the last change left off their recorded commit, for the window to update.
    pub left_behind: Mutex<Vec<String>>,
}

/// A commit's files, by the commit and how renames were looked for.
type KeptFiles = ((String, Renames), Arc<CommitFiles>);

/// The list searched, the text and what it found.
type LastSearch = (u64, String, Arc<CommitMatches>);

pub struct HistoryMatches {
    pub total: usize,
    pub rows: Vec<HistoryRow>,
    /// Where the commit asked about is among all the matches.
    pub kept_at: Option<usize>,
}

/// A commit never changes, so its list of files is worked out once.
const KEPT_COMMITS: usize = 8;

impl OpenRepo {
    pub async fn commit_files(&self, commit: &str, renames: Renames) -> AppResult<Arc<CommitFiles>> {
        let key = (commit.to_string(), renames);
        if let Some(files) = self.kept_files(|kept| kept == &key) {
            return Ok(files);
        }
        let files = Arc::new(self.checkout().commit_files(commit, renames).await?);
        if let Ok(mut kept) = self.commit_files.lock() {
            kept.retain(|(at, _)| at != &key);
            kept.push_back((key, files.clone()));
            while kept.len() > KEPT_COMMITS {
                kept.pop_front();
            }
        }
        Ok(files)
    }

    /// Files under a name of their own, like `old..new` for what a submodule moved by, so their diffs open through the
    /// same calls as a commit's.
    pub fn keep_files(&self, name: String, files: Arc<CommitFiles>) {
        if let Ok(mut kept) = self.stash_files.lock() {
            if kept.len() >= KEPT_COMMITS {
                kept.clear();
            }
            kept.insert(name, files);
        }
    }

    /// A stash's files, its untracked ones included. Kept like a commit's, so its diffs open through the same calls.
    pub async fn stash_files(&self, id: &str) -> AppResult<Arc<CommitFiles>> {
        if let Some(files) = self.stash_files.lock().ok().and_then(|kept| kept.get(id).cloned()) {
            return Ok(files);
        }
        let files = Arc::new(self.checkout().stash_files(id).await?);
        self.keep_files(id.to_string(), files.clone());
        Ok(files)
    }

    /// The list that looked hardest for renames, else a quick one made now. A stash's id gives the stash's files.
    pub async fn any_commit_files(&self, commit: &str) -> AppResult<Arc<CommitFiles>> {
        if let Some(files) = self.stash_files.lock().ok().and_then(|kept| kept.get(commit).cloned()) {
            return Ok(files);
        }
        // Two compared commits, whose list was dropped for newer ones while the window still shows it.
        if let Some((from, to)) = commit.strip_prefix("compare:").and_then(|range| range.split_once("..")) {
            let files = Arc::new(self.checkout().files_between(from, to).await?);
            self.keep_files(commit.to_string(), files.clone());
            return Ok(files);
        }
        let found = [Renames::All, Renames::UpTo(RENAME_LIMIT), Renames::No].into_iter().find_map(|renames| self.kept_files(|(at, how)| at == commit && *how == renames));
        match found {
            Some(files) => Ok(files),
            None => self.commit_files(commit, Renames::No).await,
        }
    }

    /// The list being read for `query`, a new one when `fresh` or when the query changed. A new one stops the old.
    pub async fn history(&self, query: HistoryQuery, fresh: bool) -> AppResult<(u64, Arc<HistoryReading>)> {
        let mut held = self.history.lock().await;
        if let Some((number, reading)) = held.as_ref()
            && !fresh
            && reading.query == query
        {
            return Ok((*number, reading.clone()));
        }
        if let Some((_, old)) = held.take() {
            old.stop();
        }
        let reading = Arc::new(self.checkout().read_history(query).await?);
        let number = self.readings.fetch_add(1, Ordering::Relaxed) + 1;
        *held = Some((number, reading.clone()));
        Ok((number, reading))
    }

    /// Stops git on the list being read and keeps what it found.
    pub async fn stop_history(&self) {
        if let Some((_, reading)) = self.history.lock().await.as_ref() {
            reading.stop();
        }
    }

    /// Stops the history being read and every blame still running, since git running in the folder would keep it
    /// from being moved or deleted on Windows.
    pub async fn stop_reading(&self) {
        self.stop_history().await;
        if let Ok(mut blames) = self.blames.lock() {
            for (_, blame) in blames.drain() {
                blame.abort();
            }
        }
    }

    /// Ranks the whole list once git is done with it.
    pub async fn search_history(&self, query: HistoryQuery, text: &str, best_first: bool, from: usize, count: usize, keep: Option<&str>) -> AppResult<HistoryMatches> {
        let (number, reading) = self.history(query, false).await?;
        let table = reading.all().await?;
        let cached = self.last_search.lock().ok().and_then(|last| last.as_ref().filter(|(at, typed, _)| *at == number && typed == text).map(|(_, _, found)| found.clone()));
        let found = match cached {
            Some(found) => found,
            None => {
                let searched = table.clone();
                let typed = text.to_string();
                let found = Arc::new(tauri::async_runtime::spawn_blocking(move || matching_commits(&searched, &typed)).await.map_err(|error| AppError::general(error.to_string()))?);
                if let Ok(mut last) = self.last_search.lock() {
                    *last = Some((number, text.to_string(), found.clone()));
                }
                found
            }
        };
        let order = if best_first { &found.best } else { &found.newest };
        let rows = order.iter().skip(from).take(count).map(|at| table[*at as usize].clone()).collect();
        let kept_at = keep.and_then(|id| order.iter().position(|at| table[*at as usize].commit.id == id));
        Ok(HistoryMatches { total: order.len(), rows, kept_at })
    }

    /// Positions in the one list of `snapshot`, the list of `version`, in this order.
    pub fn ordered(&self, version: u64, snapshot: &Snapshot, order: ChangesOrder) -> Arc<Vec<u32>> {
        if let Ok(last) = self.last_order.lock()
            && let Some((at, how, positions)) = last.as_ref()
            && *at == version
            && *how == order
        {
            return positions.clone();
        }
        let positions = Arc::new(ordered(snapshot, order));
        if let Ok(mut last) = self.last_order.lock() {
            *last = Some((version, order, positions.clone()));
        }
        positions
    }

    fn kept_files(&self, wanted: impl Fn(&(String, Renames)) -> bool) -> Option<Arc<CommitFiles>> {
        let kept = self.commit_files.lock().ok()?;
        kept.iter().rev().find(|(key, _)| wanted(key)).map(|(_, files)| files.clone())
    }

    pub fn checkout(&self) -> &Arc<Checkout> {
        self.diffs.checkout()
    }

    /// The list the window was last told about, with its version.
    pub fn snapshot(&self) -> (u64, Arc<Snapshot>) {
        self.current.lock().map(|current| current.clone()).unwrap_or_else(|_| (0, self.checkout().snapshot()))
    }

    pub fn summary(&self) -> StatusSummary {
        let (version, snapshot) = self.snapshot();
        summary(version, &snapshot, self.fresh.load(Ordering::Relaxed), &self.selection, &self.journal, self.checkout().status_millis())
    }

    /// Keeps a step for Undo, when there is one.
    pub fn done(&self, step: Option<Step>) {
        let Some(step) = step else { return };
        if let Ok(mut journal) = self.journal.lock() {
            journal.push(step);
        }
        self.undo_changed();
    }

    pub fn undo_changed(&self) {
        self.journal_changes.send_modify(|count| *count += 1);
    }

    /// Changes what's checked so Undo can take it back. `label` is what Undo says, like `unchecking a.txt`.
    pub fn select_undoably(&self, label: String, change: impl FnOnce(&mut Selection)) -> AppResult<StatusSummary> {
        let before = {
            let mut selection = self.selection.lock().map_err(|_| AppError::general("The list of checked files is damaged"))?;
            let before = selection.clone();
            change(&mut selection);
            before
        };
        self.remember_checks(label, before);
        Ok(self.summary())
    }

    /// What was checked before a change, for Undo.
    pub fn remember_checks(&self, label: String, before: Selection) {
        if let Ok(mut journal) = self.journal.lock() {
            journal.push_checks(label, before);
        }
        self.undo_changed();
    }

    /// Works on one path's choices without holding the selection, since carrying lines over compares two versions of
    /// the file. Done again when the path's choices changed meanwhile, and under the lock after a few tries.
    pub async fn with_path<R: Send + 'static>(&self, path: Vec<u8>, work: impl Fn(&mut Selection) -> R + Send + Sync + 'static) -> AppResult<R> {
        let damaged = || AppError::general("The list of checked files is damaged");
        let work = Arc::new(work);
        for _ in 0..3 {
            let before = self.selection.lock().map_err(|_| damaged())?.of(&path);
            let (mut after, doing) = (before.clone(), work.clone());
            let (after, result) = tauri::async_runtime::spawn_blocking(move || {
                let result = doing(&mut after);
                (after, result)
            })
            .await
            .map_err(|error| AppError::general(error.to_string()))?;
            if self.selection.lock().map_err(|_| damaged())?.put_back(&path, &before, after) {
                return Ok(result);
            }
        }
        Ok(work(&mut *self.selection.lock().map_err(|_| damaged())?))
    }

    /// Changes the selection and returns the list's new counts.
    pub fn select(&self, change: impl FnOnce(&mut Selection)) -> AppResult<StatusSummary> {
        change(&mut *self.selection.lock().map_err(|_| AppError::general("The list of checked files is damaged"))?);
        Ok(self.summary())
    }
}

impl Drop for OpenRepo {
    fn drop(&mut self) {
        self.forwarding.abort();
    }
}

fn summary(version: u64, snapshot: &Snapshot, fresh: bool, selection: &Mutex<Selection>, journal: &Mutex<Journal>, status_millis: u64) -> StatusSummary {
    let branch = &snapshot.branch;
    let (included, partly, lone) = selection
        .lock()
        .map(|selection| {
            let (included, partly) = selection.counts(snapshot);
            let lone = (included == 1)
                .then(|| snapshot.rows(Section::All, 0, usize::MAX).find(|entry| selection.included(entry.path) != Included::None))
                .flatten()
                .map(|entry| LoneChange {
                    path: String::from_utf8_lossy(entry.path).into_owned(),
                    original: entry.original.map(|path| String::from_utf8_lossy(path).into_owned()),
                    change: change_of(&entry),
                });
            (included, partly, lone)
        })
        .unwrap_or_default();
    let (undo, redo) = journal.lock().map(|journal| (journal.label(false), journal.label(true))).unwrap_or_default();
    StatusSummary {
        version,
        branch: BranchState {
            name: branch.name.clone(),
            commit: branch.commit.map(|oid| oid.to_string()),
            upstream: branch.upstream.clone(),
            ahead: branch.ahead_behind.map(|(ahead, _)| ahead),
            behind: branch.ahead_behind.map(|(_, behind)| behind),
            stashes: branch.stashes,
            operation: branch.operation.clone(),
        },
        conflicts: snapshot.section_len(Section::Conflicts),
        all: snapshot.section_len(Section::All),
        included,
        lone,
        partly,
        folded: snapshot.folded,
        fresh,
        undo,
        redo,
        status_millis,
    }
}

/// Also true for the folder itself.
fn is_inside(path: &Path, folder: &Path) -> bool {
    match (std::fs::canonicalize(path), std::fs::canonicalize(folder)) {
        (Ok(path), Ok(folder)) => path.starts_with(folder),
        _ => path.starts_with(folder),
    }
}

/// A short name for a folder that stays the same between runs.
fn folder_key(path: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.to_string_lossy().to_lowercase().bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Where an open repository's author profile comes from, and what signs with its key.
pub struct AuthorSources {
    pub accounts: Arc<AccountStore>,
    pub repositories: Arc<RepositoryStore>,
    pub helper: Arc<SharedHelper>,
    pub transport: Arc<Transport>,
}

/// The checkouts that are open in a tab.
pub struct GitManager {
    data_dir: PathBuf,
    authors: Option<AuthorSources>,
    git: AsyncMutex<Option<Arc<Git>>>,
    /// The git of each WSL distribution a repository was opened in.
    wsl_git: AsyncMutex<HashMap<String, Arc<Git>>>,
    /// The git of each saved SSH host a repository was opened on, by the host's id.
    ssh_git: AsyncMutex<HashMap<String, Arc<Git>>>,
    ssh_hosts: Option<Arc<SshHosts>>,
    open: Mutex<HashMap<String, Arc<OpenRepo>>>,
    /// What's checked in each repository, kept while Fran runs, so switching away and back keeps it.
    selections: Mutex<HashMap<String, Arc<Mutex<Selection>>>>,
    /// What Undo takes back, per checkout folder, shared by the tabs that have it open.
    journals: Mutex<HashMap<String, SharedJournal>>,
}

/// A journal and the signal that it changed.
type SharedJournal = (Arc<Mutex<Journal>>, Arc<watch::Sender<u64>>);

impl GitManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            authors: None,
            git: AsyncMutex::new(None),
            wsl_git: AsyncMutex::new(HashMap::new()),
            ssh_git: AsyncMutex::new(HashMap::new()),
            ssh_hosts: None,
            open: Mutex::new(HashMap::new()),
            selections: Mutex::new(HashMap::new()),
            journals: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_authors(mut self, authors: AuthorSources) -> Self {
        self.authors = Some(authors);
        self
    }

    pub fn with_ssh_hosts(mut self, hosts: Arc<SshHosts>) -> Self {
        self.ssh_hosts = Some(hosts);
        self
    }

    /// The git of a saved SSH host, logged in to with `prompts` the first time.
    pub async fn ssh_git(&self, host_id: &str, prompts: &dyn Prompts) -> AppResult<Arc<Git>> {
        let hosts = self.ssh_hosts.as_ref().ok_or_else(|| AppError::general("Repositories on SSH hosts aren't available here"))?;
        // Logs in again when the connection dropped since, with these prompts, before taking the lock, so a question
        // for one host never holds up the others.
        let remote = hosts.host(host_id, prompts).await.map_err(AppError::general)?;
        let mut found = self.ssh_git.lock().await;
        if let Some(git) = found.get(host_id) {
            return Ok(git.clone());
        }
        let git = Git::on_ssh(remote).await?;
        found.insert(host_id.to_string(), git.clone());
        Ok(git)
    }

    /// Lets the connection to a host go once no checkout on it is open.
    pub async fn release_host_if_unused(&self, host_id: &str) {
        let used = self.open.lock().map(|open| open.values().any(|repo| git_engine::remote::split(repo.checkout().root()).is_some_and(|(id, _)| id == host_id))).unwrap_or(true);
        if used {
            return;
        }
        self.ssh_git.lock().await.remove(host_id);
        if let Some(hosts) = &self.ssh_hosts {
            hosts.forget(host_id);
        }
    }

    /// Who the repository's commits are made as: its account, unless its own config names an author, else git's
    /// config. Signed with the key `signing_key_for` picks.
    pub async fn apply_author(&self, repo: &OpenRepo) {
        let Some(sources) = &self.authors else {
            return;
        };
        let repository = self.repository_at(&sources.repositories, &repo.place).ok();
        let accounts = sources.accounts.read(Clone::clone).unwrap_or_default();
        let account = repository.as_ref().and_then(|repository| accounts.account_of(repository)).cloned();
        let key = repository.as_ref().and_then(|repository| accounts.signing_key_for(repository, account.as_ref()));
        let author = match account.as_ref().and_then(|account| Some((account.author_name(), account.email.clone()?))) {
            Some(author) if !repo.checkout().has_own_author().await => Some(author),
            _ => None,
        };
        let signing = match key.as_deref().map(|key| sources.transport.signer(key)) {
            Some((public_key, signer)) => match sources.helper.get().await {
                Ok(server) => Some(Signing { server, public_key, signer }),
                Err(error) => {
                    eprintln!("Commits in {} can't be signed: {}", repo.repository, error.message);
                    None
                }
            },
            None => None,
        };
        repo.checkout().sign_with(signing);
        repo.checkout().commit_as(author);
    }

    /// After an account, a signing key or a repository's account changed, here or on another computer.
    pub async fn apply_authors(&self) {
        let open: Vec<Arc<OpenRepo>> = self.open.lock().map(|open| open.values().cloned().collect()).unwrap_or_default();
        for repo in open {
            self.apply_author(&repo).await;
        }
    }

    /// The repository at an `OpenRepo.place`. A submodule is its parent with its own remotes, and has to be open, so the
    /// window can't name just any folder.
    pub fn repository_at(&self, repositories: &RepositoryStore, place: &str) -> AppResult<Repository> {
        let id = place.split_once('|').map_or(place, |(id, _)| id);
        let mut found = repositories.read(|file| file.repositories.iter().find(|saved| saved.id == id).cloned())?.ok_or_else(|| AppError::not_found("This repository is gone"))?;
        if id != place {
            let open = self.lock()?.values().find(|repo| repo.place == place).cloned();
            found.remotes = remotes_of(open.ok_or_else(|| AppError::not_found("This submodule isn't open anymore"))?.checkout());
        }
        Ok(found)
    }

    fn journal_of(&self, key: &str) -> SharedJournal {
        let load = || (Arc::new(Mutex::new(Journal::load(self.data_dir.join("git_undo").join(format!("{key}.json"))))), Arc::new(watch::Sender::new(0)));
        match self.journals.lock() {
            Ok(mut kept) => kept.entry(key.to_string()).or_insert_with(load).clone(),
            Err(_) => load(),
        }
    }

    fn selection_of(&self, repository: &str) -> Arc<Mutex<Selection>> {
        match self.selections.lock() {
            Ok(mut kept) => kept.entry(repository.to_string()).or_default().clone(),
            Err(_) => Arc::default(),
        }
    }

    pub async fn git(&self) -> AppResult<Arc<Git>> {
        let mut found = self.git.lock().await;
        if let Some(git) = found.as_ref() {
            return Ok(git.clone());
        }
        let git = Git::find(&[]).await?;
        *found = Some(git.clone());
        Ok(git)
    }

    /// The git that runs for a folder: this computer's, or for a WSL folder the one in its distribution.
    pub async fn git_for(&self, path: &Path) -> AppResult<Arc<Git>> {
        if let Some((host_id, _)) = git_engine::remote::split(path) {
            return self.ssh_git(&host_id, &NoPrompts).await;
        }
        let Host::Wsl { distro } = Host::of_path(path) else {
            return self.git().await;
        };
        let mut found = self.wsl_git.lock().await;
        if let Some(git) = found.get(&distro) {
            return Ok(git.clone());
        }
        let git = Git::in_wsl(&distro).await?;
        found.insert(distro, git.clone());
        Ok(git)
    }

    /// Shows the list saved the last time at once, then asks git and follows changes on disk.
    /// `selection` names what's checked, which a worktree or submodule keeps apart from its repository's.
    pub async fn open(&self, repository: String, place: String, selection: &str, path: &Path, events: Channel<GitEvent>) -> AppResult<(String, Arc<OpenRepo>)> {
        let checkout = Checkout::open(self.git_for(path).await?, path).await?;
        let key = folder_key(checkout.root());
        let saved_at = self.data_dir.join("git_cache").join(format!("{key}.status"));
        if let Ok(saved) = tokio::fs::read(&saved_at).await {
            let _ = checkout.show_saved(&saved);
        }
        let diffs = Diffs::new(checkout.clone());
        let discarded = Arc::new(Discarded::new(self.data_dir.join("git_discarded").join(&key)));
        let current = Arc::new(Mutex::new((1, checkout.snapshot())));
        let fresh = Arc::new(AtomicBool::new(false));
        let watching = Arc::new(Mutex::new(None));
        let selection = self.selection_of(selection);
        let (journal, journal_changes) = self.journal_of(&key);
        let following = Following {
            checkout: checkout.clone(),
            diffs: diffs.clone(),
            current: current.clone(),
            fresh: fresh.clone(),
            watching: watching.clone(),
            selection: selection.clone(),
            journal: journal.clone(),
            journal_changes: journal_changes.subscribe(),
        };
        let forwarding = tauri::async_runtime::spawn(follow(following, events, saved_at));
        let repo = Arc::new(OpenRepo { repository, place, diffs, discarded, selection, journal, journal_changes, current, fresh, _watching: watching, forwarding,
            commit_files: Mutex::new(VecDeque::new()),
            stash_files: Mutex::new(HashMap::new()),
            history: AsyncMutex::new(None),
            readings: AtomicU64::new(0),
            blames: Mutex::new(HashMap::new()),
            last_search: Mutex::new(None),
            last_order: Mutex::new(None),
            trees: Mutex::new(TreeCache::default()),
            remote_tags: Mutex::new(None),
            left_behind: Mutex::default(),
        });
        let id = uuid::Uuid::new_v4().to_string();
        self.lock()?.insert(id.clone(), repo.clone());
        Ok((id, repo))
    }

    /// A checkout opened only to read from, like a submodule whose changes the parent shows. Nothing watches it, and
    /// nothing it does is kept for Undo.
    pub async fn open_for_reads(&self, checkout: Arc<Checkout>, place: String) -> AppResult<String> {
        checkout.refresh().await?;
        let key = folder_key(checkout.root());
        let diffs = Diffs::new(checkout.clone());
        let current = Arc::new(Mutex::new((1, checkout.snapshot())));
        let repo = Arc::new(OpenRepo {
            repository: String::new(),
            place,
            diffs,
            discarded: Arc::new(Discarded::new(self.data_dir.join("git_discarded").join(&key))),
            selection: Arc::default(),
            // Nothing is pushed to it, so it never writes a file.
            journal: Arc::new(Mutex::new(Journal::load(PathBuf::new()))),
            journal_changes: Arc::new(watch::Sender::new(0)),
            current,
            fresh: Arc::new(AtomicBool::new(true)),
            _watching: Arc::new(Mutex::new(None)),
            forwarding: tauri::async_runtime::spawn(async {}),
            commit_files: Mutex::new(VecDeque::new()),
            stash_files: Mutex::new(HashMap::new()),
            history: AsyncMutex::new(None),
            readings: AtomicU64::new(0),
            blames: Mutex::new(HashMap::new()),
            last_search: Mutex::new(None),
            last_order: Mutex::new(None),
            trees: Mutex::new(TreeCache::default()),
            remote_tags: Mutex::new(None),
            left_behind: Mutex::default(),
        });
        let id = uuid::Uuid::new_v4().to_string();
        self.lock()?.insert(id.clone(), repo);
        Ok(id)
    }

    /// Open checkouts of the repository whose git folder is `common_dir` read their config again, since it was changed
    /// through another `Checkout`.
    pub async fn config_changed(&self, common_dir: &Path) {
        let open: Vec<Arc<OpenRepo>> = self.open.lock().map(|open| open.values().cloned().collect()).unwrap_or_default();
        for repo in open.into_iter().filter(|repo| repo.checkout().common_dir() == common_dir) {
            let _ = repo.checkout().reload_config().await;
            // An author set in the repository's own config takes over from its account's.
            self.apply_author(&repo).await;
        }
    }

    pub fn get(&self, id: &str) -> AppResult<Arc<OpenRepo>> {
        self.lock()?.get(id).cloned().ok_or_else(|| AppError::not_found("This repository isn't open anymore"))
    }

    /// Ends the checkout's git processes at once, since calls still running on it would keep them, and with them the
    /// folder on Windows.
    pub async fn close(&self, id: &str) -> AppResult<()> {
        let closed = self.lock()?.remove(id);
        if let Some(repo) = closed {
            repo.stop_reading().await;
            repo.checkout().close().await;
            if let Some((host_id, _)) = git_engine::remote::split(repo.checkout().root()) {
                self.release_host_if_unused(&host_id).await;
            }
        }
        Ok(())
    }

    /// Stops git in the folder and its submodules, so Windows can move or delete it. Open checkouts still work after,
    /// they start a new git for each read.
    pub async fn release_folder(&self, folder: &Path) {
        let open: Vec<Arc<OpenRepo>> = self.open.lock().map(|open| open.values().cloned().collect()).unwrap_or_default();
        for repo in open.into_iter().filter(|repo| is_inside(repo.checkout().root(), folder)) {
            repo.stop_reading().await;
            repo.checkout().close().await;
        }
    }

    pub fn close_all(&self) {
        if let Ok(mut open) = self.open.lock() {
            open.clear();
        }
    }

    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, HashMap<String, Arc<OpenRepo>>>> {
        self.open.lock().map_err(|_| AppError::general("The list of open repositories is damaged"))
    }
}

/// What the task that follows a checkout shares with its `OpenRepo`.
struct Following {
    checkout: Arc<Checkout>,
    diffs: Arc<Diffs>,
    current: Arc<Mutex<(u64, Arc<Snapshot>)>>,
    fresh: Arc<AtomicBool>,
    watching: Arc<Mutex<Option<Watching>>>,
    selection: Arc<Mutex<Selection>>,
    journal: Arc<Mutex<Journal>>,
    journal_changes: watch::Receiver<u64>,
}

/// Conflicts whose markers are gone are staged, also when only the file changed and the list didn't. Runs on its
/// own, since staging waits for the write turn.
fn stage_resolved(checkout: &Arc<Checkout>) {
    let checkout = checkout.clone();
    tauri::async_runtime::spawn(async move {
        if checkout.snapshot().section_len(Section::Conflicts) > 0 {
            let _ = checkout.stage_resolved_conflicts().await;
        }
    });
}

/// Asks git for the real list, starts watching and passes every new list on until the repository is closed.
async fn follow(following: Following, events: Channel<GitEvent>, saved_at: PathBuf) {
    let Following { checkout, diffs, current, fresh, watching, selection, journal, mut journal_changes } = following;
    let mut snapshots = checkout.snapshots();
    let mut edits = checkout.edits();
    let warming = diffs.clone();
    tauri::async_runtime::spawn(async move { warming.warm_up().await });

    // Watching starts before the first list, so an edit made while git lists is refreshed after it, not missed.
    let failures = events.clone();
    let watcher = checkout
        .watch(move |error| {
            let _ = failures.send(GitEvent::RefreshFailed { message: error.map(|error| error.message) });
        })
        .await;
    let (_never, mut limited) = watch::channel(false);
    let mut hearing_limits = false;
    let mut polled = false;
    match watcher {
        Ok(watcher) => {
            polled = watcher.polled();
            limited = watcher.limited();
            limited.mark_changed();
            hearing_limits = true;
            if let Ok(mut held) = watching.lock() {
                *held = Some(watcher);
            }
        }
        Err(error) => {
            let _ = events.send(GitEvent::RefreshFailed { message: Some(error.message) });
        }
    }
    let first = checkout.refresh().await;
    fresh.store(true, Ordering::Relaxed);
    if let Err(error) = &first {
        let _ = events.send(GitEvent::RefreshFailed { message: Some(error.message.clone()) });
    }
    // The first real list always goes out, also when it's the same as the saved one, since it's now fresh.
    snapshots.mark_changed();
    loop {
        tokio::select! {
            changed = snapshots.changed() => {
                if changed.is_err() {
                    break;
                }
                let snapshot = snapshots.borrow_and_update().clone();
                let version = match current.lock() {
                    Ok(mut current) => {
                        *current = (current.0 + 1, snapshot.clone());
                        current.0
                    }
                    Err(_) => break,
                };
                if let Ok(mut selection) = selection.lock() {
                    selection.keep_only(&snapshot);
                }
                if events.send(GitEvent::Status { status: summary(version, &snapshot, true, &selection, &journal, checkout.status_millis()) }).is_err() {
                    break;
                }
                stage_resolved(&checkout);
                let saved = snapshot.to_porcelain();
                let at = saved_at.clone();
                tauri::async_runtime::spawn_blocking(move || crate::json_store::write_atomic(&at, &saved));
            }
            changed = journal_changes.changed() => {
                if changed.is_err() {
                    break;
                }
                journal_changes.borrow_and_update();
                let Ok((version, snapshot)) = current.lock().map(|current| current.clone()) else { break };
                if events.send(GitEvent::Status { status: summary(version, &snapshot, fresh.load(Ordering::Relaxed), &selection, &journal, checkout.status_millis()) }).is_err() {
                    break;
                }
            }
            changed = edits.changed() => {
                if changed.is_err() {
                    break;
                }
                edits.borrow_and_update();
                if events.send(GitEvent::Edited).is_err() {
                    break;
                }
                stage_resolved(&checkout);
            }
            changed = limited.changed(), if hearing_limits => {
                if changed.is_err() {
                    hearing_limits = false;
                    continue;
                }
                if *limited.borrow_and_update() && events.send(GitEvent::WatchLimited { polled }).is_err() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::commands::{compare_ids, open_checkout};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_comparisons_files_still_open_after_many_others_were_looked_at() {
        let dir = std::env::temp_dir().join(format!("fran-compared-{}", uuid::Uuid::new_v4()));
        let app = dir.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let manager = GitManager::new(dir.join("data"));
        let git = manager.git().await.unwrap();
        git.command(&app).args(["init", "--quiet"]).run().await.unwrap();
        let mut commits = Vec::new();
        for at in 0..=KEPT_COMMITS + 2 {
            std::fs::write(app.join(format!("{at}.txt")), "text\n").unwrap();
            git.command(&app).args(["add", "--all"]).run().await.unwrap();
            git.command(&app).args(["-c", "user.name=Fran", "-c", "user.email=fran@corp.example", "commit", "--quiet", "--no-gpg-sign", "-m", "Add a file"]).run().await.unwrap();
            commits.push(git.command(&app).args(["rev-parse", "HEAD"]).text().await.unwrap().trim().to_string());
        }
        let (_, repo) = open_checkout(&manager, app, "r1", None, Channel::new(|_| Ok(()))).await.unwrap();
        for other in &commits[1..] {
            compare_ids(&repo, commits[0].clone(), other.clone(), false).await.unwrap();
        }

        let files = repo.any_commit_files(&format!("compare:{}..{}", commits[0], commits[1])).await.unwrap();
        assert_eq!(files.files.iter().map(|file| file.path.as_slice()).collect::<Vec<_>>(), [b"1.txt"]);
        manager.close_all();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
