//! A repository's worktrees and submodules: listing them under it in the picker, and changing them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::Checkout;
use git_engine::history::CommitFiles;
use git_engine::status::Section;
use git_engine::submodules::{SubmoduleInfo, SubmoduleState};
use git_engine::worktrees::{WorktreeInfo, WorktreeStart};
use serde::Serialize;
use tauri::State;

use super::commands::belongs_to;
use super::manager::GitManager;
use crate::error::{AppError, AppResult};
use crate::git_store::{GitLocalStore, checkout_key, path_of};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChildKind {
    Worktree,
    Submodule,
}

/// A row under a repository in the picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Child {
    kind: ChildKind,
    /// The folder, what `git_open` takes as `inside`.
    path: String,
    /// The worktree's folder name, or the submodule's path in its parent.
    label: String,
    branch: Option<String>,
    /// The commit it has checked out, for one on no branch.
    commit: Option<String>,
    /// Changed files. None when it isn't set up or couldn't be read.
    changes: Option<usize>,
    ahead: Option<u32>,
    behind: Option<u32>,
    set_up: bool,
    /// A submodule that isn't on the commit its parent records.
    moved: bool,
    locked: bool,
    /// A worktree whose folder is gone.
    gone: bool,
    /// A submodule holding submodules of its own.
    has_children: bool,
}

#[derive(Default)]
struct Counts {
    changes: Option<usize>,
    ahead_behind: Option<(u32, u32)>,
    branch: Option<String>,
    commit: Option<String>,
    nested: bool,
}

async fn counts(git: &Arc<git_engine::Git>, folder: &Path) -> Counts {
    let Ok(checkout) = Checkout::open(git.clone(), folder).await else { return Counts::default() };
    if checkout.refresh().await.is_err() {
        return Counts::default();
    }
    let snapshot = checkout.snapshot();
    let nested = checkout.submodules().await.is_ok_and(|found| !found.is_empty());
    checkout.close().await;
    Counts {
        changes: Some(snapshot.section_len(Section::All)),
        ahead_behind: snapshot.branch.ahead_behind,
        branch: snapshot.branch.name.clone(),
        commit: snapshot.branch.commit.map(|commit| commit.to_string()),
        nested,
    }
}

/// The repository's shared git folder, read from the files git keeps, without running git.
fn common_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if git_engine::fs::is_dir(&dot) {
        return Some(dot);
    }
    let text = git_engine::fs::read_to_string(&dot).ok()?;
    let gitdir = text.strip_prefix("gitdir:")?.trim();
    let own = match git_engine::remote::split(root) {
        Some((host, _)) if gitdir.starts_with('/') => git_engine::remote::path_on(&host, gitdir),
        _ => root.join(gitdir),
    };
    match git_engine::fs::read_to_string(own.join("commondir")) {
        Ok(common) => Some(own.join(common.trim())),
        Err(_) => Some(own),
    }
}

/// Whether the folder has worktrees or submodules, from the files alone, so all repositories are asked at once. One on
/// an SSH host is only looked at while Fran is connected to that host, so listing never logs in.
fn has_children(root: &Path) -> bool {
    if git_engine::remote::split(root).is_some_and(|(host, _)| git_engine::remote::registered(&host).is_none()) {
        return false;
    }
    if git_engine::fs::read_to_string(root.join(".gitmodules")).is_ok_and(|text| text.contains("[submodule")) {
        return true;
    }
    common_dir(root).is_some_and(|common| git_engine::fs::read_dir(common.join("worktrees")).is_ok_and(|entries| !entries.is_empty()))
}

/// The repositories on this computer that have worktrees or submodules, by id.
#[tauri::command]
pub async fn git_repositories_with_children(local: State<'_, Arc<GitLocalStore>>) -> AppResult<Vec<String>> {
    let paths = local.read(|file| file.paths.clone())?;
    let found = tauri::async_runtime::spawn_blocking(move || paths.into_iter().filter(|(_, path)| has_children(Path::new(path))).map(|(id, _)| id).collect());
    found.await.map_err(|error| AppError::general(error.to_string()))
}

/// Repositories whose changed files are read at the same time, so a long list doesn't start dozens of gits at once.
const CHANGES_READ_AT_ONCE: usize = 4;

async fn changed_files(git: &Arc<git_engine::Git>, folder: &Path) -> Option<usize> {
    let checkout = Checkout::open(git.clone(), folder).await.ok()?;
    let read = checkout.refresh().await.ok().map(|snapshot| snapshot.section_len(Section::All));
    checkout.close().await;
    read
}

/// How many files each repository on this computer has changed, by id. One on an SSH host is only read while Fran is
/// connected to that host, so listing never logs in, and one that can't be read is left out.
#[tauri::command]
pub async fn git_repository_changes(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>) -> AppResult<HashMap<String, usize>> {
    let paths = local.read(|file| file.paths.clone())?;
    let turns = Arc::new(tokio::sync::Semaphore::new(CHANGES_READ_AT_ONCE));
    let mut reading = tokio::task::JoinSet::new();
    for (id, path) in paths {
        let root = PathBuf::from(path);
        if git_engine::remote::split(&root).is_some_and(|(host, _)| git_engine::remote::registered(&host).is_none()) {
            continue;
        }
        let Ok(git) = manager.git_for(&root).await else { continue };
        let turns = turns.clone();
        reading.spawn(async move {
            let _turn = turns.acquire_owned().await;
            (id, changed_files(&git, &root).await)
        });
    }
    let mut found = HashMap::new();
    while let Some(Ok((id, changed))) = reading.join_next().await {
        if let Some(changed) = changed {
            found.insert(id, changed);
        }
    }
    Ok(found)
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned())
}

/// The worktrees of the repository (only for the repository itself) and the submodules of `inside` or the repository,
/// each with its changes counted. Children are read one at a time on the way, and all of a level's statuses at once.
#[tauri::command]
pub async fn git_repository_children(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, inside: Option<String>) -> AppResult<Vec<Child>> {
    let root = path_of(&local, &repository)?;
    let folder = match &inside {
        Some(inside) => belongs_to(&manager, &root, Path::new(inside)).await?.0,
        None => root,
    };
    let git = manager.git_for(&folder).await?;
    let checkout = Checkout::open(git.clone(), &folder).await?;
    let mut rows: Vec<(Child, Option<PathBuf>)> = Vec::new();
    if inside.is_none() {
        for worktree in checkout.worktrees().await?.into_iter().filter(|worktree| !worktree.main && !worktree.bare) {
            let gone = worktree.prunable.is_some() || !git_engine::fs::is_dir(&worktree.path);
            let row = Child {
                kind: ChildKind::Worktree,
                label: folder_name(&worktree.path),
                path: worktree.path.to_string_lossy().into_owned(),
                branch: worktree.branch.clone(),
                commit: None,
                changes: None,
                ahead: None,
                behind: None,
                set_up: !gone,
                moved: false,
                locked: worktree.locked.is_some(),
                gone,
                has_children: false,
            };
            rows.push((row, (!gone).then_some(worktree.path)));
        }
    }
    for submodule in checkout.submodules().await? {
        let Ok(path) = git_engine::submodules::safe_path(checkout.root(), &submodule.path) else { continue };
        let set_up = submodule.state != SubmoduleState::NotSetUp;
        let row = Child {
            kind: ChildKind::Submodule,
            label: submodule.path.clone(),
            path: path.to_string_lossy().into_owned(),
            branch: None,
            commit: None,
            changes: None,
            ahead: None,
            behind: None,
            set_up,
            moved: submodule.state == SubmoduleState::Moved,
            locked: false,
            gone: false,
            has_children: false,
        };
        rows.push((row, set_up.then_some(path)));
    }
    let mut reading = tokio::task::JoinSet::new();
    for (at, (_, folder)) in rows.iter().enumerate() {
        if let Some(folder) = folder.clone() {
            let git = git.clone();
            reading.spawn(async move { (at, counts(&git, &folder).await) });
        }
    }
    while let Some(Ok((at, read))) = reading.join_next().await {
        let row = &mut rows[at].0;
        row.changes = read.changes;
        row.ahead = read.ahead_behind.map(|(ahead, _)| ahead);
        row.behind = read.ahead_behind.map(|(_, behind)| behind);
        row.branch = row.branch.take().or(read.branch);
        row.commit = read.commit;
        row.has_children = read.nested;
    }
    Ok(rows.into_iter().map(|(row, _)| row).collect())
}

#[tauri::command]
pub async fn git_worktrees(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<WorktreeInfo>> {
    Ok(manager.get(&checkout)?.checkout().worktrees().await?)
}

#[tauri::command]
pub async fn git_add_worktree(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, start: WorktreeStart) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().add_worktree(PathBuf::from(path.trim()), start).await?)
}

#[tauri::command]
pub async fn git_worktree_from_stash(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, branch: String, stash: String) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().worktree_from_stash(PathBuf::from(path.trim()), branch, stash).await?)
}

/// Worktree changes are made from the repository the tab has open, whichever of its folders that is.
async fn repository_checkout(manager: &GitManager, local: &GitLocalStore, repository: &str) -> AppResult<Arc<Checkout>> {
    let path = path_of(local, repository)?;
    Ok(Checkout::open(manager.git_for(&path).await?, &path).await?)
}

#[tauri::command]
pub async fn git_remove_worktree(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, path: String, force: bool) -> AppResult<()> {
    let checkout = repository_checkout(&manager, &local, &repository).await?;
    manager.release_folder(Path::new(&path)).await;
    Ok(checkout.remove_worktree(Path::new(&path), force).await?)
}

#[tauri::command]
pub async fn git_lock_worktree(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, path: String, reason: Option<String>) -> AppResult<()> {
    Ok(repository_checkout(&manager, &local, &repository).await?.lock_worktree(Path::new(&path), reason).await?)
}

#[tauri::command]
pub async fn git_unlock_worktree(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, path: String) -> AppResult<()> {
    Ok(repository_checkout(&manager, &local, &repository).await?.unlock_worktree(Path::new(&path)).await?)
}

#[tauri::command]
pub async fn git_move_worktree(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, path: String, to: String) -> AppResult<()> {
    let checkout = repository_checkout(&manager, &local, &repository).await?;
    manager.release_folder(Path::new(&path)).await;
    Ok(checkout.move_worktree(Path::new(&path), Path::new(to.trim())).await?)
}

#[tauri::command]
pub async fn git_prune_worktrees(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String) -> AppResult<()> {
    Ok(repository_checkout(&manager, &local, &repository).await?.prune_worktrees().await?)
}

#[tauri::command]
pub async fn git_submodules(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<SubmoduleInfo>> {
    Ok(manager.get(&checkout)?.checkout().submodules().await?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedPath {
    path: String,
    change: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleChangesView {
    /// The submodule opened for reading, whose diffs open with `git_commit_diff_open` and `commit` as `range`.
    inner: Option<String>,
    /// Its `OpenRepo.place`, for its authors' pictures.
    place: String,
    range: String,
    commits: Vec<git_engine::history::CommitSummary>,
    back: bool,
    files: Vec<super::commands::CommitFileRow>,
    missing: Vec<String>,
    on_remote: bool,
    /// Work in the submodule's folder that isn't committed there, opened with `git_diff_open` on `inner`.
    uncommitted: Vec<ChangedPath>,
    set_up: bool,
}

/// What the submodule at `path` moved by, with its folder opened for reading. `git_close` the `inner` id once done.
#[tauri::command]
pub async fn git_submodule_changes(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, old: Option<String>, new: Option<String>) -> AppResult<SubmoduleChangesView> {
    let repo = manager.get(&checkout)?;
    let parent = repo.checkout().clone();
    let mut view = SubmoduleChangesView { inner: None, place: String::new(), range: String::new(), commits: Vec::new(), back: false, files: Vec::new(), missing: Vec::new(), on_remote: false, uncommitted: Vec::new(), set_up: false };
    let Ok(inner) = parent.submodule_checkout(&path).await else { return Ok(view) };
    view.set_up = true;
    let place = checkout_key(&repo.repository, Some(&git_engine::submodules::safe_path(parent.root(), &path)?.to_string_lossy()));
    view.place = place.clone();
    // In the one list the new side is the folder on disk, which is on the commit it has checked out.
    let new = match new {
        Some(new) => Some(new),
        None => inner.command().args(["rev-parse", "--verify", "--quiet", "HEAD"]).background().text().await.ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty()),
    };
    let range = format!("{}..{}", old.as_deref().unwrap_or_default(), new.as_deref().unwrap_or_default());
    view.range = range.clone();
    if let (Some(old), Some(new)) = (&old, &new) {
        let changes = parent.submodule_changes(&path, old, new).await?;
        view.commits = changes.commits;
        view.back = changes.back;
        view.missing = changes.missing;
        view.on_remote = changes.on_remote;
        view.files = changes.files.iter().map(super::commands::CommitFileRow::of).collect();
        let id = manager.open_for_reads(inner.clone(), place).await?;
        manager.get(&id)?.keep_files(range, Arc::new(CommitFiles { files: changes.files, renames_skipped: false }));
        view.inner = Some(id);
    } else {
        view.inner = Some(manager.open_for_reads(inner.clone(), place).await?);
    }
    let snapshot = inner.snapshot();
    view.uncommitted = snapshot.rows(Section::All, 0, usize::MAX).map(|entry| ChangedPath { path: String::from_utf8_lossy(entry.path).into_owned(), change: super::commands::change_of(&entry) }).collect();
    Ok(view)
}

#[tauri::command]
pub async fn git_remove_submodule(manager: State<'_, Arc<GitManager>>, checkout: String, path: String) -> AppResult<()> {
    let parent = manager.get(&checkout)?.checkout().clone();
    if let Ok(folder) = git_engine::submodules::safe_path(parent.root(), &path) {
        manager.release_folder(&folder).await;
    }
    Ok(parent.remove_submodule(path).await?)
}

#[tauri::command]
pub async fn git_set_submodule_url(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, url: String) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().set_submodule_url(path, url).await?)
}

/// A null branch follows the remote's default branch again.
#[tauri::command]
pub async fn git_set_submodule_branch(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, branch: Option<String>) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().set_submodule_branch(path, branch).await?)
}

#[tauri::command]
pub async fn git_sync_submodules(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().sync_submodules().await?)
}

/// Submodules whose recorded commit no remote of theirs has, so a push would point at something nobody can fetch.
#[tauri::command]
pub async fn git_unpushed_submodules(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<String>> {
    Ok(manager.get(&checkout)?.checkout().unpushed_submodules().await.map_err(AppError::from)?)
}

/// Submodules with changes not committed inside them, which a commit here leaves out.
#[tauri::command]
pub async fn git_submodules_with_work(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<String>> {
    let snapshot = manager.get(&checkout)?.checkout().snapshot();
    Ok(snapshot
        .rows(Section::All, 0, usize::MAX)
        .filter(|entry| entry.submodule.is && (entry.submodule.modified || entry.submodule.untracked))
        .map(|entry| String::from_utf8_lossy(entry.path).into_owned())
        .collect())
}
