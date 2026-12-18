//! Workflow runs of a saved repository's forge. Reruns go through `forge_rerun`, like a pull request's checks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use tauri::State;

use super::accounts::AccountStore;
use super::change_commands::open;
use super::commands::Forges;
use super::runs::{RunDetail, RunFilter, RunPage, StepLog, Workflow, WorkflowFile};
use crate::error::{AppError, AppResult};
use crate::git_store::RepositoryStore;
use crate::vault::Vault;

#[tauri::command]
pub async fn forge_workflows(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, repositories: State<'_, Arc<RepositoryStore>>, vault: State<'_, Arc<Vault>>, repository: String) -> AppResult<Vec<Workflow>> {
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.workflows(&opened.target.repo).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_runs(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    filter: RunFilter,
    page: u32,
) -> AppResult<RunPage> {
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.runs(&opened.target.repo, &filter, page).await
}

#[tauri::command]
pub async fn forge_run(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, repositories: State<'_, Arc<RepositoryStore>>, vault: State<'_, Arc<Vault>>, repository: String, id: u64) -> AppResult<RunDetail> {
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.run(&opened.target.repo, id).await
}

#[tauri::command]
pub async fn forge_cancel_run(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, repositories: State<'_, Arc<RepositoryStore>>, vault: State<'_, Arc<Vault>>, repository: String, id: u64) -> AppResult<()> {
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.cancel_run(&opened.target.repo, id).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_step_log(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    job: u64,
    step: u32,
) -> AppResult<StepLog> {
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.step_log(&opened.target.repo, job, step).await
}

/// Only files in the workflows folder, as the forge names them in its runs.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_workflow_file(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    path: String,
    reference: String,
) -> AppResult<WorkflowFile> {
    if !path.starts_with(".github/workflows/") || path.split('/').any(|part| part == "..") {
        return Err(AppError::general("That isn't a workflow file"));
    }
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.workflow_file(&opened.target.repo, &path, &reference).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_start_workflow(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    workflow: u64,
    reference: String,
    inputs: HashMap<String, String>,
) -> AppResult<()> {
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.start_workflow(&opened.target.repo, workflow, &reference, &inputs).await
}

/// `to` is where the user picked to save it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_save_artifact(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    id: u64,
    to: PathBuf,
) -> AppResult<()> {
    let opened = open(&forges, &accounts, &repositories, &vault, &repository)?;
    opened.forge.save_artifact(&opened.target.repo, id, &to).await
}
