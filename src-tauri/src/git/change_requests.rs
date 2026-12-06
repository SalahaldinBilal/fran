//! A change request's commits and files read here, and its branch made a local one.

use std::sync::Arc;

use tauri::State;
use tauri::ipc::Channel;

use super::commands::{RefComparison, compare_ids};
use super::manager::{GitManager, OpenRepo};
use super::remote::{Asks, RemoteEvent, asked, progress_to};
use crate::error::{AppError, AppResult};
use crate::forge::accounts::AccountStore;
use crate::forge::change_commands::{Opened, open};
use crate::forge::commands::Forges;
use crate::git_store::{RepositoryStore, note_remotes, plain_remote};
use crate::vault::Vault;

fn opened_for(forges: &Forges, accounts: &AccountStore, repositories: &RepositoryStore, vault: &Vault, repo: &OpenRepo) -> AppResult<Opened> {
    let opened = open(forges, accounts, repositories, vault, &repo.repository)?;
    if !repo.checkout().remotes().iter().any(|remote| remote.name == opened.target.remote) {
        return Err(AppError::general(format!("This folder has no remote named {} anymore", opened.target.remote)));
    }
    Ok(opened)
}

async fn has_commit(repo: &OpenRepo, id: &str) -> bool {
    repo.checkout().resolve_commit(id).await.ok().flatten().is_some_and(|found| found == id)
}

async fn fetch(asks: &Asks, repo: &OpenRepo, remote: &str, refs: Vec<String>, operation: String, events: Channel<RemoteEvent>) -> AppResult<()> {
    let (cancel, _running) = asks.start(operation);
    let progress = progress_to(Some(events.clone()));
    let url = repo.checkout().remotes().into_iter().find(|known| known.name == remote).map(|known| known.url).unwrap_or_default();
    let access = asks.access(&url, Some(&repo.repository));
    asked(asks, Some(events), cancel, access, async |asking| repo.checkout().fetch_refs(remote, &refs, asking, progress).await).await?;
    Ok(())
}

/// What the change request changes: the commits its head has that the base hasn't, and the files since the two split,
/// fetched from the forge first when they aren't here. `head` and `base` are the commits its page names.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_change_request_files(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    checkout: String,
    number: u64,
    head: String,
    base: String,
    base_branch: String,
    operation: String,
    events: Channel<RemoteEvent>,
) -> AppResult<RefComparison> {
    let repo = manager.get(&checkout)?;
    for id in [&head, &base] {
        if id.len() < 40 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(AppError::general("The forge gave a commit id Fran can't read"));
        }
    }
    if !has_commit(&repo, &head).await || !has_commit(&repo, &base).await {
        let opened = opened_for(&forges, &accounts, &repositories, &vault, &repo)?;
        let refs = vec![opened.forge.head_ref(number), format!("refs/heads/{base_branch}")];
        fetch(&asks, &repo, &opened.target.remote, refs, operation, events).await?;
        if !has_commit(&repo, &head).await {
            return Err(AppError::general(format!("#{number} moved on while it was fetched. Look at it again.")));
        }
        if !has_commit(&repo, &base).await {
            return Err(AppError::general(format!("{base_branch} moved on while it was fetched. Look at it again.")));
        }
    }
    compare_ids(&repo, base, head, false).await
}

/// Files suggestions are read from and written to stay under this, like the diff's own limit for colors.
const SUGGESTION_FILE_LIMIT: u64 = 10 * 1024 * 1024;

/// Lines `from` to `to` (from 1) of a file as it is in a commit, for a suggestion that starts from them.
#[tauri::command]
pub async fn git_lines_at(manager: State<'_, Arc<GitManager>>, checkout: String, commit: String, path: String, from: usize, to: usize) -> AppResult<Vec<String>> {
    if commit.len() < 7 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) || from == 0 || to < from {
        return Err(AppError::general("Those lines can't be read"));
    }
    let repo = manager.get(&checkout)?;
    let name = format!("{commit}:{path}");
    let (_, bytes) = repo.checkout().reads().object(name.as_bytes(), SUGGESTION_FILE_LIMIT).await?.ok_or_else(|| AppError::not_found(format!("{path} isn't in that commit")))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.lines().skip(from - 1).take(to - from + 1).map(str::to_string).collect())
}

/// Puts a suggestion's lines in place of lines `from` to `to` (from 1) of the file on disk, as long as those lines are
/// still `expected`. The file's line endings are kept.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_apply_suggestion(manager: State<'_, Arc<GitManager>>, checkout: String, path: String, from: usize, to: usize, expected: Vec<String>, lines: Vec<String>) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let file = super::files::inside(repo.checkout().root(), &path)?;
    if !git_engine::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file() && meta.len() <= SUGGESTION_FILE_LIMIT) {
        return Err(AppError::general(format!("{path} isn't a file Fran changes here")));
    }
    let text = git_engine::fs::read_to_string(&file).map_err(|error| AppError::general(format!("{path} couldn't be read: {error}")))?;
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let ends_with_newline = text.ends_with('\n');
    let mut current: Vec<&str> = text.lines().collect();
    if from == 0 || to < from || to > current.len() || current[from - 1..to] != expected.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        return Err(AppError::general(format!("Those lines of {path} changed here since, so the suggestion wasn't applied")));
    }
    current.splice(from - 1..to, lines.iter().map(String::as_str));
    let mut written = current.join(ending);
    if ends_with_newline {
        written.push_str(ending);
    }
    git_engine::fs::write(&file, written).map_err(|error| AppError::general(format!("{path} couldn't be written: {error}")))?;
    Ok(())
}

/// A local branch for the change request's head, following its remote branch, made when there's none yet. Returns
/// its name. A head in a fork gets the fork as a remote named after its owner.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_prepare_change_request(
    manager: State<'_, Arc<GitManager>>,
    asks: State<'_, Asks>,
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    checkout: String,
    number: u64,
    operation: String,
    events: Channel<RemoteEvent>,
) -> AppResult<String> {
    let repo = manager.get(&checkout)?;
    let opened = opened_for(&forges, &accounts, &repositories, &vault, &repo)?;
    let detail = opened.forge.change_request(&opened.target.repo, number).await?;
    let branch = detail.summary.head_branch.clone();
    let remote = match &detail.summary.head_owner {
        None => opened.target.remote.clone(),
        Some(owner) => {
            let (Some(https), ssh) = (detail.head_clone_url.clone(), detail.head_ssh_url.clone()) else {
                return Err(AppError::general(format!("The fork #{number} came from is gone, so its branch can't be checked out. Its changes are still listed here.")));
            };
            let remotes = repo.checkout().remotes();
            let same = |url: &str| plain_remote(url).is_some_and(|plain| plain_remote(&https).as_ref() == Some(&plain));
            match remotes.iter().find(|known| same(&known.url)) {
                Some(known) => known.name.clone(),
                None => {
                    let name = [owner.to_lowercase(), format!("{}-fork", owner.to_lowercase())]
                        .into_iter()
                        .find(|name| !remotes.iter().any(|known| &known.name == name))
                        .ok_or_else(|| AppError::general(format!("This repository already has remotes named {0} and {0}-fork for other addresses", owner.to_lowercase())))?;
                    let over_ssh = opened.target.url.contains('@') && !opened.target.url.to_ascii_lowercase().starts_with("http");
                    let url = if over_ssh { ssh.unwrap_or(https) } else { https };
                    repo.checkout().add_remote(&name, &url).await?;
                    manager.config_changed(repo.checkout().common_dir()).await;
                    note_remotes(&repositories, &repo.repository, repo.checkout())?;
                    name
                }
            }
        }
    };
    fetch(&asks, &repo, &remote, vec![format!("refs/heads/{branch}")], operation, events).await?;
    let local: Vec<String> = repo.checkout().branches().await?.into_iter().filter(|known| !known.remote).map(|known| known.name).collect();
    let follows = |name: &str| repo.checkout().upstream_of(name).is_some_and(|(at, merge)| at == remote && merge == branch);
    if let Some(found) = local.iter().find(|name| follows(name)) {
        return Ok(found.clone());
    }
    let name = [branch.clone(), format!("pr/{number}")]
        .into_iter()
        .find(|name| !local.contains(name))
        .ok_or_else(|| AppError::general(format!("Branches named {branch} and pr/{number} are already here, following something else")))?;
    repo.checkout().make_tracking_branch(name.clone(), format!("{remote}/{branch}")).await?;
    Ok(name)
}
