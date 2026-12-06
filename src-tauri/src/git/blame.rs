use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use git_engine::blame::{BlameCommit, BlameRun};
use serde::Serialize;
use tauri::State;
use tauri::ipc::Channel;

use super::files::inside;
use super::manager::GitManager;
use crate::error::{AppError, AppResult};

/// Past this a file is too long to blame line by line in the window.
const MOST_BLAME_BYTES: u64 = 10 * 1024 * 1024;

static BLAMES: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BlameEvent {
    /// The file's text, which the runs count lines in.
    Text { text: String },
    /// Commits come in the order git first names them, each one's place in the list being its number in `runs`.
    Runs { runs: Vec<BlameRun>, commits: Vec<BlameCommit> },
    Done,
    Failed { message: String },
}

/// Blames a file as it is in `commit`, or on disk. The text comes first, then runs of lines as git finds them. The
/// number it returns stops it with `git_blame_close`.
#[tauri::command]
pub async fn git_blame(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, commit: Option<String>, events: Channel<BlameEvent>) -> AppResult<u64> {
    let repo = manager.get(&checkout)?;
    let text = match &commit {
        Some(commit) => {
            let spec = format!("{commit}:{path}");
            let (info, bytes) = repo.checkout().reads().object(spec.as_bytes(), MOST_BLAME_BYTES).await?.ok_or_else(|| AppError::not_found(format!("{path} isn't in that commit")))?;
            if info.kind != git_engine::reads::ObjectKind::Blob {
                return Err(AppError::general(format!("{path} isn't a file there")));
            }
            bytes
        }
        None => {
            let full = inside(repo.checkout().root(), &path)?;
            match git_engine::fs::off_thread(move || git_engine::fs::read_limited(full, MOST_BLAME_BYTES)).await {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => return Err(AppError::general(format!("{path} is too large to blame here"))),
                Err(_) => return Err(AppError::not_found(format!("{path} isn't in the folder anymore"))),
            }
        }
    };
    if text.contains(&0) {
        return Err(AppError::general(format!("{path} is a binary file, which has no lines to blame")));
    }
    events.send(BlameEvent::Text { text: String::from_utf8_lossy(&text).into_owned() }).map_err(|error| AppError::general(error.to_string()))?;

    let number = BLAMES.fetch_add(1, Ordering::Relaxed);
    let running = repo.clone();
    let task = tauri::async_runtime::spawn(async move {
        let sending = events.clone();
        let result = running.checkout().blame(&path, commit.as_deref(), move |runs, commits| {
            let _ = sending.send(BlameEvent::Runs { runs, commits });
        }).await;
        let _ = events.send(match result {
            Ok(()) => BlameEvent::Done,
            Err(error) => BlameEvent::Failed { message: error.message },
        });
        if let Ok(mut blames) = running.blames.lock() {
            blames.remove(&number);
        }
    });
    if let Ok(mut blames) = repo.blames.lock() {
        blames.insert(number, task);
    }
    Ok(number)
}

#[tauri::command]
pub async fn git_blame_close(manager: State<'_, Arc<GitManager>>, checkout: String, blame: u64) -> AppResult<()> {
    if let Ok(repo) = manager.get(&checkout)
        && let Ok(mut blames) = repo.blames.lock()
        && let Some(task) = blames.remove(&blame)
    {
        task.abort();
    }
    Ok(())
}
