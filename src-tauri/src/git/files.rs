use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

use super::manager::GitManager;
use crate::error::{AppError, AppResult};

/// Types the OS runs, or hands to something that runs them, when they're opened.
const RUNNABLE: &[&str] = &[
    "exe", "com", "bat", "cmd", "msi", "msix", "msixbundle", "appx", "appxbundle", "application", "scr", "pif", "cpl", "msc", "hta", "lnk", "url", "reg", "inf", "ps1",
    "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "jar", "sh", "bash", "zsh", "csh", "fish", "command", "tool", "app", "pkg", "mpkg", "dmg", "terminal",
    "workflow", "scpt", "applescript", "desktop", "run", "bin", "appimage", "deb", "rpm", "py", "pyw", "pl", "rb",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenOutcome {
    Opened,
    /// Not opened, since opening it would run it. Asked again with `allow_running`.
    Runnable,
}

/// Paths come from the window, so only plain names inside the checkout are taken.
pub(crate) fn inside(root: &Path, path: &str) -> AppResult<PathBuf> {
    let relative = Path::new(path);
    // A colon on Windows would name a stream of the file instead. On an SSH host it's a plain character.
    let stream = cfg!(windows) && path.contains(':') && !git_engine::remote::is_remote(root);
    if path.is_empty() || stream || !relative.components().all(|part| matches!(part, Component::Normal(_))) {
        return Err(AppError::general(format!("\"{path}\" isn't a path in this repository")));
    }
    Ok(root.join(relative))
}

/// The file manager and programs on this computer can't open a folder on an SSH host.
pub(crate) fn here_only(root: &Path) -> AppResult<()> {
    if git_engine::remote::is_remote(root) {
        return Err(AppError::general("This repository is on an SSH host, so its files can't be opened on this computer"));
    }
    Ok(())
}

fn runnable(path: &Path) -> bool {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let listed = |path: &Path| path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| RUNNABLE.contains(&extension.to_ascii_lowercase().as_str()));
    listed(path) || listed(&target) || executable(&target)
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> bool {
    false
}

/// A file that's gone shows the nearest folder that's still there.
#[tauri::command]
pub async fn git_reveal_path(app: tauri::AppHandle, manager: State<'_, Arc<GitManager>>, checkout: String, path: String) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let root = repo.checkout().root().to_path_buf();
    here_only(&root)?;
    let full = inside(&root, &path)?;
    let failed = |error: tauri_plugin_opener::Error| AppError::general(format!("Couldn't show it in the file manager: {error}"));
    if full.symlink_metadata().is_ok() {
        return app.opener().reveal_item_in_dir(&full).map_err(failed);
    }
    let folder = full.ancestors().skip(1).find(|folder| folder.starts_with(&root) && folder.is_dir()).unwrap_or(&root).to_path_buf();
    app.opener().open_path(folder.to_string_lossy(), None::<&str>).map_err(failed)
}

#[tauri::command]
pub async fn git_open_path(app: tauri::AppHandle, manager: State<'_, Arc<GitManager>>, checkout: String, path: String, allow_running: bool) -> AppResult<OpenOutcome> {
    let repo = manager.get(&checkout)?;
    here_only(repo.checkout().root())?;
    let full = inside(repo.checkout().root(), &path)?;
    if !full.exists() {
        return Err(AppError::not_found(format!("{path} isn't in the folder anymore")));
    }
    if !allow_running && runnable(&full) {
        return Ok(OpenOutcome::Runnable);
    }
    app.opener().open_path(full.to_string_lossy(), None::<&str>).map_err(|error| AppError::general(format!("Couldn't open {path}: {error}")))?;
    Ok(OpenOutcome::Opened)
}
