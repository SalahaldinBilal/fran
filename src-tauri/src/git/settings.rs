//! The repository settings dialog, and showing a repository's folder.

use std::path::PathBuf;
use std::sync::Arc;

use git_engine::Checkout;
use git_engine::repository::RepositorySettings;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

use super::manager::GitManager;
use crate::error::{AppError, AppResult};
use crate::git_store::{GitLocalStore, RepositoryStore, note_remotes, path_of};

pub(crate) async fn repository_checkout(manager: &GitManager, local: &GitLocalStore, repository: &str) -> AppResult<Arc<Checkout>> {
    let path = path_of(local, repository)?;
    Ok(Checkout::open(manager.git_for(&path).await?, &path).await?)
}

/// Runs a change to the repository's config, then lets its open checkouts see it.
pub(crate) async fn changing_config<F, Fut>(manager: &GitManager, local: &GitLocalStore, repository: &str, change: F) -> AppResult<()>
where
    F: FnOnce(Arc<Checkout>) -> Fut,
    Fut: Future<Output = git_engine::GitResult<()>>,
{
    let checkout = repository_checkout(manager, local, repository).await?;
    let result = change(checkout.clone()).await;
    manager.config_changed(checkout.common_dir()).await;
    Ok(result?)
}

#[tauri::command]
pub async fn git_repository_settings(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String) -> AppResult<RepositorySettings> {
    Ok(repository_checkout(&manager, &local, &repository).await?.repository_settings().await?)
}

/// The saved remotes follow, so other computers clone from the new ones.
async fn remotes_changed(manager: &GitManager, repositories: &RepositoryStore, local: &GitLocalStore, repository: &str) -> AppResult<()> {
    note_remotes(repositories, repository, &*repository_checkout(manager, local, repository).await?)
}

#[tauri::command]
pub async fn git_add_remote(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    repository: String,
    name: String,
    url: String,
) -> AppResult<()> {
    changing_config(&manager, &local, &repository, |checkout| async move { checkout.add_remote(&name, &url).await }).await?;
    remotes_changed(&manager, &repositories, &local, &repository).await
}

#[tauri::command]
pub async fn git_rename_remote(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    repository: String,
    from: String,
    to: String,
) -> AppResult<()> {
    changing_config(&manager, &local, &repository, |checkout| async move { checkout.rename_remote(&from, &to).await }).await?;
    remotes_changed(&manager, &repositories, &local, &repository).await
}

#[tauri::command]
pub async fn git_set_remote_url(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    repository: String,
    name: String,
    url: String,
) -> AppResult<()> {
    changing_config(&manager, &local, &repository, |checkout| async move { checkout.set_remote_url(&name, &url).await }).await?;
    remotes_changed(&manager, &repositories, &local, &repository).await
}

#[tauri::command]
pub async fn git_remove_remote(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    repository: String,
    name: String,
) -> AppResult<()> {
    changing_config(&manager, &local, &repository, |checkout| async move { checkout.remove_remote(&name).await }).await?;
    remotes_changed(&manager, &repositories, &local, &repository).await
}

/// Empty or null takes the repository's own value out.
#[tauri::command]
pub async fn git_set_author(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, name: Option<String>, email: Option<String>) -> AppResult<()> {
    changing_config(&manager, &local, &repository, |checkout| async move { checkout.set_author(name, email).await }).await?;
    manager.apply_authors().await;
    Ok(())
}

#[tauri::command]
pub async fn git_save_ignore(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, text: String) -> AppResult<()> {
    Ok(repository_checkout(&manager, &local, &repository).await?.save_ignore(&text)?)
}

/// The folder the tab has open (a worktree or submodule too), else the repository's own.
pub fn folder_of(manager: &GitManager, local: &GitLocalStore, repository: &str, checkout: Option<&str>) -> AppResult<PathBuf> {
    let folder = match checkout {
        Some(checkout) => manager.get(checkout)?.checkout().root().to_path_buf(),
        None => path_of(local, repository)?,
    };
    // A folder on an SSH host is only for programs that reach it there, which check it themselves.
    if !git_engine::remote::is_remote(&folder) && !folder.is_dir() {
        return Err(AppError::not_found(format!("{} isn't there anymore", folder.display())));
    }
    Ok(folder)
}

/// Opens the folder in the file manager.
#[tauri::command]
pub async fn git_reveal_folder(app: tauri::AppHandle, manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, checkout: Option<String>) -> AppResult<()> {
    let folder = folder_of(&manager, &local, &repository, checkout.as_deref())?;
    super::files::here_only(&folder)?;
    app.opener().open_path(folder.to_string_lossy(), None::<&str>).map_err(|error| AppError::general(format!("Couldn't show it in the file manager: {error}")))
}
