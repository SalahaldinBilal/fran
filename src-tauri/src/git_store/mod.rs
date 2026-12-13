//! Saved repositories. Where each one is on disk is kept apart, in `git_local.json`, since that differs per computer.

pub mod scan;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use git_engine::Checkout;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::error::{AppError, AppResult};
use crate::git::editors::CustomEditor;
use crate::git::terminals::CustomTerminal;
use crate::git::manager::GitManager;
use crate::json_store::JsonStore;

const FILE_VERSION: u32 = 1;

/// Without a login, so it can sync and be shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryRemote {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    /// As last seen in the checkout, so another computer can clone it. Origin first.
    #[serde(default)]
    pub remotes: Vec<RepositoryRemote>,
    /// Minutes between fetches nobody asked for, 0 for none. None follows the git setting.
    #[serde(default)]
    pub auto_fetch_minutes: Option<u32>,
    /// The forge account it signs in with. None takes the first one for its remote's host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// What git's connections go through. A saved host on an ssh remote's address logs in itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_through: Option<ConnectThrough>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConnectThrough {
    SshHost { id: String },
    Vpn { id: String },
}

const AUTO_FETCH_MINUTES: [u32; 4] = [0, 15, 30, 60];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RepositoryFile {
    pub version: u32,
    pub repositories: Vec<Repository>,
    pub group_order: Vec<String>,
}

impl Default for RepositoryFile {
    fn default() -> Self {
        Self { version: FILE_VERSION, repositories: Vec::new(), group_order: Vec::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitLocalFile {
    pub version: u32,
    /// Folder of each repository on this computer, by id.
    pub paths: HashMap<String, String>,
    pub last_opened: Option<String>,
    /// The editor picked in Settings. None opens the first one found.
    pub editor: Option<String>,
    pub custom_editors: Vec<CustomEditor>,
    /// Each repository's own editor, by repository id.
    pub repository_editors: HashMap<String, String>,
    /// Repositories whose slow status shouldn't offer git's speed-ups again.
    pub speedups_declined: Vec<String>,
    /// Folders open in the changes tree, every other one is closed. By repository id, or `<id>|<folder>` for a worktree
    /// or submodule.
    pub open_folders: HashMap<String, Vec<String>>,
    /// Tags deleted here that the remote still had, by `OpenRepo.place`, taken off it with the next push.
    pub tag_deletions: HashMap<String, Vec<String>>,
    /// Tags whose changes stay on this computer, never pushed or deleted on the remote, by `OpenRepo.place`.
    pub local_tags: HashMap<String, Vec<String>>,
    /// The terminal picked in Settings. None opens the first one found.
    pub terminal: Option<String>,
    pub custom_terminals: Vec<CustomTerminal>,
    /// Each repository's own terminal, by repository id.
    pub repository_terminals: HashMap<String, String>,
    /// Reviews being written, by `<OpenRepo.place>#<number>`, until they're submitted.
    pub review_drafts: HashMap<String, SavedReview>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedReview {
    pub body: String,
    pub comments: Vec<crate::forge::changes::LineComment>,
}

/// The key a checkout's open folders and checked files are kept under.
pub fn checkout_key(repository: &str, inside: Option<&str>) -> String {
    inside.map_or_else(|| repository.to_string(), |inside| format!("{repository}|{inside}"))
}

impl Default for GitLocalFile {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            paths: HashMap::new(),
            last_opened: None,
            editor: None,
            custom_editors: Vec::new(),
            repository_editors: HashMap::new(),
            speedups_declined: Vec::new(),
            open_folders: HashMap::new(),
            tag_deletions: HashMap::new(),
            local_tags: HashMap::new(),
            terminal: None,
            custom_terminals: Vec::new(),
            repository_terminals: HashMap::new(),
            review_drafts: HashMap::new(),
        }
    }
}

pub type RepositoryStore = JsonStore<RepositoryFile>;
pub type GitLocalStore = JsonStore<GitLocalFile>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryView {
    #[serde(flatten)]
    pub repository: Repository,
    /// None when it isn't on this computer.
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryList {
    pub repositories: Vec<RepositoryView>,
    pub last_opened: Option<String>,
}

/// Windows paths are compared without case, since `C:\Code` and `c:\code` are one folder there.
pub(crate) fn same_folder(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

pub fn path_of(local: &GitLocalStore, id: &str) -> AppResult<PathBuf> {
    let path = local.read(|file| file.paths.get(id).cloned())?;
    path.map(PathBuf::from).ok_or_else(|| AppError::not_found("This repository isn't on this computer"))
}

fn list(repositories: &RepositoryStore, local: &GitLocalStore) -> AppResult<RepositoryList> {
    let (paths, last_opened) = local.read(|file| (file.paths.clone(), file.last_opened.clone()))?;
    let repositories = repositories.read(|file| file.repositories.clone())?;
    let repositories = repositories.into_iter().map(|repository| RepositoryView { path: paths.get(&repository.id).cloned(), repository }).collect();
    Ok(RepositoryList { repositories, last_opened })
}

fn folder_name(root: &Path) -> String {
    root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| root.to_string_lossy().into_owned())
}

pub fn remotes_of(checkout: &Checkout) -> Vec<RepositoryRemote> {
    checkout.remotes().into_iter().map(|remote| RepositoryRemote { name: remote.name, url: git_engine::repository::without_login(&remote.url) }).collect()
}

/// Keeps a repository's remotes as the checkout has them, so another computer can clone it. Saves only on a change, and
/// nothing for the place of a submodule, which no saved repository has as its id.
pub fn note_remotes(repositories: &RepositoryStore, id: &str, checkout: &Checkout) -> AppResult<()> {
    let remotes = remotes_of(checkout);
    let changed = repositories.read(|file| file.repositories.iter().any(|repository| repository.id == id && repository.remotes != remotes))?;
    if !changed {
        return Ok(());
    }
    repositories.update(|file| {
        if let Some(repository) = file.repositories.iter_mut().find(|repository| repository.id == id) {
            repository.remotes = remotes;
        }
        Ok(())
    })
}

/// Saves the checkout, or returns the one already saved at its folder.
pub fn remember(repositories: &RepositoryStore, local: &GitLocalStore, checkout: &Checkout) -> AppResult<RepositoryView> {
    let root = checkout.root();
    let root_text = root.to_string_lossy().into_owned();
    let known = local.read(|file| file.paths.iter().find(|(_, path)| same_folder(path, &root_text)).map(|(id, _)| id.clone()))?;
    if let Some(id) = known
        && let Some(repository) = repositories.read(|file| file.repositories.iter().find(|repository| repository.id == id).cloned())?
    {
        note_remotes(repositories, &id, checkout)?;
        return Ok(RepositoryView { repository, path: Some(root_text) });
    }
    let repository = Repository {
        id: uuid::Uuid::new_v4().to_string(),
        name: folder_name(root),
        color: None,
        group: None,
        remotes: remotes_of(checkout),
        auto_fetch_minutes: None,
        account: None,
        connect_through: None,
    };
    let saved = repository.clone();
    repositories.update(move |file| {
        file.repositories.push(saved);
        Ok(())
    })?;
    let (id, path) = (repository.id.clone(), root_text.clone());
    local.update(move |file| {
        file.paths.insert(id, path);
        Ok(())
    })?;
    Ok(RepositoryView { repository, path: Some(root_text) })
}

/// The git Fran uses, or why there's none.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitProgram {
    pub version: Option<String>,
    pub path: Option<String>,
    pub problem: Option<String>,
}

#[tauri::command]
pub async fn git_program(manager: State<'_, Arc<GitManager>>) -> AppResult<GitProgram> {
    Ok(match manager.git().await {
        Ok(git) => GitProgram { version: Some(git.version().to_string()), path: Some(git.path().to_string_lossy().into_owned()), problem: None },
        Err(error) => GitProgram { version: None, path: None, problem: Some(error.message) },
    })
}

static REMOTES_FILLED: AtomicBool = AtomicBool::new(false);

/// Repositories saved before their remotes were kept get them from their config file, once per run. SSH hosts and
/// WSL are left for when they're opened, since reading them logs in or starts the distribution.
async fn fill_missing_remotes(repositories: &RepositoryStore, local: &GitLocalStore) -> AppResult<()> {
    if REMOTES_FILLED.swap(true, Ordering::Relaxed) {
        return Ok(());
    }
    let paths = local.read(|file| file.paths.clone())?;
    let missing: Vec<(String, PathBuf)> = repositories.read(|file| {
        file.repositories
            .iter()
            .filter(|repository| repository.remotes.is_empty())
            .filter_map(|repository| paths.get(&repository.id).map(|path| (repository.id.clone(), PathBuf::from(path))))
            .filter(|(_, path)| !git_engine::remote::is_remote(path) && !scan::in_wsl(path))
            .collect()
    })?;
    if missing.is_empty() {
        return Ok(());
    }
    let found: HashMap<String, Vec<RepositoryRemote>> = tauri::async_runtime::spawn_blocking(move || {
        missing.into_iter().map(|(id, path)| (id, scan::remotes_in(&path))).filter(|(_, remotes)| !remotes.is_empty()).collect()
    })
    .await
    .map_err(|error| AppError::general(error.to_string()))?;
    if found.is_empty() {
        return Ok(());
    }
    repositories.update(move |file| {
        for repository in file.repositories.iter_mut().filter(|repository| repository.remotes.is_empty()) {
            if let Some(remotes) = found.get(&repository.id) {
                repository.remotes = remotes.clone();
            }
        }
        Ok(())
    })
}

#[tauri::command]
pub async fn git_list_repositories(repositories: State<'_, Arc<RepositoryStore>>, local: State<'_, Arc<GitLocalStore>>) -> AppResult<RepositoryList> {
    fill_missing_remotes(&repositories, &local).await?;
    list(&repositories, &local)
}

/// `path` is the folder or anywhere inside it.
#[tauri::command]
pub async fn git_add_repository(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    path: String,
) -> AppResult<RepositoryView> {
    let checkout = Checkout::open(manager.git_for(Path::new(&path)).await?, Path::new(&path)).await?;
    remember(&repositories, &local, &checkout)
}

/// Makes a new repository in an empty or existing folder and saves it.
#[tauri::command]
pub async fn git_create_repository(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    path: String,
) -> AppResult<RepositoryView> {
    let folder = PathBuf::from(&path);
    let git = manager.git_for(&folder).await?;
    let made = folder.clone();
    let empty = git_engine::fs::off_thread(move || {
        git_engine::fs::create_dir_all(&made)?;
        Ok(git_engine::fs::read_dir(&made)?.is_empty())
    })
    .await
    .map_err(|error| AppError::general(format!("{path} couldn't be made: {error}")))?;
    if git_engine::fs::exists(folder.join(".git")) {
        return Err(AppError::general(format!("{path} already has a repository. Add it instead.")));
    }
    if !empty {
        return Err(AppError::general(format!("{path} already exists and has files in it. Pick another name.")));
    }
    git.command(&folder).args(["init", "--quiet"]).run().await?;
    let checkout = Checkout::open(git, &folder).await?;
    remember(&repositories, &local, &checkout)
}

#[tauri::command]
pub async fn git_rename_repository(repositories: State<'_, Arc<RepositoryStore>>, id: String, name: String) -> AppResult<()> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::general("A repository needs a name"));
    }
    repositories.update(move |file| {
        let repository = file.repositories.iter_mut().find(|repository| repository.id == id).ok_or_else(|| AppError::not_found("This repository is gone"))?;
        repository.name = name;
        Ok(())
    })
}

#[tauri::command]
pub async fn git_set_auto_fetch(repositories: State<'_, Arc<RepositoryStore>>, id: String, minutes: Option<u32>) -> AppResult<()> {
    if minutes.is_some_and(|minutes| !AUTO_FETCH_MINUTES.contains(&minutes)) {
        return Err(AppError::general("Auto fetch runs every 15, 30 or 60 minutes, or not at all"));
    }
    repositories.update(move |file| {
        let repository = file.repositories.iter_mut().find(|repository| repository.id == id).ok_or_else(|| AppError::not_found("This repository is gone"))?;
        repository.auto_fetch_minutes = minutes;
        Ok(())
    })
}

/// Everything this computer keeps about a repository that's gone.
pub fn forget_local(file: &mut GitLocalFile, id: &str) {
    file.paths.remove(id);
    let inside = format!("{id}|");
    for kept in [&mut file.open_folders, &mut file.tag_deletions, &mut file.local_tags] {
        kept.retain(|key, _| key != id && !key.starts_with(&inside));
    }
    file.repository_editors.remove(id);
    file.repository_terminals.remove(id);
    file.speedups_declined.retain(|declined| declined != id);
    if file.last_opened.as_deref() == Some(id) {
        file.last_opened = None;
    }
}

/// Moves what this computer keeps about one repository to another id, where the other has nothing of its own.
pub fn move_local(file: &mut GitLocalFile, from: &str, to: &str) {
    fn moved<T>(map: &mut HashMap<String, T>, from: &str, to: &str) {
        if let Some(value) = map.remove(from) {
            map.entry(to.to_string()).or_insert(value);
        }
    }
    moved(&mut file.paths, from, to);
    moved(&mut file.repository_editors, from, to);
    moved(&mut file.repository_terminals, from, to);
    let inside = format!("{from}|");
    for map in [&mut file.open_folders, &mut file.tag_deletions, &mut file.local_tags] {
        let kept: Vec<String> = map.keys().filter(|key| *key == from || key.starts_with(&inside)).cloned().collect();
        for key in kept {
            let renamed = format!("{to}{}", &key[from.len()..]);
            moved(map, &key, &renamed);
        }
    }
    for declined in file.speedups_declined.iter_mut().filter(|declined| *declined == from) {
        *declined = to.to_string();
    }
    if file.last_opened.as_deref() == Some(from) {
        file.last_opened = Some(to.to_string());
    }
    forget_local(file, from);
}

/// A remote address without its transport, login, port and `.git`, so `git@github.com:a/b.git` and
/// `https://github.com/a/b` read the same.
pub fn plain_remote(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.to_string(),
        // `user@host:path`, as long as it isn't a Windows path like `C:\repo`.
        None => {
            let (host, path) = url.split_once(':')?;
            if host.len() <= 1 || host.contains(['/', '\\']) {
                return None;
            }
            format!("{host}/{path}")
        }
    };
    let (host, path) = rest.split_once('/')?;
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| format!("{}/{}", host.to_lowercase(), path.to_lowercase()))
}

/// Whether a checkout is a clone of the saved repository: one of its remotes is one the repository has, or the
/// repository has none to compare with.
fn same_repository(saved: &[RepositoryRemote], checkout: &Checkout) -> bool {
    let wanted: Vec<String> = saved.iter().filter_map(|remote| plain_remote(&remote.url)).collect();
    wanted.is_empty() || checkout.remotes().iter().filter_map(|remote| plain_remote(&remote.url)).any(|found| wanted.contains(&found))
}

/// Makes a checkout the folder of a saved repository that isn't on this computer.
pub fn place(repositories: &RepositoryStore, local: &GitLocalStore, id: &str, checkout: &Checkout) -> AppResult<RepositoryView> {
    let repository = repositories.read(|file| file.repositories.iter().find(|repository| repository.id == id).cloned())?;
    let repository = repository.ok_or_else(|| AppError::not_found("This repository is gone"))?;
    if !same_repository(&repository.remotes, checkout) {
        let address = repository.remotes.first().map(|remote| remote.url.as_str()).unwrap_or_default();
        return Err(AppError::general(format!("That folder isn't a clone of {address}")));
    }
    let root = checkout.root().to_string_lossy().into_owned();
    let taken = local.read(|file| file.paths.iter().find(|(other, path)| *other != id && same_folder(path, &root)).map(|(other, _)| other.clone()))?;
    if let Some(other) = taken {
        let name = repositories.read(|file| file.repositories.iter().find(|repository| repository.id == other).map(|repository| repository.name.clone()))?;
        return Err(AppError::general(format!("That folder is already {}", name.unwrap_or_else(|| "another repository".to_string()))));
    }
    let (key, path) = (id.to_string(), root.clone());
    local.update(move |file| {
        file.paths.insert(key, path);
        Ok(())
    })?;
    note_remotes(repositories, id, checkout)?;
    let repository = repositories.read(|file| file.repositories.iter().find(|repository| repository.id == id).cloned())?.unwrap_or(repository);
    Ok(RepositoryView { repository, path: Some(root) })
}

/// For a repository that came from another computer: a clone of it that's already somewhere on this one.
#[tauri::command]
pub async fn git_locate_repository(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    id: String,
    path: String,
) -> AppResult<RepositoryView> {
    let checkout = Checkout::open(manager.git_for(Path::new(&path)).await?, Path::new(&path)).await?;
    place(&repositories, &local, &id, &checkout)
}

/// None takes it out of its group.
#[tauri::command]
pub async fn git_set_repository_group(manager: State<'_, Arc<GitManager>>, repositories: State<'_, Arc<RepositoryStore>>, ids: Vec<String>, group: Option<String>) -> AppResult<()> {
    let group = group.map(|group| group.trim().to_string()).filter(|group| !group.is_empty());
    // A group can come with a signing key.
    let applied = repositories.update(move |file| {
        for repository in file.repositories.iter_mut().filter(|repository| ids.contains(&repository.id)) {
            repository.group = group.clone();
        }
        if let Some(group) = &group
            && !file.group_order.contains(group)
        {
            file.group_order.push(group.clone());
        }
        let used: Vec<String> = file.repositories.iter().filter_map(|repository| repository.group.clone()).collect();
        file.group_order.retain(|group| used.contains(group));
        Ok(())
    });
    manager.apply_authors().await;
    applied
}

/// Moves the folder to the Recycle Bin or Trash, or deletes it for good on an SSH host or in WSL, which have none.
/// Refuses a folder that isn't a repository's own, so a wrong path never takes anything else with it.
async fn delete_repository_folder(manager: &GitManager, folder: PathBuf) -> AppResult<()> {
    if !git_engine::fs::exists(folder.join(".git")) {
        return Err(AppError::general(format!("{} isn't a repository's folder, so it wasn't deleted", folder.display())));
    }
    manager.release_folder(&folder).await;
    let shown = folder.display().to_string();
    let deleted = if git_engine::remote::is_remote(&folder) || scan::in_wsl(&folder) {
        git_engine::fs::off_thread(move || git_engine::fs::remove_dir_all(folder)).await.map_err(|error| error.to_string())
    } else {
        tauri::async_runtime::spawn_blocking(move || trash::delete(&folder).map_err(|error| error.to_string())).await.map_err(|error| error.to_string()).and_then(|done| done)
    };
    deleted.map_err(|error| AppError::general(format!("{shown} couldn't be deleted: {error}")))
}

/// Forgets it, and with `delete_folder` deletes its folder first. Nothing is forgotten when that fails.
#[tauri::command]
pub async fn git_remove_repository(
    manager: State<'_, Arc<GitManager>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    id: String,
    delete_folder: bool,
) -> AppResult<()> {
    if delete_folder {
        delete_repository_folder(&manager, path_of(&local, &id)?).await?;
    }
    let removing = id.clone();
    repositories.update(move |file| {
        file.repositories.retain(|repository| repository.id != removing);
        Ok(())
    })?;
    local.update(move |file| {
        forget_local(file, &id);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::plain_remote;

    #[test]
    fn one_repository_reads_the_same_over_any_transport() {
        let same = ["git@github.com:Fran/App.git", "https://github.com/fran/app", "https://user@github.com/fran/app.git/", "ssh://git@github.com:22/fran/app.git"];
        for url in same {
            assert_eq!(plain_remote(url).as_deref(), Some("github.com/fran/app"), "{url}");
        }
        assert_ne!(plain_remote("https://gitlab.com/fran/app"), plain_remote("https://github.com/fran/app"));
        assert_eq!(plain_remote("C:\\code\\app"), None);
        assert_eq!(plain_remote("/srv/git/app.git"), None);
    }
}
