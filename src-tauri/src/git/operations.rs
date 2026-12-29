use std::sync::Arc;

use git_engine::conflicts::{Choice, ConflictView, Side};
use git_engine::merging::{MergeHow, MergePreview, Outcome};
use git_engine::rebase::{PlanStep, PlannedCommit};
use git_engine::selection::Included;
use git_engine::status::Section;
use serde::Serialize;
use tauri::State;

use super::commands::noting_submodules;
use super::manager::{GitManager, OpenRepo};
use super::remote::Asks;
use crate::error::{AppError, AppResult};
use crate::settings::SettingsStore;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationResult {
    stopped: bool,
}

/// Read on each call, so a change in Settings applies at once.
pub fn remember_resolutions(settings: &SettingsStore, repo: &OpenRepo) {
    let on = settings.read(|file| file.settings.as_ref().and_then(|settings| settings.pointer("/git/rememberResolutions")).and_then(|value| value.as_bool())).ok().flatten();
    repo.checkout().set_remember_resolutions(on.unwrap_or(false));
}

fn finished(repo: &OpenRepo, outcome: Outcome) -> OperationResult {
    for step in outcome.steps {
        repo.done(Some(step));
    }
    OperationResult { stopped: outcome.stopped }
}

#[tauri::command]
pub async fn git_merge_preview(manager: State<'_, Arc<GitManager>>, checkout: String, branch: String, rebase: bool) -> AppResult<MergePreview> {
    Ok(manager.get(&checkout)?.checkout().merge_preview(branch, rebase).await?)
}

#[tauri::command]
pub async fn git_merge(manager: State<'_, Arc<GitManager>>, settings: State<'_, Arc<SettingsStore>>, checkout: String, branch: String, how: MergeHow) -> AppResult<OperationResult> {
    let repo = manager.get(&checkout)?;
    remember_resolutions(&settings, &repo);
    let outcome = noting_submodules(&repo, repo.checkout().merge(branch, how)).await?;
    Ok(finished(&repo, outcome))
}

#[tauri::command]
pub async fn git_rebase(manager: State<'_, Arc<GitManager>>, settings: State<'_, Arc<SettingsStore>>, checkout: String, onto: String) -> AppResult<OperationResult> {
    let repo = manager.get(&checkout)?;
    remember_resolutions(&settings, &repo);
    let outcome = noting_submodules(&repo, repo.checkout().rebase(onto)).await?;
    Ok(finished(&repo, outcome))
}

/// `commits` oldest first.
#[tauri::command]
pub async fn git_cherry_pick(manager: State<'_, Arc<GitManager>>, settings: State<'_, Arc<SettingsStore>>, checkout: String, commits: Vec<String>, onto: Option<String>) -> AppResult<OperationResult> {
    let repo = manager.get(&checkout)?;
    remember_resolutions(&settings, &repo);
    let outcome = noting_submodules(&repo, repo.checkout().cherry_pick(commits, onto)).await?;
    Ok(finished(&repo, outcome))
}

/// `commits` newest first.
#[tauri::command]
pub async fn git_revert(manager: State<'_, Arc<GitManager>>, settings: State<'_, Arc<SettingsStore>>, checkout: String, commits: Vec<String>) -> AppResult<OperationResult> {
    let repo = manager.get(&checkout)?;
    remember_resolutions(&settings, &repo);
    let outcome = noting_submodules(&repo, repo.checkout().revert(commits)).await?;
    Ok(finished(&repo, outcome))
}

#[tauri::command]
pub async fn git_reset_to(manager: State<'_, Arc<GitManager>>, checkout: String, commit: String) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    repo.done(Some(repo.checkout().reset_to(commit).await?));
    Ok(())
}

/// Takes the checked files whole.
#[tauri::command]
pub async fn git_continue(manager: State<'_, Arc<GitManager>>, settings: State<'_, Arc<SettingsStore>>, asks: State<'_, Asks>, checkout: String) -> AppResult<OperationResult> {
    let repo = manager.get(&checkout)?;
    remember_resolutions(&settings, &repo);
    let snapshot = repo.checkout().snapshot();
    let mut paths = Vec::new();
    {
        let selection = repo.selection.lock().map_err(|_| AppError::general("The list of checked files is damaged"))?;
        for entry in snapshot.rows(Section::All, 0, usize::MAX) {
            match selection.included(entry.path) {
                Included::None => {}
                Included::All => paths.push(entry.path.to_vec()),
                Included::Some => return Err(AppError::general(format!("Going on takes whole files. Check all of {} or none of it.", String::from_utf8_lossy(entry.path)))),
            }
        }
    }
    let server = asks.server().await?;
    let outcome = noting_submodules(&repo, repo.checkout().continue_operation(paths, Some(server))).await?;
    Ok(finished(&repo, outcome))
}

#[tauri::command]
pub async fn git_skip(manager: State<'_, Arc<GitManager>>, settings: State<'_, Arc<SettingsStore>>, asks: State<'_, Asks>, checkout: String) -> AppResult<OperationResult> {
    let repo = manager.get(&checkout)?;
    remember_resolutions(&settings, &repo);
    let server = asks.server().await?;
    let outcome = noting_submodules(&repo, repo.checkout().skip_commit(Some(server))).await?;
    Ok(finished(&repo, outcome))
}

#[tauri::command]
pub async fn git_abort(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    Ok(noting_submodules(&repo, repo.checkout().abort_operation()).await?)
}

#[tauri::command]
pub async fn git_conflict(manager: State<'_, Arc<GitManager>>, checkout: String, path: String) -> AppResult<ConflictView> {
    let repo = manager.get(&checkout)?;
    let snapshot = repo.checkout().snapshot();
    let entry = snapshot.find_shown(&path).ok_or_else(|| AppError::general(format!("{path} has no conflict anymore")))?;
    Ok(repo.checkout().conflict(entry.path)?)
}

#[tauri::command]
pub async fn git_resolve_blocks(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, version: String, choices: Vec<Choice>) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let snapshot = repo.checkout().snapshot();
    let entry = snapshot.find_shown(&path).ok_or_else(|| AppError::general(format!("{path} has no conflict anymore")))?;
    Ok(repo.checkout().resolve_blocks(entry.path.to_vec(), version, choices).await?)
}

#[tauri::command]
pub async fn git_take_side(manager: State<'_, Arc<GitManager>>, checkout: String, paths: Vec<String>, side: Side) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let snapshot = repo.checkout().snapshot();
    let paths = paths.iter().filter_map(|path| snapshot.find_shown(path).map(|entry| entry.path.to_vec())).collect();
    Ok(repo.checkout().take_side(paths, side).await?)
}

#[tauri::command]
pub async fn git_rebase_plan(manager: State<'_, Arc<GitManager>>, checkout: String, base: Option<String>) -> AppResult<Vec<PlannedCommit>> {
    Ok(manager.get(&checkout)?.checkout().rebase_plan(base).await?)
}

#[tauri::command]
pub async fn git_run_rebase_plan(manager: State<'_, Arc<GitManager>>, settings: State<'_, Arc<SettingsStore>>, asks: State<'_, Asks>, checkout: String, base: Option<String>, steps: Vec<PlanStep>) -> AppResult<OperationResult> {
    let repo = manager.get(&checkout)?;
    remember_resolutions(&settings, &repo);
    let server = asks.server().await?;
    let outcome = noting_submodules(&repo, repo.checkout().run_rebase_plan(base, steps, server)).await?;
    Ok(finished(&repo, outcome))
}
