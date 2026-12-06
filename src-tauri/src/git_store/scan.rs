//! Finding the repositories under a folder, to add many at once.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::{Checkout, Problem};
use serde::Serialize;
use tauri::State;

use super::{GitLocalStore, RepositoryRemote, RepositoryStore, RepositoryView, remember, same_folder};
use crate::error::{AppError, AppResult};
use crate::git::manager::GitManager;

/// Levels below the picked folder.
const DEPTH: usize = 4;
/// Folders looked at before stopping, so a whole drive picked by mistake ends.
const MAX_FOLDERS: usize = 50_000;
/// Hold installed packages, never a repository of the user's own.
const SKIPPED: &[&str] = &["node_modules", "bower_components", "__pycache__"];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FoundRepository {
    pub path: String,
    pub name: String,
    pub added: bool,
    /// `origin`'s address, else the first remote's, without a login. None without remotes.
    pub remote: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundRepositories {
    pub repositories: Vec<FoundRepository>,
    /// It stopped after `MAX_FOLDERS`, so some may be missing.
    pub cut_short: bool,
}

/// A repository's own folder: `.git` is a folder, or a file pointing at one that isn't a worktree's or a submodule's,
/// since those are reached through their repository.
fn is_repository(folder: &Path) -> bool {
    let dot = folder.join(".git");
    let Ok(metadata) = dot.symlink_metadata() else { return false };
    if metadata.is_dir() {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(&dot) else { return false };
    let Some(target) = text.strip_prefix("gitdir:").map(|target| target.trim().replace('\\', "/")) else { return false };
    !target.contains("/worktrees/") && !target.contains("/modules/")
}

fn skipped(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('$') || SKIPPED.contains(&name)
}

/// Repositories at `root` or below it, not looking inside one, nor through links.
pub fn find_under(root: &Path) -> (Vec<PathBuf>, bool) {
    let mut found = Vec::new();
    let mut looked = 0;
    let mut level = vec![root.to_path_buf()];
    for depth in 0..=DEPTH {
        let mut next = Vec::new();
        for folder in level {
            if is_repository(&folder) {
                found.push(folder);
                continue;
            }
            if depth == DEPTH {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                looked += 1;
                if looked > MAX_FOLDERS {
                    found.sort();
                    return (found, true);
                }
                let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
                if is_folder && !skipped(&entry.file_name().to_string_lossy()) {
                    next.push(entry.path());
                }
            }
        }
        level = next;
    }
    found.sort();
    (found, false)
}

/// The repository's remotes from its config file, origin first, without logins, read without running git.
pub fn remotes_in(folder: &Path) -> Vec<RepositoryRemote> {
    let dot = folder.join(".git");
    let git_dir = if dot.is_dir() {
        dot
    } else {
        let Ok(text) = std::fs::read_to_string(&dot) else { return Vec::new() };
        let Some(target) = text.strip_prefix("gitdir:").map(|target| PathBuf::from(target.trim())) else { return Vec::new() };
        if target.is_absolute() { target } else { folder.join(target) }
    };
    let Ok(config) = std::fs::read_to_string(git_dir.join("config")) else { return Vec::new() };
    let mut remote = None;
    let mut remotes: Vec<RepositoryRemote> = Vec::new();
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            let section = line.trim_matches(['[', ']']);
            remote = section.strip_prefix("remote ").map(|name| name.trim().trim_matches('"').to_string());
            continue;
        }
        let Some(name) = &remote else { continue };
        let Some(("url", value)) = line.split_once('=').map(|(key, value)| (key.trim(), value.trim())) else { continue };
        if remotes.iter().any(|known| &known.name == name) {
            continue;
        }
        remotes.push(RepositoryRemote { name: name.clone(), url: git_engine::repository::without_login(value.trim_matches('"')) });
    }
    if let Some(at) = remotes.iter().position(|known| known.name == "origin") {
        let origin = remotes.remove(at);
        remotes.insert(0, origin);
    }
    remotes
}

fn remote_of(folder: &Path) -> Option<String> {
    remotes_in(folder).into_iter().next().map(|remote| remote.url)
}

/// A folder inside a WSL distribution, which reading would start.
pub fn in_wsl(path: &Path) -> bool {
    let text = path.to_string_lossy().to_lowercase();
    text.starts_with(r"\\wsl.localhost\") || text.starts_with(r"\\wsl$\")
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn git_find_repositories(local: State<'_, Arc<GitLocalStore>>, path: String) -> AppResult<FoundRepositories> {
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(AppError::not_found(format!("{path} isn't a folder")));
    }
    let (found, cut_short) = tauri::async_runtime::spawn_blocking(move || {
        let (found, cut_short) = find_under(&root);
        (found.into_iter().map(|path| (remote_of(&path), path)).collect::<Vec<_>>(), cut_short)
    })
    .await
    .map_err(|error| AppError::general(error.to_string()))?;
    let known: Vec<String> = local.read(|file| file.paths.values().cloned().collect())?;
    let repositories = found
        .into_iter()
        .map(|(remote, path)| {
            let text = path.to_string_lossy().into_owned();
            FoundRepository { added: known.iter().any(|known| same_folder(known, &text)), name: name_of(&path), path: text, remote }
        })
        .collect();
    Ok(FoundRepositories { repositories, cut_short })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotAdded {
    pub path: String,
    pub message: String,
    /// Git refuses it for its owner, which "Trust this folder" would fix.
    pub untrusted: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddedRepositories {
    pub added: Vec<RepositoryView>,
    pub failed: Vec<NotAdded>,
}

/// Adds each folder like `git_add_repository`. One that fails doesn't stop the others.
#[tauri::command]
pub async fn git_add_repositories(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    paths: Vec<String>,
) -> AppResult<AddedRepositories> {
    let mut opening = tokio::task::JoinSet::new();
    for (at, path) in paths.into_iter().enumerate() {
        let git = manager.git_for(Path::new(&path)).await?;
        opening.spawn(async move { (at, path.clone(), Checkout::open(git, Path::new(&path)).await) });
    }
    let mut opened = Vec::new();
    while let Some(Ok(result)) = opening.join_next().await {
        opened.push(result);
    }
    opened.sort_by_key(|(at, _, _)| *at);
    let mut done = AddedRepositories { added: Vec::new(), failed: Vec::new() };
    for (_, path, result) in opened {
        match result {
            Ok(checkout) => done.added.push(remember(&repositories, &local, &checkout)?),
            Err(error) => done.failed.push(NotAdded { path, untrusted: error.problem == Problem::UntrustedFolder, message: error.message }),
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn make(root: &Path, path: &str) {
        std::fs::create_dir_all(root.join(path)).unwrap();
    }

    #[test]
    fn repositories_under_a_folder_are_found_without_their_insides_packages_or_worktrees() {
        let root = Folder(std::env::temp_dir().join(format!("fran-scan-{}", uuid::Uuid::new_v4())));
        let at = |path: &str| root.0.join(path);
        make(&root.0, "app/.git");
        make(&root.0, "app/vendor/lib/.git");
        make(&root.0, "app/web/node_modules/pkg/.git");
        make(&root.0, "clients/acme/site/.git");
        make(&root.0, "clients/acme/node_modules/left-pad/.git");
        make(&root.0, ".cache/tool/.git");
        make(&root.0, "app-fix");
        std::fs::write(at("app-fix/.git"), "gitdir: C:/code/app/.git/worktrees/app-fix\n").unwrap();
        make(&root.0, "lib");
        std::fs::write(at("lib/.git"), "gitdir: ../elsewhere/lib.git\n").unwrap();
        make(&root.0, "a/b/c/d/too-deep/.git");

        let (found, cut_short) = find_under(&root.0);
        let names: Vec<String> = found.iter().map(|path| path.strip_prefix(&root.0).unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(names, ["app", "clients/acme/site", "lib"]);
        assert!(!cut_short);
    }

    #[test]
    fn a_repository_picked_itself_is_the_one_found() {
        let root = Folder(std::env::temp_dir().join(format!("fran-scan-{}", uuid::Uuid::new_v4())));
        make(&root.0, ".git");
        make(&root.0, "sub/.git");
        assert_eq!(find_under(&root.0).0, [root.0.clone()]);
    }
}
