//! Copies of work that's thrown away, kept outside the repository so other tools never see them. A repository on an SSH
//! host has its copies on this computer too.

use std::io;

use crate::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult, Problem};
use crate::paths::{absolute, nul_list};
use crate::undo::Step;

const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MOST_BYTES: u64 = 500 * 1024 * 1024;
const FILES: &str = "files";
const LIST: &str = "paths";
/// Copies that were links, which are saved as the text of where they point.
const LINKS: &str = "links";
/// Marks a copy made only so an undone step can be done again. It holds what the step left, not anyone's work.
const FOR_REDO: &str = "redo";

/// One copy of discarded work, as the list of them shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptWork {
    pub name: String,
    /// Milliseconds since 1970.
    pub made: u64,
    pub files: Vec<KeptFile>,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptFile {
    pub path: String,
    /// False when the path wasn't on disk then, so restoring removes it.
    pub copied: bool,
}

/// One folder per repository.
pub struct Discarded {
    folder: PathBuf,
}

impl Discarded {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// Copies what's on disk at these paths before it's thrown away, and returns the copy's name. None when there was
    /// nothing on disk to copy. `Problem::TooLarge` when the copies would pass the limit, so the caller can ask before
    /// going on without them.
    pub async fn keep(&self, root: &Path, paths: Vec<Vec<u8>>) -> GitResult<Option<String>> {
        self.keep_as(root, paths, false).await
    }

    /// Like `keep`, for a copy that only lets an undone step be done again, so it's left out of `list`.
    pub async fn keep_for_redo(&self, root: &Path, paths: Vec<Vec<u8>>) -> GitResult<Option<String>> {
        self.keep_as(root, paths, true).await
    }

    async fn keep_as(&self, root: &Path, paths: Vec<Vec<u8>>, for_redo: bool) -> GitResult<Option<String>> {
        let folder = self.folder.clone();
        let root = root.to_path_buf();
        let kept = tokio::task::spawn_blocking(move || keep(&folder, &root, &paths, for_redo)).await;
        kept.map_err(|_| GitError::general("Copying the discarded files stopped unexpectedly"))?
    }

    /// The copies of discarded work there are, newest first.
    pub async fn list(&self) -> GitResult<Vec<KeptWork>> {
        let folder = self.folder.clone();
        let listed = tokio::task::spawn_blocking(move || list(&folder)).await;
        listed.map_err(|_| GitError::general("Reading the discarded work stopped unexpectedly"))
    }

    /// Puts a copy's files back where they were. A path the copy doesn't hold wasn't on disk then, so what's there now
    /// is removed.
    pub async fn restore(&self, name: Option<String>, root: &Path, paths: Vec<Vec<u8>>) -> GitResult<()> {
        let entry = match name {
            Some(name) => Some(self.entry(&name)?),
            None => None,
        };
        let root = root.to_path_buf();
        let restored = tokio::task::spawn_blocking(move || restore(entry.as_deref(), &root, &paths)).await;
        restored.map_err(|_| GitError::general("Restoring the discarded files stopped unexpectedly"))?
    }

    fn entry(&self, name: &str) -> GitResult<PathBuf> {
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(GitError::general("This copy of discarded work has a name Fran didn't give it"));
        }
        let entry = self.folder.join(name);
        if !fs::is_dir(&entry) {
            return Err(GitError::general("The copy of this discarded work is gone. Copies are kept for 30 days."));
        }
        Ok(entry)
    }

    /// The paths a copy was made of.
    fn paths_of(&self, name: &str) -> GitResult<Vec<Vec<u8>>> {
        Ok(split_list(&fs::read(self.entry(name)?.join(LIST))?))
    }
}

impl Checkout {
    /// Puts discarded work back on disk. What's there now is copied first and the returned step takes the restore
    /// back. Without `keep_current` it isn't copied, so there's no step. `Problem::TooLarge` when that copy would pass
    /// the limit, so the caller can ask before going on without it.
    pub async fn restore_discarded(self: &Arc<Self>, name: String, discarded: Arc<Discarded>, keep_current: bool) -> GitResult<Option<Step>> {
        let paths = discarded.paths_of(&name)?;
        if paths.is_empty() {
            return Err(GitError::general("This copy of discarded work holds no files"));
        }
        self.write(move |checkout| async move {
            let current = if keep_current { discarded.keep(checkout.root(), paths.clone()).await? } else { None };
            discarded.restore(Some(name), checkout.root(), paths.clone()).await?;
            let files = checkout.fingerprints(&paths);
            Ok(keep_current.then_some(Step::Discard { kept: current, index: None, staged: None, files, lines: false, restored: true, submodules: Vec::new(), conflicts: Vec::new() }))
        })
        .await
    }
}

fn split_list(list: &[u8]) -> Vec<Vec<u8>> {
    list.split(|byte| *byte == 0).filter(|path| !path.is_empty()).map(<[u8]>::to_vec).collect()
}

fn list(folder: &Path) -> Vec<KeptWork> {
    prune(folder, SystemTime::now());
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<KeptWork> = entries
        .into_iter()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let made = name.parse::<u64>().ok()?;
            let at = entry.path();
            if fs::exists(at.join(FOR_REDO)) {
                return None;
            }
            let paths = split_list(&fs::read(at.join(LIST)).ok()?);
            let files_at = at.join(FILES);
            let files = paths
                .iter()
                .map(|path| {
                    let path = path.strip_suffix(b"/").unwrap_or(path);
                    KeptFile { path: String::from_utf8_lossy(path).into_owned(), copied: fs::symlink_metadata(absolute(&files_at, path)).is_ok() }
                })
                .collect();
            Some(KeptWork { name, made, files, bytes: size_of(&files_at) })
        })
        .collect();
    found.sort_by(|a, b| b.made.cmp(&a.made));
    found
}

fn keep(folder: &Path, root: &Path, paths: &[Vec<u8>], for_redo: bool) -> GitResult<Option<String>> {
    let now = SystemTime::now();
    prune(folder, now);
    let sources: Vec<PathBuf> = paths.iter().map(|path| absolute(root, path.strip_suffix(b"/").unwrap_or(path))).collect();
    let adding: u64 = sources.iter().map(|source| size_of(source)).sum();
    if adding == 0 && !sources.iter().any(fs::exists) {
        return Ok(None);
    }
    if size_of(folder) + adding > MOST_BYTES {
        return Err(GitError::new(Problem::TooLarge, "Fran keeps up to 500 MB of discarded work and this would go over it"));
    }
    let mut stamp = now.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis());
    while fs::exists(folder.join(stamp.to_string())) {
        stamp += 1;
    }
    let name = stamp.to_string();
    let entry = folder.join(&name);
    let files = entry.join(FILES);
    fs::create_dir_all(&files)?;
    let mut links = Vec::new();
    for (path, source) in paths.iter().zip(&sources) {
        let path = path.strip_suffix(b"/").unwrap_or(path);
        copy(source, &absolute(&files, path), path, &mut links).map_err(|error| GitError::general(format!("{} couldn't be copied before discarding it: {error}", source.display())))?;
    }
    fs::write(entry.join(LIST), nul_list(paths.iter().map(Vec::as_slice)))?;
    fs::write(entry.join(LINKS), nul_list(links.iter().map(Vec::as_slice)))?;
    if for_redo {
        fs::write(entry.join(FOR_REDO), [])?;
    }
    Ok(Some(name))
}

fn copy(source: &Path, target: &Path, path: &[u8], links: &mut Vec<Vec<u8>>) -> io::Result<()> {
    let found = match fs::symlink_metadata(source) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if found.is_dir() {
        fs::create_dir_all(target)?;
        for item in fs::read_dir(source)? {
            let mut inner = path.to_vec();
            inner.push(b'/');
            inner.extend_from_slice(item.file_name().to_string_lossy().as_bytes());
            copy(&item.path(), &target.join(item.file_name()), &inner, links)?;
        }
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if found.is_symlink() {
        fs::write(target, fs::read_link(source)?.as_bytes())?;
        links.push(path.to_vec());
    } else {
        fs::copy(source, target)?;
    }
    Ok(())
}

fn restore(entry: Option<&Path>, root: &Path, paths: &[Vec<u8>]) -> GitResult<()> {
    let links: Vec<Vec<u8>> = entry.and_then(|entry| fs::read(entry.join(LINKS)).ok()).map(|list| split_list(&list)).unwrap_or_default();
    for path in paths {
        let path = path.strip_suffix(b"/").unwrap_or(path);
        let target = absolute(root, path);
        let failed = |error: io::Error| GitError::general(format!("{} couldn't be restored: {error}", target.display()));
        remove(&target).map_err(failed)?;
        let Some(copy) = entry.map(|entry| absolute(&entry.join(FILES), path)).filter(|copy| fs::symlink_metadata(copy).is_ok()) else {
            continue;
        };
        put_back(&copy, &target, path, &links).map_err(failed)?;
    }
    Ok(())
}

fn remove(target: &Path) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(target),
        Ok(_) => fs::remove_file(target),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn put_back(copy: &Path, target: &Path, path: &[u8], links: &[Vec<u8>]) -> io::Result<()> {
    if fs::metadata(copy)?.is_dir() {
        fs::create_dir_all(target)?;
        for item in fs::read_dir(copy)? {
            let mut inner = path.to_vec();
            inner.push(b'/');
            inner.extend_from_slice(item.file_name().to_string_lossy().as_bytes());
            put_back(&item.path(), &target.join(item.file_name()), &inner, links)?;
        }
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if links.iter().any(|link| link == path) {
        return fs::symlink(&fs::read_to_string(copy)?, target);
    }
    fs::copy(copy, target).map(drop)
}

fn size_of(path: &Path) -> u64 {
    let Ok(found) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !found.is_dir() {
        return found.len();
    }
    fs::read_dir(path).map(|items| items.iter().map(|item| size_of(&item.path())).sum()).unwrap_or(0)
}

fn prune(folder: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries {
        let made = entry.file_name().to_str().and_then(|name| name.parse::<u64>().ok()).map(|millis| UNIX_EPOCH + Duration::from_millis(millis));
        if made.is_some_and(|made| now.duration_since(made).is_ok_and(|age| age > KEPT_FOR)) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
