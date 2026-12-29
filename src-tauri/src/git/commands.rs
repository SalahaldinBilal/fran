use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use git_engine::branches::BranchInfo;
use git_engine::commit::CommitOptions;
use git_engine::diff::Whitespace;
use git_engine::diff::open::{Compared, Opened, comparison};
use git_engine::diff::rows::{Options, Point, Reveal, Row, SideName, View};
use git_engine::diff::sides::Comparison;
use git_engine::diff::stage::Picks;
use git_engine::diff::text::Text;
use git_engine::discarded::KeptWork;
use git_engine::history::{CommitFile, CommitSummary, RENAME_LIMIT, Renames};
use git_engine::locks::{LockHolder, lock_in_message};
use git_engine::log::{HistoryPage, HistoryQuery, HistoryRow};
use git_engine::message::CommitMessage;
use git_engine::reflog::ReflogEntry;
use git_engine::selection::{Included, Selection, commit_selected};
use git_engine::speed::Speedups;
use git_engine::staging::LinesAction;
use git_engine::tags::{NewTag, TagInfo, Tags};
use git_engine::Checkout;
use git_engine::trust::{UntrustedFolder, trust, untrusted};
use git_engine::status::{Entry, Kind, Section, Snapshot, UNCHANGED};
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::ipc::{Channel, Response};

use super::manager::{GitEvent, GitManager, OpenRepo, StatusSummary};
use super::tree::{ListKey, Node, Tree};
use crate::error::{AppError, AppResult};
use crate::git_store::{GitLocalStore, RepositoryStore, checkout_key, note_remotes, path_of};

/// Sent along with a diff that was just opened, so the first screen needs no second call.
const FIRST_ROWS: u32 = 200;
const MOST_ROWS: u32 = 2_000;
const MOST_LIST_ROWS: usize = 1_000;
const MOST_IMAGE_BYTES: u64 = 50 * 1024 * 1024;
const LINE_EVERY: Duration = Duration::from_millis(100);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedCheckout {
    id: String,
    root: String,
    status: StatusSummary,
    /// Folders open in the changes tree the last time.
    open: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffShape {
    /// Drawn lines, with wrapping.
    height: u32,
    columns: u32,
}

impl DiffShape {
    fn of(view: &View) -> Self {
        Self { height: view.height(), columns: view.columns() }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OpenedDiff {
    #[serde(rename_all = "camelCase")]
    Text {
        id: u64,
        shape: DiffShape,
        rows: Vec<Row>,
        added: u32,
        removed: u32,
        changes: usize,
        old_lines: u32,
        new_lines: u32,
        old_bytes: usize,
        new_bytes: usize,
        /// Whether lines of it can be picked.
        partial: bool,
        /// In the one list, the changed lines left out of the commit.
        off: Option<PickedLines>,
        /// A line left out of an older version of the file was edited, so its new version is in.
        reset: bool,
    },
    Binary { old: u64, new: u64 },
    TooLarge { old: u64, new: u64 },
    Submodule { old: Option<String>, new: Option<String> },
}

impl OpenedDiff {
    fn from(opened: Opened) -> AppResult<Self> {
        Ok(match opened.compared {
            Compared::Binary { old, new } => Self::Binary { old, new },
            Compared::TooLarge { old, new } => Self::TooLarge { old, new },
            Compared::Submodule { old, new } => Self::Submodule { old: old.map(|oid| oid.to_string()), new: new.map(|oid| oid.to_string()) },
            Compared::Text { diff, partial } => {
                let (id, view) = opened.view.ok_or_else(|| AppError::general("This diff couldn't be laid out"))?;
                let view = view.lock().map_err(|_| AppError::general("This diff is damaged. Open it again."))?;
                Self::Text {
                    id,
                    shape: DiffShape::of(&view),
                    rows: view.rows(0, FIRST_ROWS),
                    added: diff.added,
                    removed: diff.removed,
                    changes: diff.changes.len(),
                    old_lines: diff.old.len(),
                    new_lines: diff.new.len(),
                    old_bytes: diff.old.bytes().len(),
                    new_bytes: diff.new.bytes().len(),
                    partial,
                    off: None,
                    reset: false,
                }
            }
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GapReveal {
    Down { lines: u32 },
    Up { lines: u32 },
    All,
}

impl From<GapReveal> for Reveal {
    fn from(reveal: GapReveal) -> Self {
        match reveal {
            GapReveal::Down { lines } => Self::Down(lines),
            GapReveal::Up { lines } => Self::Up(lines),
            GapReveal::All => Self::All,
        }
    }
}

/// Changed lines as the window counts them, from 0.
#[derive(Serialize, Deserialize)]
pub struct PickedLines {
    old: Vec<(u32, u32)>,
    new: Vec<(u32, u32)>,
}

impl From<Picks> for PickedLines {
    fn from(picks: Picks) -> Self {
        let pairs = |ranges: Vec<std::ops::Range<u32>>| ranges.into_iter().map(|range| (range.start, range.end)).collect();
        Self { old: pairs(picks.old), new: pairs(picks.new) }
    }
}

impl From<PickedLines> for Picks {
    fn from(lines: PickedLines) -> Self {
        let ranges = |pairs: Vec<(u32, u32)>| pairs.into_iter().filter(|(start, end)| start < end).map(|(start, end)| start..end).collect();
        Self { old: ranges(lines.old), new: ranges(lines.new) }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusRow {
    /// As shown. A path that isn't UTF-8 is found again by this.
    path: String,
    original: Option<String>,
    /// Git's letters, `.` for none.
    staged: String,
    unstaged: String,
    kind: &'static str,
    submodule: bool,
    work_only: bool,
    /// All of it that a commit can take is in, so its box leaves it out. A submodule with work inside is never all in.
    full: bool,
    /// What changed since the last commit: `A`, `M`, `D`, `R`, or `!` for a conflict.
    change: &'static str,
    included: Included,
    /// How deep in the tree, 0 in the flat list.
    depth: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRow {
    /// With a `/` at the end.
    path: String,
    /// Can be several folders, like `components/Diff`, when the ones above hold nothing else.
    name: String,
    depth: u32,
    files: usize,
    /// Files with a conflict among them.
    conflicts: usize,
    included: Included,
    full: bool,
    open: bool,
}

#[derive(Serialize)]
#[serde(tag = "row", rename_all = "camelCase")]
pub enum ListRow {
    File(StatusRow),
    Folder(FolderRow),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusPage {
    version: u64,
    /// Rows in the section, or matching the filter. Folders count in the tree.
    total: usize,
    /// Files among them.
    files: usize,
    rows: Vec<ListRow>,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LineCounts {
    added: u32,
    removed: u32,
}

impl LineCounts {
    fn add(&mut self, counts: &git_engine::diff::open::Counts) {
        self.added = self.added.saturating_add(counts.added);
        self.removed = self.removed.saturating_add(counts.removed);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitFileRow {
    path: String,
    original: Option<String>,
    status: String,
}

impl CommitFileRow {
    pub fn of(file: &CommitFile) -> Self {
        Self { path: shown(&file.path), original: file.original.as_deref().map(shown), status: (file.status as char).to_string() }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitFileList {
    files: Vec<CommitFileRow>,
    renames_skipped: bool,
}

/// How hard to look for moved files: not at all, like git within `diff.renameLimit`, or however long it takes.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenameSearch {
    None,
    Limited,
    All,
}

/// How the one list is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangesOrder {
    #[default]
    Path,
    /// By the file's own name, whatever folder it's in.
    Name,
    /// Conflicts, then added, changed, renamed and deleted files.
    Change,
}

fn shown(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

pub fn change_of(entry: &Entry<'_>) -> &'static str {
    match entry.kind {
        Kind::Unmerged(_) => "!",
        Kind::Renamed(_) if entry.worktree_mode != 0 => "R",
        Kind::Untracked => "A",
        _ if entry.worktree_mode == 0 => "D",
        _ if entry.head.mode == 0 => "A",
        _ => "M",
    }
}

fn is_conflict(entry: &Entry<'_>) -> bool {
    matches!(entry.kind, Kind::Unmerged(_))
}

fn change_rank(change: &str) -> u8 {
    match change {
        "!" => 0,
        "A" => 1,
        "M" => 2,
        "R" => 3,
        _ => 4,
    }
}

fn file_name(path: &[u8]) -> String {
    let path = path.strip_suffix(b"/").unwrap_or(path);
    let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or(path);
    String::from_utf8_lossy(name).to_lowercase()
}

/// Positions in the one list in this order, conflicts always first. Ties keep path order.
pub fn ordered(snapshot: &Snapshot, order: ChangesOrder) -> Vec<u32> {
    let entries: Vec<Entry<'_>> = snapshot.rows(Section::All, 0, usize::MAX).collect();
    let mut positions: Vec<u32> = (0..entries.len() as u32).collect();
    match order {
        ChangesOrder::Path => {}
        ChangesOrder::Name => {
            let names: Vec<String> = entries.iter().map(|entry| file_name(entry.path)).collect();
            positions.sort_by(|a, b| names[*a as usize].cmp(&names[*b as usize]).then(a.cmp(b)));
        }
        ChangesOrder::Change => positions.sort_by_key(|at| (change_rank(change_of(&entries[*at as usize])), *at)),
    }
    positions.sort_by_key(|at| !is_conflict(&entries[*at as usize]));
    positions
}

fn row(entry: &Entry<'_>, selection: &Selection) -> ListRow {
    ListRow::File(file_row(entry, selection, 0))
}

/// A submodule on its recorded commit with only work of its own, which a commit here can't take.
fn work_only(entry: &Entry<'_>) -> bool {
    entry.submodule.is && !entry.submodule.moved && entry.staged == b'.'
}

/// Like GitHub Desktop: a submodule's own work never goes in, so a moved one with work shows partly in.
fn shown_included(entry: &Entry<'_>, selection: &Selection) -> Included {
    match selection.included(entry.path) {
        _ if work_only(entry) => Included::None,
        Included::All if entry.submodule.modified || entry.submodule.untracked => Included::Some,
        other => other,
    }
}

fn file_row(entry: &Entry<'_>, selection: &Selection, depth: u32) -> StatusRow {
    StatusRow {
        depth,
        change: change_of(entry),
        included: shown_included(entry, selection),
        work_only: work_only(entry),
        full: selection.included(entry.path) == Included::All,
        path: shown(entry.path),
        original: entry.original.map(shown),
        staged: (entry.staged as char).to_string(),
        unstaged: (entry.unstaged as char).to_string(),
        kind: match entry.kind {
            Kind::Tracked => "tracked",
            Kind::Renamed(_) => "renamed",
            Kind::Unmerged(_) => "conflict",
            Kind::Untracked => "untracked",
        },
        submodule: entry.submodule.is,
    }
}

/// Paths as the window shows them, back to the bytes git knows. One that left the list since is passed on as it is.
fn paths_of(snapshot: &Snapshot, paths: &[String]) -> Vec<Vec<u8>> {
    paths.iter().map(|path| snapshot.find_shown(path).map_or_else(|| path.as_bytes().to_vec(), |entry| entry.path.to_vec())).collect()
}

/// Every row of a section, or the ones the filter shows.
fn comparison_of(repo: &OpenRepo, path: &str, section: Section) -> AppResult<Comparison> {
    let snapshot = repo.checkout().snapshot();
    let entry = snapshot.find_shown(path).ok_or_else(|| AppError::not_found(format!("{path} isn't changed anymore")))?;
    if section == Section::Staged && entry.staged == UNCHANGED {
        return Err(AppError::not_found(format!("{path} isn't staged anymore")));
    }
    Ok(comparison(&entry, section))
}

/// Laying a large file out again takes a while, so it's kept off the threads that answer everything else.
async fn with_view<R: Send + 'static>(manager: &GitManager, checkout: &str, diff: u64, act: impl FnOnce(&mut View) -> R + Send + 'static) -> AppResult<R> {
    let view = manager.get(checkout)?.diffs.view(diff)?;
    let run = move || view.lock().map(|mut view| act(&mut view)).map_err(|_| AppError::general("This diff is damaged. Open it again."));
    tauri::async_runtime::spawn_blocking(run).await.map_err(|error| AppError::general(error.to_string()))?
}

/// `inside` opens one of the repository's worktrees or a submodule in its folder instead of the repository itself.
#[tauri::command]
pub async fn git_open(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    repository: String,
    inside: Option<String>,
    events: Channel<GitEvent>,
) -> AppResult<OpenedCheckout> {
    let root = path_of(&local, &repository)?;
    // On an SSH host this logs in first, without asking anything. The window logs in with its questions before.
    manager.git_for(&root).await?;
    let there = root.clone();
    if !git_engine::fs::off_thread(move || Ok(git_engine::fs::is_dir(there))).await.unwrap_or(false) {
        return Err(AppError::not_found(format!("{} isn't there anymore", root.display())));
    }
    let (id, repo) = open_checkout(&manager, root, &repository, inside.as_deref(), events).await?;
    let selection = checkout_key(&repository, inside.as_deref());
    manager.apply_author(&repo).await;
    if inside.is_none() {
        note_remotes(&repositories, &repository, repo.checkout())?;
    }
    let open = local.read(|file| file.open_folders.get(&selection).cloned().unwrap_or_default())?;
    local.update(move |file| {
        file.last_opened = Some(repository);
        Ok(())
    })?;
    Ok(OpenedCheckout { id, root: repo.checkout().root().to_string_lossy().into_owned(), status: repo.summary(), open })
}

pub async fn open_checkout(manager: &GitManager, root: PathBuf, repository: &str, inside: Option<&str>, events: Channel<GitEvent>) -> AppResult<(String, Arc<OpenRepo>)> {
    let key = checkout_key(repository, inside);
    let (path, submodule) = match inside {
        Some(inside) => belongs_to(manager, &root, Path::new(inside)).await?,
        None => (root, false),
    };
    let place = if submodule { key.clone() } else { repository.to_string() };
    manager.open(repository.to_string(), place, &key, &path, events).await
}

/// Kept on this computer only, so the tree opens with the same folders open after a restart.
#[tauri::command]
pub async fn git_set_open_folders(local: State<'_, Arc<GitLocalStore>>, repository: String, inside: Option<String>, folders: Vec<String>) -> AppResult<()> {
    let key = checkout_key(&repository, inside.as_deref());
    local.update(move |file| {
        if folders.is_empty() {
            file.open_folders.remove(&key);
        } else {
            file.open_folders.insert(key, folders);
        }
        Ok(())
    })
}

/// The folders that still hold a changed file.
#[tauri::command]
pub async fn git_folders_with_changes(manager: State<'_, Arc<GitManager>>, checkout: String, folders: Vec<String>) -> AppResult<Vec<String>> {
    let snapshot = manager.get(&checkout)?.checkout().snapshot();
    Ok(folders.into_iter().filter(|folder| snapshot.rows(Section::All, 0, usize::MAX).any(|entry| entry.path.starts_with(folder.as_bytes()))).collect())
}

/// A folder that's one of the repository's worktrees, or a repository inside its folder like a submodule, which the
/// second value says.
pub async fn belongs_to(manager: &GitManager, root: &Path, inside: &Path) -> AppResult<(PathBuf, bool)> {
    let refused = || AppError::general(format!("{} isn't part of this repository", inside.display()));
    let same_host = git_engine::remote::split(root).map(|(host, _)| host) == git_engine::remote::split(inside).map(|(host, _)| host);
    let absolute = inside.is_absolute() || git_engine::remote::is_remote(inside);
    if !absolute || !same_host || !git_engine::fs::is_dir(inside) {
        return Err(refused());
    }
    let git = manager.git_for(root).await?;
    let parent = Checkout::open(git.clone(), root).await?;
    let child = Checkout::open(git, inside).await?;
    let real = |path: &Path| git_engine::fs::canonicalize(path).ok();
    let same = |a: &Path, b: &Path| real(a).zip(real(b)).is_some_and(|(a, b)| a == b);
    let worktree = same(parent.common_dir(), child.common_dir());
    let nested = real(child.root()).zip(real(parent.root())).is_some_and(|(child, parent)| child != parent && child.starts_with(parent));
    if worktree || nested { Ok((child.root().to_path_buf(), !worktree)) } else { Err(refused()) }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockInfo {
    path: String,
    age_seconds: u64,
    holders: Vec<LockHolder>,
}

/// The lock file a git error named, while it's still there. None when the message names none or it's gone.
#[tauri::command]
pub async fn git_lock_info(manager: State<'_, Arc<GitManager>>, checkout: String, message: String) -> AppResult<Option<LockInfo>> {
    let Some(named) = lock_in_message(&message) else {
        return Ok(None);
    };
    let found = manager.get(&checkout)?.checkout().lock_file(&named).await?;
    Ok(found.map(|lock| LockInfo { path: lock.path.to_string_lossy().into_owned(), age_seconds: lock.age.as_secs(), holders: lock.holders }))
}

/// Refused while a process has it open.
#[tauri::command]
pub async fn git_remove_lock(manager: State<'_, Arc<GitManager>>, checkout: String, path: String) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().remove_lock(PathBuf::from(path)).await?)
}

/// Who owns a folder git refuses to open, None when git doesn't refuse it for that.
#[tauri::command]
pub async fn git_untrusted_folder(manager: State<'_, Arc<GitManager>>, path: String) -> AppResult<Option<UntrustedFolder>> {
    Ok(untrusted(&manager.git_for(Path::new(&path)).await?, Path::new(&path)).await?)
}

/// Adds the folder git names to `safe.directory` in the user's git config. Asked again here, so only what git
/// refuses is ever trusted.
#[tauri::command]
pub async fn git_trust_folder(manager: State<'_, Arc<GitManager>>, path: String) -> AppResult<()> {
    let git = manager.git_for(Path::new(&path)).await?;
    match untrusted(&git, Path::new(&path)).await? {
        Some(folder) => Ok(trust(&git, &folder).await?),
        None => Ok(()),
    }
}

/// What git could do to make a status faster that isn't on yet. None when everything is, or the user said no for this
/// repository.
#[tauri::command]
pub async fn git_speedups(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, checkout: String, repository: String) -> AppResult<Option<Speedups>> {
    if local.read(|file| file.speedups_declined.contains(&repository))? {
        return Ok(None);
    }
    let found = manager.get(&checkout)?.checkout().speedups().await;
    Ok(found.any_left().then_some(found))
}

#[tauri::command]
pub async fn git_turn_on_speedups(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().turn_on_speedups().await?)
}

#[tauri::command]
pub async fn git_decline_speedups(local: State<'_, Arc<GitLocalStore>>, repository: String) -> AppResult<()> {
    local.update(move |file| {
        if !file.speedups_declined.contains(&repository) {
            file.speedups_declined.push(repository);
        }
        Ok(())
    })
}

#[tauri::command]
pub async fn git_close(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<()> {
    manager.close(&checkout).await
}

#[tauri::command]
pub async fn git_refresh(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<()> {
    manager.get(&checkout)?.checkout().refresh().await?;
    Ok(())
}

#[tauri::command]
pub async fn git_status_rows(
    manager: State<'_, Arc<GitManager>>,
    checkout: String,
    section: Section,
    from: usize,
    count: usize,
    filter: Option<String>,
    order: Option<ChangesOrder>,
    conflicts_only: bool,
    // The folders open in the tree, every other one is closed. None for the flat list.
    tree: Option<Vec<String>>,
) -> AppResult<StatusPage> {
    let repo = manager.get(&checkout)?;
    let (version, snapshot) = repo.snapshot();
    let selection = repo.selection.lock().map_err(|_| AppError::general("The list of checked files is damaged"))?.clone();
    let count = count.min(MOST_LIST_ROWS);
    if section == Section::All {
        let key = ListKey { version, order: order.unwrap_or_default(), filter: filter.unwrap_or_default(), conflicts_only };
        if let Some(open) = tree {
            let built = tree_of(&repo, &key, &snapshot);
            let lines = tree_lines(&repo, &key, &built, open)?;
            let rows = lines.iter().skip(from).take(count).filter_map(|at| tree_row(&built, *at as usize, &snapshot, &selection, &lines)).collect();
            return Ok(StatusPage { version, total: lines.len(), files: built.leaves.len(), rows });
        }
        let positions = shown_positions(&repo, &key, &snapshot);
        let rows = positions.iter().skip(from).take(count).filter_map(|position| snapshot.rows(section, *position as usize, 1).next()).map(|entry| row(&entry, &selection)).collect();
        return Ok(StatusPage { version, total: positions.len(), files: positions.len(), rows });
    }
    match filter.as_deref().filter(|text| !text.is_empty()) {
        Some(text) => {
            let matching = snapshot.matching(section, text);
            let rows = matching.iter().skip(from).take(count).filter_map(|position| snapshot.rows(section, *position as usize, 1).next()).map(|entry| row(&entry, &selection)).collect();
            Ok(StatusPage { version, total: matching.len(), files: matching.len(), rows })
        }
        None => {
            let total = snapshot.section_len(section);
            Ok(StatusPage { version, total, files: total, rows: snapshot.rows(section, from, count).map(|entry| row(&entry, &selection)).collect() })
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedPath {
    path: String,
    change: &'static str,
}

/// Every file the one list shows, in its order, for the view with all files in one scroll.
#[tauri::command]
pub async fn git_status_paths(
    manager: State<'_, Arc<GitManager>>,
    checkout: String,
    filter: Option<String>,
    order: Option<ChangesOrder>,
    conflicts_only: bool,
) -> AppResult<Vec<ListedPath>> {
    let repo = manager.get(&checkout)?;
    let (version, snapshot) = repo.snapshot();
    let key = ListKey { version, order: order.unwrap_or_default(), filter: filter.unwrap_or_default(), conflicts_only };
    let positions = shown_positions(&repo, &key, &snapshot);
    let entries: Vec<Entry<'_>> = snapshot.rows(Section::All, 0, usize::MAX).collect();
    Ok(positions.iter().filter_map(|at| entries.get(*at as usize)).map(|entry| ListedPath { path: shown(entry.path), change: change_of(entry) }).collect())
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NextConflict {
    path: String,
    /// The folders it's in, to open in the tree.
    folders: Vec<String>,
    /// Its row in the list once those are open.
    index: usize,
}

/// The first shown conflict after the file `after`, starting over at the end. None when the list shows no conflict.
#[tauri::command]
pub async fn git_next_conflict(
    manager: State<'_, Arc<GitManager>>,
    checkout: String,
    after: Option<String>,
    filter: Option<String>,
    order: Option<ChangesOrder>,
    conflicts_only: bool,
    tree: Option<Vec<String>>,
) -> AppResult<Option<NextConflict>> {
    let repo = manager.get(&checkout)?;
    let (version, snapshot) = repo.snapshot();
    let key = ListKey { version, order: order.unwrap_or_default(), filter: filter.unwrap_or_default(), conflicts_only };
    next_conflict(&repo, &key, &snapshot, &after.unwrap_or_default(), tree)
}

fn next_conflict(repo: &OpenRepo, key: &ListKey, snapshot: &Snapshot, after: &str, open: Option<Vec<String>>) -> AppResult<Option<NextConflict>> {
    let tree = open.is_some().then(|| tree_of(repo, key, snapshot));
    let positions = tree.as_ref().map_or_else(|| shown_positions(repo, key, snapshot), |tree| tree.leaves.clone());
    let entries: Vec<Entry<'_>> = snapshot.rows(Section::All, 0, usize::MAX).collect();
    let conflicts: Vec<(u32, String)> = positions.iter().map(|at| (*at, &entries[*at as usize])).filter(|(_, entry)| is_conflict(entry)).map(|(at, entry)| (at, shown(entry.path))).collect();
    // One that was just resolved isn't among them anymore, so its path says where to go on.
    let next = conflicts.iter().position(|(_, path)| path == after).map(|at| at + 1).or_else(|| conflicts.iter().position(|(_, path)| path.as_str() > after));
    let Some((position, path)) = next.and_then(|at| conflicts.get(at)).or(conflicts.first()) else { return Ok(None) };
    let (folders, index) = match (&tree, open) {
        (Some(tree), Some(mut open)) => {
            let folders: Vec<String> = tree.folders_above(*position).into_iter().map(shown).collect();
            open.extend(folders.iter().cloned());
            let lines = tree_lines(repo, key, tree, open)?;
            (folders, lines.iter().position(|at| matches!(&tree.nodes[*at as usize].node, Node::File { position: file } if file == position)))
        }
        _ => (Vec::new(), positions.iter().position(|at| at == position)),
    };
    Ok(index.map(|index| NextConflict { path: path.clone(), folders, index }))
}

/// Positions in the one list of the rows shown, in their order.
fn shown_positions(repo: &OpenRepo, key: &ListKey, snapshot: &Snapshot) -> Vec<u32> {
    let mut positions = repo.ordered(key.version, snapshot, key.order).to_vec();
    if key.conflicts_only {
        // They come first in every order.
        positions.truncate(snapshot.section_len(Section::Conflicts));
    }
    if !key.filter.is_empty() {
        let mut matching = vec![false; snapshot.section_len(Section::All)];
        for position in snapshot.matching(Section::All, &key.filter) {
            matching[position as usize] = true;
        }
        positions.retain(|position| matching[*position as usize]);
    }
    positions
}

fn tree_lines(repo: &OpenRepo, key: &ListKey, tree: &Tree, open: Vec<String>) -> AppResult<Arc<Vec<u32>>> {
    let open = open.into_iter().map(String::into_bytes).collect();
    Ok(repo.trees.lock().map_err(|_| AppError::general("The file tree is damaged"))?.lines(key, tree, open))
}

fn tree_of(repo: &OpenRepo, key: &ListKey, snapshot: &Snapshot) -> Arc<Tree> {
    let build = || {
        let positions = shown_positions(repo, key, snapshot);
        let entries: Vec<Entry<'_>> = snapshot.rows(Section::All, 0, usize::MAX).collect();
        Tree::build(positions.iter().map(|position| (*position, entries[*position as usize].path)))
    };
    match repo.trees.lock() {
        Ok(mut trees) => trees.tree(key, build),
        Err(_) => Arc::new(build()),
    }
}

fn tree_row(tree: &Tree, at: usize, snapshot: &Snapshot, selection: &Selection, lines: &[u32]) -> Option<ListRow> {
    let node = &tree.nodes[at];
    match &node.node {
        Node::File { position } => snapshot.rows(Section::All, *position as usize, 1).next().map(|entry| ListRow::File(file_row(&entry, selection, node.depth))),
        Node::Folder { path, name_at, leaves, .. } => {
            let files = &tree.leaves[leaves.start as usize..leaves.end as usize];
            let entries: Vec<Entry<'_>> = files.iter().filter_map(|position| snapshot.rows(Section::All, *position as usize, 1).next()).collect();
            let takeable = entries.iter().filter(|entry| !work_only(entry)).map(|entry| selection.included(entry.path));
            let name = shown(&path[*name_at..]);
            // Open when the node after it is shown, which a closed folder skips. A folder always holds a file.
            let open = lines.binary_search(&(at as u32 + 1)).is_ok();
            Some(ListRow::Folder(FolderRow {
                path: shown(path),
                name: name.trim_end_matches('/').to_string(),
                depth: node.depth,
                files: files.len(),
                conflicts: entries.iter().filter(|entry| is_conflict(entry)).count(),
                included: included_of(entries.iter().map(|entry| shown_included(entry, selection))),
                full: included_of(takeable) == Included::All,
                open,
            }))
        }
    }
}

/// All in, all out, or some of each.
fn included_of(each: impl Iterator<Item = Included>) -> Included {
    let (mut some_in, mut some_out) = (false, false);
    for included in each {
        match included {
            Included::All => some_in = true,
            Included::None => some_out = true,
            Included::Some => return Included::Some,
        }
        if some_in && some_out {
            return Included::Some;
        }
    }
    if some_in || !some_out { Included::All } else { Included::None }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedRows {
    /// Every file the rows stand for, once.
    paths: Vec<String>,
    conflicts: Vec<String>,
    untracked: Vec<String>,
    /// The picked rows still in the list.
    files: Vec<String>,
    folders: Vec<String>,
}

/// The files that picked rows stand for, a folder for every file under it the list shows. Rows that left the list are
/// dropped.
#[tauri::command]
pub async fn git_picked_rows(
    manager: State<'_, Arc<GitManager>>,
    checkout: String,
    files: Vec<String>,
    folders: Vec<String>,
    filter: Option<String>,
    order: Option<ChangesOrder>,
    conflicts_only: bool,
) -> AppResult<PickedRows> {
    let repo = manager.get(&checkout)?;
    let (version, snapshot) = repo.snapshot();
    let mut picked = PickedRows { paths: Vec::new(), conflicts: Vec::new(), untracked: Vec::new(), files: Vec::new(), folders: Vec::new() };
    let mut seen = HashSet::new();
    let mut add = |entry: Entry<'_>, picked: &mut PickedRows| {
        if !seen.insert(entry.path.to_vec()) {
            return;
        }
        let path = shown(entry.path);
        if is_conflict(&entry) {
            picked.conflicts.push(path.clone());
        }
        if matches!(entry.kind, Kind::Untracked) {
            picked.untracked.push(path.clone());
        }
        picked.paths.push(path);
    };
    if !folders.is_empty() {
        let key = ListKey { version, order: order.unwrap_or_default(), filter: filter.unwrap_or_default(), conflicts_only };
        let tree = tree_of(&repo, &key, &snapshot);
        for folder in folders {
            let Some(under) = tree.files_in(folder.as_bytes()) else { continue };
            for position in under {
                if let Some(entry) = snapshot.rows(Section::All, *position as usize, 1).next() {
                    add(entry, &mut picked);
                }
            }
            picked.folders.push(folder);
        }
    }
    for file in files {
        let Some(entry) = snapshot.find_shown(&file) else { continue };
        add(entry, &mut picked);
        picked.files.push(file);
    }
    Ok(picked)
}

/// Added and removed lines per path, None for files that aren't text.
#[tauri::command]
pub async fn git_status_counts(manager: State<'_, Arc<GitManager>>, checkout: String, section: Section, paths: Vec<String>) -> AppResult<Vec<Option<LineCounts>>> {
    let repo = manager.get(&checkout)?;
    let snapshot = repo.checkout().snapshot();
    let found: Vec<Option<Comparison>> = paths.iter().map(|path| snapshot.find_shown(path).map(|entry| comparison(&entry, section))).collect();
    let asked: Vec<Comparison> = found.iter().flatten().cloned().collect();
    let mut counts = repo.diffs.counts(asked, Whitespace::Show).await.into_iter();
    Ok(found.into_iter().map(|comparison| comparison.and_then(|_| counts.next().flatten()).map(|counts| LineCounts { added: counts.added, removed: counts.removed })).collect())
}

/// Every changed file's count added up, from the same counter the rows use. Counts are kept per file content, so only
/// files that changed since are read again.
#[tauri::command]
pub async fn git_status_totals(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<LineCounts> {
    let repo = manager.get(&checkout)?;
    let snapshot = repo.checkout().snapshot();
    let asked: Vec<Comparison> = snapshot.rows(Section::All, 0, usize::MAX).map(|entry| comparison(&entry, Section::All)).collect();
    let mut total = LineCounts::default();
    for counts in repo.diffs.counts(asked, Whitespace::Show).await.iter().flatten() {
        total.add(counts);
    }
    Ok(total)
}

/// The same as `git_status_totals`, for every changed file under each folder of the tree.
#[tauri::command]
pub async fn git_folder_counts(manager: State<'_, Arc<GitManager>>, checkout: String, folders: Vec<String>) -> AppResult<Vec<LineCounts>> {
    let repo = manager.get(&checkout)?;
    let snapshot = repo.checkout().snapshot();
    let under = |path: &[u8]| folders.iter().any(|folder| path.starts_with(folder.as_bytes()));
    let (paths, asked): (Vec<Vec<u8>>, Vec<Comparison>) = snapshot.rows(Section::All, 0, usize::MAX).filter(|entry| under(entry.path)).map(|entry| (entry.path.to_vec(), comparison(&entry, Section::All))).unzip();
    let counts = repo.diffs.counts(asked, Whitespace::Show).await;
    let mut totals: Vec<LineCounts> = folders.iter().map(|_| LineCounts::default()).collect();
    for (path, counts) in paths.iter().zip(&counts) {
        let Some(counts) = counts else { continue };
        for (folder, total) in folders.iter().zip(totals.iter_mut()) {
            if path.starts_with(folder.as_bytes()) {
                total.add(counts);
            }
        }
    }
    Ok(totals)
}

#[tauri::command]
pub async fn git_diff_open(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, section: Section, whitespace: Whitespace, options: Options) -> AppResult<OpenedDiff> {
    let repo = manager.get(&checkout)?;
    let comparison = comparison_of(&repo, &path, section)?;
    let opened = repo.diffs.open(&comparison, whitespace, options).await?;
    // A conflict is resolved in the file, so its lines aren't picked.
    let conflict = repo.checkout().snapshot().find(&comparison.path).is_some_and(|entry| is_conflict(&entry));
    let chosen = match (&opened.compared, section) {
        (Compared::Text { diff, .. }, Section::All) if !conflict => {
            let (path, diff) = (comparison.path.clone(), diff.clone());
            Some(repo.with_path(path.clone(), move |selection| selection.off_lines(&path, &diff)).await?)
        }
        _ => None,
    };
    let mut shown = OpenedDiff::from(opened)?;
    if let (OpenedDiff::Text { off, reset, .. }, Some((lines, dropped))) = (&mut shown, chosen) {
        *off = Some(lines.into());
        *reset = dropped;
    }
    Ok(shown)
}

/// Compares the files next to the selected one, so moving to them finds their diff ready.
#[tauri::command]
pub async fn git_diff_prepare(manager: State<'_, Arc<GitManager>>, checkout: String, section: Section, paths: Vec<String>, whitespace: Whitespace) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let comparisons: Vec<Comparison> = paths.iter().filter_map(|path| comparison_of(&repo, path, section).ok()).collect();
    repo.diffs.prepare(&comparisons, whitespace).await;
    Ok(())
}

#[tauri::command]
pub async fn git_diff_rows(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, from: u32, to: u32) -> AppResult<Vec<Row>> {
    with_view(&manager, &checkout, diff, move |view| view.rows(from, to.min(from.saturating_add(MOST_ROWS)))).await
}

#[tauri::command]
pub async fn git_diff_set_options(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, options: Options) -> AppResult<DiffShape> {
    with_view(&manager, &checkout, diff, move |view| {
        view.set_options(options);
        DiffShape::of(view)
    })
    .await
}

#[tauri::command]
pub async fn git_diff_reveal(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, gap: u32, reveal: GapReveal) -> AppResult<DiffShape> {
    with_view(&manager, &checkout, diff, move |view| {
        view.reveal(gap, reveal.into());
        DiffShape::of(view)
    })
    .await
}

/// `lines` are ranges of the new file, end not included. Replaces what was folded before.
#[tauri::command]
pub async fn git_diff_fold(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, lines: Vec<(u32, u32)>) -> AppResult<DiffShape> {
    with_view(&manager, &checkout, diff, move |view| {
        view.fold(lines.into_iter().map(|(from, to)| from..to).collect());
        DiffShape::of(view)
    })
    .await
}

/// None at the last change, or the first one going back.
#[tauri::command]
pub async fn git_diff_next_change(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, y: u32, forward: bool) -> AppResult<Option<u32>> {
    with_view(&manager, &checkout, diff, move |view| view.change_from(y, forward)).await
}

/// Where each line of the new file is drawn, for marks beside the scrollbar.
#[tauri::command]
pub async fn git_diff_line_tops(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, lines: Vec<u32>) -> AppResult<Vec<Option<u32>>> {
    with_view(&manager, &checkout, diff, move |view| lines.iter().map(|line| view.top_of_new_line(*line)).collect()).await
}

/// A null `to` copies up to the end.
#[tauri::command]
pub async fn git_diff_copy(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, from: Point, to: Option<Point>, side: SideName) -> AppResult<String> {
    with_view(&manager, &checkout, diff, move |view| view.copy(from, to.unwrap_or_else(|| view.last_point()), side)).await
}

/// The changed lines in these drawn lines.
#[tauri::command]
pub async fn git_diff_picks(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, from: u32, to: u32, side: Option<SideName>) -> AppResult<PickedLines> {
    with_view(&manager, &checkout, diff, move |view| view.picks(from, to, side).into()).await
}

#[tauri::command]
pub async fn git_diff_change_picks(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, change: u32) -> AppResult<PickedLines> {
    with_view(&manager, &checkout, diff, move |view| view.change_picks(change).into()).await
}

/// Raw lines of one side, for coloring.
#[tauri::command]
pub async fn git_diff_lines(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, side: SideName, from: u32, to: u32) -> AppResult<Response> {
    let bytes = with_view(&manager, &checkout, diff, move |view| {
        let of = |text: &Text| text.lines(from.min(text.len()), to.clamp(from.min(text.len()), text.len())).to_vec();
        match side {
            SideName::Old => of(&view.diff().old),
            SideName::New => of(&view.diff().new),
        }
    })
    .await?;
    Ok(Response::new(bytes))
}

/// One side of a picture as it would be checked out, empty when the file isn't on that side. `commit` reads it from
/// that commit's files, otherwise from the one list.
#[tauri::command]
pub async fn git_diff_image(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, commit: Option<String>, side: SideName) -> AppResult<Response> {
    let repo = manager.get(&checkout)?;
    let comparison = match commit {
        Some(commit) => {
            let files = repo.any_commit_files(&commit).await?;
            files.files.iter().find(|file| shown(&file.path) == path).ok_or_else(|| AppError::not_found(format!("{path} isn't in this commit")))?.comparison()
        }
        None => comparison_of(&repo, &path, Section::All)?,
    };
    let chosen = match side {
        SideName::Old => comparison.old,
        SideName::New => comparison.new,
    };
    Ok(Response::new(repo.checkout().checked_out_bytes(&comparison.path, chosen, MOST_IMAGE_BYTES).await?))
}

#[tauri::command]
pub async fn git_diff_close(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64) -> AppResult<()> {
    if let Ok(repo) = manager.get(&checkout) {
        repo.diffs.close(diff);
    }
    Ok(())
}

#[tauri::command]
pub async fn git_stage(manager: State<'_, Arc<GitManager>>, checkout: String, paths: Vec<String>) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let paths = paths_of(&repo.checkout().snapshot(), &paths);
    Ok(repo.checkout().stage(paths).await?)
}

#[tauri::command]
pub async fn git_unstage(manager: State<'_, Arc<GitManager>>, checkout: String, paths: Vec<String>) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let paths = paths_of(&repo.checkout().snapshot(), &paths);
    Ok(repo.checkout().unstage(paths).await?)
}

#[tauri::command]
pub async fn git_apply_lines(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, lines: PickedLines, action: LinesAction, without_copy: bool) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let (compared, opened) = repo.diffs.source(diff)?;
    let keep = (!without_copy).then(|| repo.discarded.clone());
    repo.done(repo.checkout().apply_lines(compared, opened, lines.into(), action, keep).await?);
    Ok(())
}

/// `staged_too` throws away what's staged as well. Without `without_copy` the files are copied first, and a copy over
/// the limit is refused with `tooLarge` so the window can ask.
#[tauri::command]
pub async fn git_discard(manager: State<'_, Arc<GitManager>>, checkout: String, paths: Vec<String>, staged_too: bool, without_copy: bool) -> AppResult<DiscardedSubmodules> {
    let repo = manager.get(&checkout)?;
    let paths = paths_of(&repo.checkout().snapshot(), &paths);
    let keep = (!without_copy).then(|| repo.discarded.clone());
    repo.done(repo.checkout().discard(paths.clone(), staged_too, keep).await?);
    let mut left = DiscardedSubmodules::default();
    let Ok(after) = repo.checkout().refresh().await else { return Ok(left) };
    for entry in paths.iter().filter_map(|path| after.find(path)).filter(|entry| entry.submodule.is && entry.submodule.moved) {
        left.to_update.push(shown(entry.path));
    }
    Ok(left)
}

/// Discarding throws away the work inside a submodule and checks out its recorded commit. One whose commit isn't
/// there yet is in `to_update`, for the window to fetch and check out.
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiscardedSubmodules {
    to_update: Vec<String>,
}

#[tauri::command]
pub async fn git_discarded_list(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<KeptWork>> {
    Ok(manager.get(&checkout)?.discarded.list().await?)
}

/// Puts discarded work back. What it replaces is copied first so Undo can put it back, unless `without_copy`. A copy
/// over the limit is refused with `tooLarge` so the window can ask.
#[tauri::command]
pub async fn git_restore_discarded(manager: State<'_, Arc<GitManager>>, checkout: String, name: String, without_copy: bool) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    repo.done(repo.checkout().restore_discarded(name, repo.discarded.clone(), !without_copy).await?);
    Ok(())
}

#[tauri::command]
pub async fn git_ignore(manager: State<'_, Arc<GitManager>>, checkout: String, paths: Vec<String>) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let paths = paths_of(&repo.checkout().snapshot(), &paths);
    Ok(repo.checkout().ignore(paths).await?)
}

/// Passes the newest line on a few times a second, since a hook can print thousands.
fn newest_line_to(events: Channel<String>) -> impl FnMut(&str) + Send + 'static {
    let (newest, mut lines) = tokio::sync::watch::channel(String::new());
    tauri::async_runtime::spawn(async move {
        while lines.changed().await.is_ok() {
            let line = lines.borrow_and_update().clone();
            if events.send(line).is_err() {
                break;
            }
            tokio::time::sleep(LINE_EVERY).await;
        }
    });
    move |line| {
        newest.send_replace(git_engine::error::scrub(line));
    }
}

/// Commits the checked files and lines. `printed` gets what git and its hooks print while they run.
#[tauri::command]
pub async fn git_commit(
    manager: State<'_, Arc<GitManager>>,
    settings: State<'_, Arc<crate::settings::SettingsStore>>,
    checkout: String,
    options: CommitOptions,
    printed: Channel<String>,
) -> AppResult<String> {
    let repo = manager.get(&checkout)?;
    // Git records a merge's resolutions when it's committed.
    super::operations::remember_resolutions(&settings, &repo);
    // The repository's own author may have been set in a terminal since it was opened.
    manager.apply_author(&repo).await;
    let selection = repo.selection.lock().map_err(|_| AppError::general("The list of checked files is damaged"))?.clone();
    let (oid, step) = commit_selected(&repo.diffs, options, &selection, newest_line_to(printed)).await?;
    repo.select(Selection::committed)?;
    repo.done(Some(step));
    Ok(oid.to_string())
}

/// What Undo says for checking or unchecking these files.
fn checks_label(paths: &[Vec<u8>], included: bool, every: bool) -> String {
    let what = match paths {
        _ if every => "all files".to_string(),
        [one] => shown(one),
        many => format!("{} files", many.len()),
    };
    format!("{} {what}", if included { "checking" } else { "unchecking" })
}

/// Checks or unchecks files. Returns the list's new counts.
#[tauri::command]
pub async fn git_set_included(manager: State<'_, Arc<GitManager>>, checkout: String, paths: Vec<String>, included: bool) -> AppResult<StatusSummary> {
    let repo = manager.get(&checkout)?;
    let paths = paths_of(&repo.checkout().snapshot(), &paths);
    repo.select_undoably(checks_label(&paths, included, false), |selection| selection.set(paths, included))
}

/// Checks or unchecks every file, or the ones a narrowed list shows.
#[tauri::command]
pub async fn git_set_all_included(manager: State<'_, Arc<GitManager>>, checkout: String, included: bool, filter: Option<String>, conflicts_only: bool) -> AppResult<StatusSummary> {
    let repo = manager.get(&checkout)?;
    let (version, snapshot) = repo.snapshot();
    let key = ListKey { version, order: ChangesOrder::default(), filter: filter.unwrap_or_default(), conflicts_only };
    let entries: Vec<Entry<'_>> = snapshot.rows(Section::All, 0, usize::MAX).collect();
    let paths: Vec<Vec<u8>> = shown_positions(&repo, &key, &snapshot).into_iter().map(|at| entries[at as usize].path.to_vec()).collect();
    repo.select_undoably(checks_label(&paths, included, !key.narrowed()), |selection| selection.set(paths, included))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinesChosen {
    /// The changed lines left out of the commit.
    off: PickedLines,
    status: StatusSummary,
}

/// Puts lines of an open diff of the one list into the commit or takes them out.
#[tauri::command]
pub async fn git_set_lines(manager: State<'_, Arc<GitManager>>, checkout: String, diff: u64, lines: PickedLines, included: bool) -> AppResult<LinesChosen> {
    let repo = manager.get(&checkout)?;
    let (compared, opened) = repo.diffs.source(diff)?;
    let snapshot = repo.checkout().snapshot();
    if snapshot.find(&compared.path).map(|entry| comparison(&entry, Section::All)) != Some(compared.clone()) {
        return Err(AppError::general("This file changed since its diff was shown. Look at it again and pick the lines once more."));
    }
    let picks: Picks = lines.into();
    let path = compared.path.clone();
    let label = format!("{} lines in {}", if included { "checking" } else { "unchecking" }, shown(&path));
    let before = repo.selection.lock().map_err(|_| AppError::general("The list of checked files is damaged"))?.clone();
    let off = repo
        .with_path(path.clone(), move |selection| {
            selection.set_lines(&path, opened.clone(), &picks, included);
            selection.off_lines(&path, &opened).0
        })
        .await?;
    repo.remember_checks(label, before);
    Ok(LinesChosen { off: off.into(), status: repo.summary() })
}

#[tauri::command]
pub async fn git_last_message(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Option<CommitMessage>> {
    Ok(manager.get(&checkout)?.checkout().last_message().await?)
}

#[tauri::command]
pub async fn git_branches(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<BranchInfo>> {
    Ok(manager.get(&checkout)?.checkout().branches().await?)
}

/// Submodules not on the commit the repository records, with no work of their own.
fn stale_submodules(snapshot: &Snapshot) -> HashSet<String> {
    snapshot
        .rows(Section::All, 0, usize::MAX)
        .filter(|entry| entry.submodule.is && entry.submodule.moved && !entry.submodule.modified && !entry.submodule.untracked)
        .map(|entry| shown(entry.path))
        .collect()
}

fn newly_stale_submodules(repo: &OpenRepo, before: &HashSet<String>) -> Vec<String> {
    let stale = stale_submodules(&repo.checkout().snapshot());

    stale.difference(before).cloned().collect()
}

/// Runs a switch and returns the submodules it left behind the commit the new HEAD records, for the window to update.
/// One already off its commit before, or with work inside, is left alone.
async fn switching(repo: &OpenRepo, switch: impl Future<Output = git_engine::GitResult<git_engine::undo::Step>>) -> AppResult<Vec<String>> {
    let before = stale_submodules(&repo.checkout().snapshot());
    repo.done(Some(switch.await?));
    Ok(newly_stale_submodules(repo, &before))
}

/// Same as `switching`, for changes that can stop at a conflict. Keeps the list in `left_behind`.
pub async fn noting_submodules<T>(repo: &OpenRepo, change: impl Future<Output = T>) -> T {
    let before = stale_submodules(&repo.checkout().snapshot());
    let result = change.await;

    // A commit being split shows its submodule change as not committed yet.
    let snapshot = repo.checkout().snapshot();
    let is_splitting = snapshot.branch.operation.as_ref().is_some_and(|going| going.editing);
    let stale = match is_splitting {
        true => Vec::new(),
        false => newly_stale_submodules(repo, &before),
    };

    if let Ok(mut left_behind) = repo.left_behind.lock() {
        *left_behind = stale;
    }

    result
}

/// Returns the submodules the last change left behind, once.
#[tauri::command]
pub async fn git_submodules_left_behind(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<String>> {
    let repo = manager.get(&checkout)?;
    let mut left_behind = repo.left_behind.lock().map_err(|_| AppError::general("The list of submodules is damaged"))?;

    Ok(std::mem::take(&mut *left_behind))
}

#[tauri::command]
pub async fn git_switch_branch(manager: State<'_, Arc<GitManager>>, checkout: String, name: String, remote: bool) -> AppResult<Vec<String>> {
    let repo = manager.get(&checkout)?;
    switching(&repo, repo.checkout().switch_branch(name, remote)).await
}

#[tauri::command]
pub async fn git_create_branch(manager: State<'_, Arc<GitManager>>, checkout: String, name: String, start: Option<String>) -> AppResult<Vec<String>> {
    let repo = manager.get(&checkout)?;
    switching(&repo, repo.checkout().create_branch(name, start)).await
}

#[tauri::command]
pub async fn git_checkout_commit(manager: State<'_, Arc<GitManager>>, checkout: String, commit: String) -> AppResult<Vec<String>> {
    let repo = manager.get(&checkout)?;
    switching(&repo, repo.checkout().checkout_commit(commit)).await
}

#[tauri::command]
pub async fn git_rename_branch(manager: State<'_, Arc<GitManager>>, checkout: String, from: String, to: String) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    repo.done(Some(repo.checkout().rename_branch(from, to).await?));
    Ok(())
}

#[tauri::command]
pub async fn git_delete_branch(manager: State<'_, Arc<GitManager>>, checkout: String, name: String, force: bool) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    repo.done(Some(repo.checkout().delete_branch(name, force).await?));
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagView {
    #[serde(flatten)]
    tag: TagInfo,
    /// Whether the default remote has a tag of this name. None when that isn't known.
    on_remote: Option<bool>,
    /// Its changes stay on this computer.
    kept_local: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagsView {
    tags: Vec<TagView>,
    sign_by_default: bool,
    /// Tags deleted here that the next push takes off the remote.
    deleting: Vec<String>,
}

/// What the next push changes in the remote's tags: the ones it lacks, and the ones deleted here that it still has,
/// leaving out tags kept local. Nothing while the remote's tags aren't known.
pub async fn pending_tags(repo: &OpenRepo, local: &GitLocalStore) -> AppResult<(Vec<String>, Vec<String>)> {
    let Some(remote) = repo.remote_tags.lock().ok().and_then(|known| known.clone()) else { return Ok((Vec::new(), Vec::new())) };
    let names: BTreeSet<String> = repo.checkout().tags().await?.tags.into_iter().map(|tag| tag.name).collect();
    let (deleted, kept) = local.read(|file| (file.tag_deletions.get(&repo.place).cloned().unwrap_or_default(), file.local_tags.get(&repo.place).cloned().unwrap_or_default()))?;
    let send = names.iter().filter(|name| !remote.contains(*name) && !kept.contains(name)).cloned().collect();
    let delete = deleted.into_iter().filter(|name| remote.contains(name) && !names.contains(name) && !kept.contains(name)).collect();
    Ok((send, delete))
}

#[tauri::command]
pub async fn git_tags(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, checkout: String) -> AppResult<TagsView> {
    let repo = manager.get(&checkout)?;
    let Tags { tags, sign_by_default } = repo.checkout().tags().await?;
    let remote = repo.remote_tags.lock().ok().and_then(|known| known.clone());
    let (_, deleting) = pending_tags(&repo, &local).await?;
    // Deletions the remote no longer needs, and local marks of tags that are gone, are forgotten.
    let names: BTreeSet<String> = tags.iter().map(|tag| tag.name.clone()).collect();
    let place = repo.place.clone();
    let still = deleting.clone();
    local.update(move |file| {
        if remote.is_some() {
            file.tag_deletions.remove(&place);
            if !still.is_empty() {
                file.tag_deletions.insert(place.clone(), still);
            }
        }
        if let Some(kept) = file.local_tags.get_mut(&place) {
            kept.retain(|name| names.contains(name));
        }
        Ok(())
    })?;
    let kept = local.read(|file| file.local_tags.get(&repo.place).cloned().unwrap_or_default())?;
    let remote = repo.remote_tags.lock().ok().and_then(|known| known.clone());
    let tags = tags
        .into_iter()
        .map(|tag| TagView { on_remote: remote.as_ref().map(|names| names.contains(&tag.name)), kept_local: kept.contains(&tag.name), tag })
        .collect();
    Ok(TagsView { tags, sign_by_default, deleting })
}

/// A tag whose changes stay on this computer, or go with pushes again.
#[tauri::command]
pub async fn git_keep_tag_local(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, checkout: String, name: String, kept: bool) -> AppResult<()> {
    let place = manager.get(&checkout)?.place.clone();
    local.update(move |file| {
        let list = file.local_tags.entry(place.clone()).or_default();
        list.retain(|known| known != &name);
        if kept {
            list.push(name);
        }
        if list.is_empty() {
            file.local_tags.remove(&place);
        }
        Ok(())
    })
}

#[tauri::command]
pub async fn git_create_tag(manager: State<'_, Arc<GitManager>>, checkout: String, tag: NewTag) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    repo.done(Some(repo.checkout().create_tag(tag).await?));
    Ok(())
}

/// The next push takes it off the remote too, unless `only_here` or the tag is kept local.
#[tauri::command]
pub async fn git_delete_tag(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, checkout: String, name: String, only_here: bool) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    delete_tag(&repo, &local, name, only_here).await
}

pub async fn delete_tag(repo: &OpenRepo, local: &GitLocalStore, name: String, only_here: bool) -> AppResult<()> {
    repo.done(Some(repo.checkout().delete_tag(name.clone()).await?));
    let on_remote = repo.remote_tags.lock().ok().and_then(|known| known.as_ref().map(|names| names.contains(&name))).unwrap_or(false);
    let place = repo.place.clone();
    local.update(move |file| {
        let kept = file.local_tags.get(&place).is_some_and(|kept| kept.contains(&name));
        let deletions = file.tag_deletions.entry(place.clone()).or_default();
        deletions.retain(|known| known != &name);
        if on_remote && !only_here && !kept {
            deletions.push(name);
        }
        if deletions.is_empty() {
            file.tag_deletions.remove(&place);
        }
        Ok(())
    })
}

/// How long a page waits for git to print its rows before it comes back with what's there, so a slow list like a
/// search through every change fills in as git finds commits.
const HISTORY_WAIT: Duration = Duration::from_millis(400);

/// Rows of the history list `query` shows, `count` of them from `from`. `fresh` reads the list again, for a branch
/// that moved.
#[tauri::command]
pub async fn git_history_rows(manager: State<'_, Arc<GitManager>>, checkout: String, query: HistoryQuery, from: usize, count: usize, fresh: bool) -> AppResult<HistoryPage> {
    let (_, reading) = manager.get(&checkout)?.history(query, fresh).await?;
    Ok(reading.rows(from, count.min(MOST_LIST_ROWS), HISTORY_WAIT).await?)
}

/// Commits each side of a comparison lists at most.
const MOST_COMPARED_COMMITS: usize = 1_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefComparison {
    base_id: String,
    other_id: String,
    /// Where they split. None when they share no history.
    merge_base: Option<String>,
    /// What `other` has and `base` hasn't, newest first, then the other way round.
    ahead: Vec<CommitSummary>,
    ahead_total: usize,
    behind: Vec<CommitSummary>,
    behind_total: usize,
    files: Vec<CommitFileRow>,
    /// Too many files were added and deleted for git to compare them, so only files moved unchanged show as renamed.
    renames_skipped: bool,
    /// The name its files are kept under, which `git_commit_diff_open` takes as the commit.
    key: String,
}

/// Two branches, tags or commits side by side. The files are what `other` changed since the two split, or with
/// `direct` everything that differs between them.
#[tauri::command]
pub async fn git_compare(manager: State<'_, Arc<GitManager>>, checkout: String, base: String, other: String, direct: bool) -> AppResult<RefComparison> {
    let repo = manager.get(&checkout)?;
    let reads = repo.checkout();
    let resolve = |name: &str| {
        let name = name.trim().to_string();
        async move { reads.resolve_commit(&name).await?.ok_or_else(|| AppError::not_found(format!("There's no branch, tag or commit called {name}"))) }
    };
    let (base_id, other_id) = (resolve(&base).await?, resolve(&other).await?);
    compare_ids(&repo, base_id, other_id, direct).await
}

/// Two commits side by side, like `git_compare` once the names are resolved.
pub async fn compare_ids(repo: &OpenRepo, base_id: String, other_id: String, direct: bool) -> AppResult<RefComparison> {
    let reads = repo.checkout();
    let merge_base = reads.merge_base(&base_id, &other_id).await?;
    let from = if direct { base_id.clone() } else { merge_base.clone().unwrap_or_else(|| base_id.clone()) };
    let mut ahead = reads.commits_between(&base_id, &other_id).await?;
    let mut behind = reads.commits_between(&other_id, &base_id).await?;
    let (ahead_total, behind_total) = (ahead.len(), behind.len());
    ahead.truncate(MOST_COMPARED_COMMITS);
    behind.truncate(MOST_COMPARED_COMMITS);
    let files = Arc::new(reads.files_between(&from, &other_id).await?);
    let rows = files.files.iter().map(CommitFileRow::of).collect();
    let renames_skipped = files.renames_skipped;
    let key = format!("compare:{from}..{other_id}");
    repo.keep_files(key.clone(), files);
    Ok(RefComparison { base_id, other_id, merge_base, ahead, ahead_total, behind, behind_total, files: rows, renames_skipped, key })
}

/// Where HEAD has been, newest first.
#[tauri::command]
pub async fn git_reflog(manager: State<'_, Arc<GitManager>>, checkout: String, skip: u32, count: u32) -> AppResult<Vec<ReflogEntry>> {
    Ok(manager.get(&checkout)?.checkout().reflog(skip, count.min(MOST_LIST_ROWS as u32)).await?)
}

#[tauri::command]
pub async fn git_history_stop(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<()> {
    manager.get(&checkout)?.stop_history().await;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMatchPage {
    total: usize,
    rows: Vec<HistoryRow>,
    kept_at: Option<usize>,
}

/// The commits of the whole list the search finds, `count` of them from `from`. `keep` is a commit whose place among
/// the matches comes back, so a selection that still matches can stay.
#[tauri::command]
pub async fn git_history_search(manager: State<'_, Arc<GitManager>>, checkout: String, query: HistoryQuery, text: String, best_first: bool, from: usize, count: usize, keep: Option<String>) -> AppResult<HistoryMatchPage> {
    let found = manager.get(&checkout)?.search_history(query, text.trim(), best_first, from, count.min(MOST_LIST_ROWS), keep.as_deref()).await?;
    Ok(HistoryMatchPage { total: found.total, rows: found.rows, kept_at: found.kept_at })
}

/// Without renames a moved file is a delete and an add, which on a large commit comes back far sooner.
#[tauri::command]
pub async fn git_commit_files(manager: State<'_, Arc<GitManager>>, checkout: String, commit: String, renames: RenameSearch) -> AppResult<CommitFileList> {
    let renames = match renames {
        RenameSearch::None => Renames::No,
        RenameSearch::Limited => Renames::UpTo(RENAME_LIMIT),
        RenameSearch::All => Renames::All,
    };
    let found = manager.get(&checkout)?.commit_files(&commit, renames).await?;
    let files = found.files.iter().map(CommitFileRow::of).collect();
    Ok(CommitFileList { files, renames_skipped: found.renames_skipped })
}

#[tauri::command]
pub async fn git_commit_body(manager: State<'_, Arc<GitManager>>, checkout: String, commit: String) -> AppResult<CommitMessage> {
    Ok(manager.get(&checkout)?.checkout().commit_body(&commit).await?)
}

/// None for an unsigned commit.
#[tauri::command]
pub async fn git_commit_signature(
    manager: State<'_, Arc<GitManager>>,
    ssh_store: State<'_, Arc<crate::ssh_store::SshStore>>,
    checkout: String,
    commit: String,
) -> AppResult<Option<super::transport::SignatureCheck>> {
    let Some(signature) = manager.get(&checkout)?.checkout().commit_signature(&commit).await? else {
        return Ok(None);
    };
    Ok(Some(super::transport::check_signature(&signature, &ssh_store.snapshot()?)))
}

/// Uses the commit's list of files from `git_commit_files`, so opening one file never lists the whole commit again.
#[tauri::command]
pub async fn git_commit_diff_open(manager: State<'_, Arc<GitManager>>, checkout: String, commit: String, path: String, whitespace: Whitespace, options: Options) -> AppResult<OpenedDiff> {
    let repo = manager.get(&checkout)?;
    let files = repo.any_commit_files(&commit).await?;
    let file = files.files.iter().find(|file| shown(&file.path) == path).ok_or_else(|| AppError::not_found(format!("{path} isn't in this commit")))?;
    OpenedDiff::from(repo.diffs.open(&file.comparison(), whitespace, options).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: [&str; 6] = ["README.md", "docs/b.txt", "src/deep/inner/b.txt", "src/deep/ok.txt", "src/z.txt", "z.txt"];
    const CONFLICTS: [&str; 3] = ["src/deep/inner/b.txt", "src/z.txt", "z.txt"];

    /// A merge that changes every file and stopped at the conflicts.
    async fn stopped_merge(manager: &GitManager, app: &Path) {
        let git = manager.git().await.unwrap();
        let commit = ["-c", "user.name=Fran", "-c", "user.email=fran@corp.example", "commit", "--quiet", "--no-gpg-sign", "-am", "Change files"];
        let write = |paths: &[&str], text: &str| {
            for path in paths {
                std::fs::create_dir_all(app.join(path).parent().unwrap()).unwrap();
                std::fs::write(app.join(path), text).unwrap();
            }
        };
        git.command(app).args(["init", "--quiet", "--initial-branch=main"]).run().await.unwrap();
        write(&FILES, "first\n");
        git.command(app).args(["add", "--all"]).run().await.unwrap();
        git.command(app).args(commit).run().await.unwrap();
        git.command(app).args(["switch", "--quiet", "--create", "topic"]).run().await.unwrap();
        write(&FILES, "from topic\n");
        git.command(app).args(commit).run().await.unwrap();
        git.command(app).args(["switch", "--quiet", "main"]).run().await.unwrap();
        write(&CONFLICTS, "from main\n");
        git.command(app).args(commit).run().await.unwrap();
        assert!(git.command(app).args(["merge", "--no-commit", "topic"]).run().await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pull_notes_the_submodules_to_update_and_leaves_ones_the_user_moved() {
        let dir = std::env::temp_dir().join(format!("fran-pulled-submodule-{}", uuid::Uuid::new_v4()));
        let (library, origin, app) = (dir.join("library"), dir.join("app.git"), dir.join("app"));
        for folder in [&library, &origin, &app] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let manager = GitManager::new(dir.join("data"));
        let git = manager.git().await.unwrap();
        let run = async |folder: &Path, args: &[&str]| {
            let settings = ["-c", "user.name=Fran", "-c", "user.email=fran@corp.example", "-c", "commit.gpgSign=false", "-c", "protocol.file.allow=always"];
            git.command(folder).args(settings).args(args.iter().copied()).text().await.unwrap().trim().to_string()
        };

        run(&library, &["init", "--quiet", "--initial-branch=main"]).await;
        let mut commits = Vec::new();
        for text in ["one", "two", "three"] {
            std::fs::write(library.join("lib.txt"), text).unwrap();
            run(&library, &["add", "--all"]).await;
            run(&library, &["commit", "--quiet", "--message", text]).await;
            commits.push(run(&library, &["rev-parse", "HEAD"]).await);
        }

        let inside = app.join("lib");
        run(&origin, &["init", "--quiet", "--bare", "--initial-branch=main"]).await;
        run(&app, &["init", "--quiet", "--initial-branch=main"]).await;
        run(&app, &["submodule", "add", "--quiet", &library.to_string_lossy(), "lib"]).await;
        for (at, message) in [(0, "Use the first version"), (1, "Use the second version")] {
            run(&inside, &["checkout", "--quiet", &commits[at]]).await;
            run(&app, &["add", "--all"]).await;
            run(&app, &["commit", "--quiet", "--message", message]).await;
        }
        run(&app, &["remote", "add", "origin", &origin.to_string_lossy()]).await;
        run(&app, &["push", "--quiet", "--set-upstream", "origin", "main"]).await;
        run(&app, &["reset", "--quiet", "--hard", "HEAD~1"]).await;
        run(&inside, &["checkout", "--quiet", &commits[0]]).await;

        let (_, repo) = open_checkout(&manager, app.clone(), "r1", None, Channel::new(|_| Ok(()))).await.unwrap();
        repo.checkout().refresh().await.unwrap();
        let asking = || git_engine::remotes::Asking { session: None, interactive: false, cancel: None };
        let left_behind = || std::mem::take(&mut *repo.left_behind.lock().unwrap());

        let step = noting_submodules(&repo, repo.checkout().pull(asking(), |_| {})).await.unwrap().expect("a pull to undo");
        let paths = left_behind();
        assert_eq!(paths, ["lib"]);
        repo.checkout().update_submodules(paths, asking(), |_| {}).await.unwrap();
        assert_eq!(run(&inside, &["rev-parse", "HEAD"]).await, commits[1]);

        noting_submodules(&repo, repo.checkout().undo(step, repo.discarded.clone())).await.unwrap();
        let paths = left_behind();
        assert_eq!(paths, ["lib"], "undoing the pull moves it back");
        repo.checkout().update_submodules(paths, asking(), |_| {}).await.unwrap();
        assert_eq!(run(&inside, &["rev-parse", "HEAD"]).await, commits[0]);

        run(&inside, &["checkout", "--quiet", &commits[2]]).await;
        repo.checkout().refresh().await.unwrap();
        noting_submodules(&repo, repo.checkout().pull(asking(), |_| {})).await.unwrap();
        assert_eq!(left_behind(), Vec::<String>::new());
        manager.close_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn conflicts_come_first_count_in_the_folders_above_them_and_are_reached_one_by_one() {
        let dir = std::env::temp_dir().join(format!("fran-conflicts-{}", uuid::Uuid::new_v4()));
        let app = dir.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let manager = GitManager::new(dir.join("data"));
        stopped_merge(&manager, &app).await;
        let (_, repo) = open_checkout(&manager, app, "r1", None, Channel::new(|_| Ok(()))).await.unwrap();
        repo.checkout().refresh().await.unwrap();
        let snapshot = repo.checkout().snapshot();
        // A version of its own, so the open checkout's lists are never taken for this one's.
        let key = |order, filter: &str, conflicts_only| ListKey { version: 1_000, order, filter: filter.to_string(), conflicts_only };
        let entries: Vec<Entry<'_>> = snapshot.rows(Section::All, 0, usize::MAX).collect();
        let paths = |key: ListKey| -> Vec<String> { shown_positions(&repo, &key, &snapshot).into_iter().map(|at| shown(entries[at as usize].path)).collect() };

        assert_eq!(paths(key(ChangesOrder::Path, "", false)), [&CONFLICTS[..], &["README.md", "docs/b.txt", "src/deep/ok.txt"]].concat());
        assert_eq!(paths(key(ChangesOrder::Name, "", false)), [&CONFLICTS[..], &["docs/b.txt", "src/deep/ok.txt", "README.md"]].concat());
        assert_eq!(paths(key(ChangesOrder::Change, "", false))[..3], CONFLICTS);
        assert_eq!(paths(key(ChangesOrder::Path, "b.txt", false)), ["src/deep/inner/b.txt", "docs/b.txt"]);
        assert_eq!(paths(key(ChangesOrder::Path, "b.txt", true)), ["src/deep/inner/b.txt"]);

        let all = key(ChangesOrder::Path, "", false);
        let tree = tree_of(&repo, &all, &snapshot);
        let lines = tree.lines(None);
        let mut inside = Vec::new();
        for at in &lines {
            if let Some(ListRow::Folder(folder)) = tree_row(&tree, *at as usize, &snapshot, &Selection::default(), &lines) {
                inside.push((folder.path, folder.conflicts));
            }
        }
        assert_eq!(inside, [("docs/", 0), ("src/", 2), ("src/deep/", 1), ("src/deep/inner/", 1)].map(|(path, conflicts)| (path.to_string(), conflicts)));

        let next = |key: &ListKey, after: &str, open: Option<Vec<String>>| next_conflict(&repo, key, &snapshot, after, open).unwrap();
        let found = |path: &str, folders: &[&str], index| Some(NextConflict { path: path.to_string(), folders: folders.iter().map(|folder| folder.to_string()).collect(), index });
        assert_eq!(next(&all, "", Some(Vec::new())), found("src/deep/inner/b.txt", &["src/", "src/deep/", "src/deep/inner/"], 4), "docs/, src/, deep/ and inner/ are above it");
        assert_eq!(next(&all, "src/deep/inner/b.txt", Some(Vec::new())), found("src/z.txt", &["src/"], 3), "deep/ stays closed above it");
        assert_eq!(next(&all, "z.txt", None), found("src/deep/inner/b.txt", &[], 0), "past the last one it starts over");
        assert_eq!(next(&all, "src/deep/ok.txt", None), found("src/z.txt", &[], 1), "a resolved file goes on from where it was");
        assert_eq!(next(&key(ChangesOrder::Path, "README", false), "", None), None);
        manager.close_all();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
