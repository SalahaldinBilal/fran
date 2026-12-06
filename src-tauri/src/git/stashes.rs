//! Stashes, named by commit id in every call.

use std::sync::Arc;

use git_engine::selection::Included;
use git_engine::stash::{NewStash, StashCheck, StashInfo};
use git_engine::status::{Kind, Section};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::manager::GitManager;
use crate::error::AppResult;

/// What goes into a new stash.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StashScope {
    Everything,
    /// The files checked for the next commit, also the ones with only some lines in.
    Checked,
    Paths { paths: Vec<String> },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashRequest {
    message: Option<String>,
    scope: StashScope,
    untracked: bool,
    ignored: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StashFileRow {
    path: String,
    original: Option<String>,
    status: String,
}

#[tauri::command]
pub async fn git_stashes(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Vec<StashInfo>> {
    Ok(manager.get(&checkout)?.checkout().stashes().await?)
}

/// The new stash's id, null when there was nothing to stash. Without `untracked`, untracked files among the paths
/// stay where they are.
#[tauri::command]
pub async fn git_stash(manager: State<'_, Arc<GitManager>>, checkout: String, request: StashRequest) -> AppResult<Option<String>> {
    let repo = manager.get(&checkout)?;
    let snapshot = repo.checkout().snapshot();
    let rows: Vec<_> = snapshot.rows(Section::All, 0, usize::MAX).collect();
    let keep = |path: &[u8]| -> Option<Vec<u8>> {
        let entry = rows.iter().find(|entry| entry.path == path)?;
        if matches!(entry.kind, Kind::Untracked) && !request.untracked {
            return None;
        }
        // A folded untracked folder is one row ending in `/`, which git's literal paths take without it.
        Some(path.strip_suffix(b"/").unwrap_or(path).to_vec())
    };
    let paths = match &request.scope {
        StashScope::Everything => None,
        StashScope::Checked => {
            let selection = repo.selection.lock().map_err(|_| crate::error::AppError::general("The list of checked files is damaged"))?.clone();
            Some(rows.iter().filter(|entry| selection.included(entry.path) != Included::None).filter_map(|entry| keep(entry.path)).collect())
        }
        StashScope::Paths { paths } => Some(paths.iter().filter_map(|path| snapshot.find_shown(path).and_then(|entry| keep(entry.path))).collect()),
    };
    let new = NewStash { message: request.message, paths, untracked: request.untracked, ignored: request.ignored };
    Ok(repo.checkout().stash(new).await?)
}

#[tauri::command]
pub async fn git_stash_files(manager: State<'_, Arc<GitManager>>, checkout: String, id: String) -> AppResult<Vec<StashFileRow>> {
    let files = manager.get(&checkout)?.stash_files(&id).await?;
    let shown = |path: &[u8]| String::from_utf8_lossy(path).into_owned();
    Ok(files.files.iter().map(|file| StashFileRow { path: shown(&file.path), original: file.original.as_deref().map(shown), status: (file.status as char).to_string() }).collect())
}

#[tauri::command]
pub async fn git_stash_check(manager: State<'_, Arc<GitManager>>, checkout: String, id: String) -> AppResult<StashCheck> {
    Ok(manager.get(&checkout)?.checkout().check_stash(&id).await?)
}

/// With `drop`, the stash goes once it applied without conflicts, like `git stash pop`.
#[tauri::command]
pub async fn git_apply_stash(manager: State<'_, Arc<GitManager>>, checkout: String, id: String, drop: bool) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().apply_stash(id, drop).await?)
}

#[tauri::command]
pub async fn git_apply_stash_files(manager: State<'_, Arc<GitManager>>, checkout: String, id: String, paths: Vec<String>) -> AppResult<()> {
    let paths = paths.into_iter().map(String::into_bytes).collect();
    Ok(manager.get(&checkout)?.checkout().apply_stash_files(id, paths).await?)
}

#[tauri::command]
pub async fn git_drop_stash(manager: State<'_, Arc<GitManager>>, checkout: String, id: String) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    repo.done(Some(repo.checkout().drop_stash(id).await?));
    Ok(())
}

#[tauri::command]
pub async fn git_rename_stash(manager: State<'_, Arc<GitManager>>, checkout: String, id: String, message: String) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().rename_stash(id, message).await?)
}

#[tauri::command]
pub async fn git_stash_branch(manager: State<'_, Arc<GitManager>>, checkout: String, id: String, name: String) -> AppResult<()> {
    Ok(manager.get(&checkout)?.checkout().stash_to_branch(id, name).await?)
}

/// The stash as a patch `git apply` takes, untracked files included.
#[tauri::command]
pub async fn git_stash_patch(manager: State<'_, Arc<GitManager>>, checkout: String, id: String) -> AppResult<String> {
    let patch = manager.get(&checkout)?.checkout().stash_patch(&id, None).await?;
    Ok(String::from_utf8_lossy(&patch).into_owned())
}
