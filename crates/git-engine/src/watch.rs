//! Watches a checkout's files and its git folder, and hands out what changed in small batches.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use notify::event::ModifyKind;
use notify::{ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout_at};

use crate::paths::relative;

/// A batch ends once nothing changed for this long.
const QUIET: Duration = Duration::from_millis(30);
const LONGEST_BATCH: Duration = Duration::from_millis(400);
/// Past this many paths, one look at everything is cheaper.
const MOST_PATHS: usize = 20_000;
/// inotify has no recursive watch and a limit on how many there are, so on Linux each folder git can see is watched
/// on its own and ignored ones aren't.
pub const FOLDER_BY_FOLDER: bool = cfg!(target_os = "linux");
/// Folders in git's own folder that never change what's shown and can hold many folders.
const QUIET_GIT_FOLDERS: [&str; 4] = ["objects", "logs", "hooks", "lfs"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Paths inside the checkout.
    Files(BTreeSet<Vec<u8>>),
    /// The index, a ref or something else git keeps, or more files than were counted.
    Everything {
        /// Git's config or attributes are among it.
        settings: bool,
    },
}

pub struct FileWatcher {
    // Watching stops when it's dropped.
    watcher: RecommendedWatcher,
    events: mpsc::UnboundedReceiver<(Instant, Seen)>,
    root: PathBuf,
    git_dirs: Vec<PathBuf>,
    /// The checkout's folders watched one by one.
    folders: BTreeSet<PathBuf>,
    limited: bool,
}

enum Walk {
    Skip,
    /// Watched, but what's below it isn't.
    Only,
    Enter,
}

/// The folders from `from` down that `rule` lets in. Links aren't followed, as git doesn't.
fn walk(from: &Path, rule: impl Fn(&Path) -> Walk) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut waiting = vec![from.to_path_buf()];
    while let Some(dir) = waiting.pop() {
        let enter = match rule(&dir) {
            Walk::Skip => continue,
            Walk::Only => false,
            Walk::Enter => true,
        };
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        if enter {
            waiting.extend(entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()));
        }
        found.push(dir);
    }
    found
}

enum Seen {
    /// With whether a folder at this path matters. Its contents changing is reported on its own.
    File(Vec<u8>, bool),
    Git { settings: bool },
    Overflow,
}

struct Sorter {
    root: PathBuf,
    git_dirs: Vec<PathBuf>,
}

impl Sorter {
    fn sort(&self, event: &Event, seen: &mut impl FnMut(Seen)) {
        if event.need_rescan() {
            return seen(Seen::Overflow);
        }
        let folders_matter = match event.kind {
            EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(notify::event::MetadataKind::AccessTime)) => return,
            EventKind::Modify(ModifyKind::Name(_)) | EventKind::Create(_) | EventKind::Remove(_) => true,
            _ => false,
        };
        for path in &event.paths {
            if let Some(inside) = self.git_dirs.iter().find_map(|dir| relative(dir, path)) {
                if matters_in_git_dir(&inside) {
                    seen(Seen::Git { settings: matches!(&inside[..], b"config" | b"info/attributes" | b"info/exclude") });
                }
            } else if !self.git_dirs.contains(path)
                && let Some(path) = relative(&self.root, path)
            {
                seen(Seen::File(path, folders_matter));
            }
        }
    }
}

/// Of what git keeps, only these change what's shown.
fn matters_in_git_dir(path: &[u8]) -> bool {
    const FILES: [&[u8]; 10] =
        [b"index", b"HEAD", b"packed-refs", b"MERGE_HEAD", b"CHERRY_PICK_HEAD", b"REVERT_HEAD", b"BISECT_LOG", b"config", b"info/exclude", b"info/attributes"];
    const FOLDERS: [&[u8]; 5] = [b"refs/", b"reftable/", b"rebase-merge/", b"rebase-apply/", b"worktrees/"];
    if path.ends_with(b".lock") {
        return false;
    }
    if let Some(submodule) = path.strip_prefix(b"modules/") {
        return submodule.ends_with(b"/HEAD") || submodule.ends_with(b"/index");
    }
    FILES.contains(&path) || FOLDERS.iter().any(|folder| path.starts_with(folder))
}

impl FileWatcher {
    /// `git_dirs` are the checkout's own git folder and the one it shares with its other worktrees.
    pub fn start(root: &Path, git_dirs: &[&Path]) -> notify::Result<Self> {
        let (send, events) = mpsc::unbounded_channel();
        let sorter = Sorter { root: root.to_path_buf(), git_dirs: git_dirs.iter().map(|dir| dir.to_path_buf()).collect() };
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let mut seen = |seen| {
                let _ = send.send((Instant::now(), seen));
            };
            match event {
                Ok(event) => sorter.sort(&event, &mut seen),
                Err(_) => seen(Seen::Overflow),
            }
        })?;
        let mut limited = false;
        if FOLDER_BY_FOLDER {
            let mut git_folders: BTreeSet<PathBuf> = BTreeSet::new();
            for dir in git_dirs {
                let quiet = |folder: &Path| folder != *dir && folder.file_name().is_some_and(|name| QUIET_GIT_FOLDERS.iter().any(|quiet| name == *quiet));
                git_folders.extend(walk(dir, |folder| if quiet(folder) { Walk::Skip } else { Walk::Enter }));
            }
            for folder in git_folders {
                match watcher.watch(&folder, RecursiveMode::NonRecursive) {
                    Err(error) if matches!(error.kind, ErrorKind::MaxFilesWatch) => {
                        limited = true;
                        break;
                    }
                    _ => {}
                }
            }
        } else {
            watcher.watch(root, RecursiveMode::Recursive)?;
            let mut watched: Vec<&Path> = vec![root];
            for dir in git_dirs {
                if !watched.iter().any(|parent| dir.starts_with(parent)) {
                    watcher.watch(dir, RecursiveMode::Recursive)?;
                    watched.push(dir);
                }
            }
        }
        let git_dirs = git_dirs.iter().map(|dir| dir.to_path_buf()).collect();
        Ok(Self { watcher, events, root: root.to_path_buf(), git_dirs, folders: BTreeSet::new(), limited })
    }

    /// The system's limit on watches was reached, so changes to files don't show on their own any more.
    pub fn limited(&self) -> bool {
        self.limited
    }

    /// Folder by folder: watches these folders and the ones below them, leaving out `skipped`, the folders git ignores
    /// whole. Past the system's limit, no folder of the checkout is watched any more.
    pub async fn follow(&mut self, from: Vec<PathBuf>, skipped: BTreeSet<PathBuf>) {
        if !FOLDER_BY_FOLDER || self.limited {
            return;
        }
        let git_dirs = self.git_dirs.clone();
        let found = tokio::task::spawn_blocking(move || {
            let rule = |folder: &Path| {
                if skipped.contains(folder) || git_dirs.iter().any(|dir| dir == folder) {
                    Walk::Skip
                } else if folder.file_name().is_some_and(|name| name == ".git") {
                    // A repository inside this one: its index and HEAD say when it changed.
                    Walk::Only
                } else {
                    Walk::Enter
                }
            };
            from.iter().flat_map(|folder| walk(folder, rule)).collect::<Vec<_>>()
        });
        for folder in found.await.unwrap_or_default() {
            if self.folders.contains(&folder) {
                continue;
            }
            match self.watcher.watch(&folder, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    self.folders.insert(folder);
                }
                Err(error) if matches!(error.kind, ErrorKind::MaxFilesWatch) => {
                    for folder in std::mem::take(&mut self.folders) {
                        let _ = self.watcher.unwatch(&folder);
                    }
                    self.limited = true;
                    return;
                }
                Err(_) => {}
            }
        }
    }

    /// Folder by folder: stops watching the folders among these paths that are gone, and returns the ones that are
    /// new folders.
    pub fn new_folders(&mut self, paths: &BTreeSet<Vec<u8>>) -> Vec<PathBuf> {
        if !FOLDER_BY_FOLDER || self.limited {
            return Vec::new();
        }
        let mut new = Vec::new();
        for path in paths {
            let full = crate::paths::absolute(&self.root, path);
            if full.is_dir() {
                if !self.folders.contains(&full) {
                    new.push(full);
                }
            } else {
                let gone: Vec<PathBuf> = self.folders.range(full.clone()..).take_while(|folder| folder.starts_with(&full)).cloned().collect();
                for folder in gone {
                    let _ = self.watcher.unwatch(&folder);
                    self.folders.remove(&folder);
                }
            }
        }
        new
    }

    /// Folder by folder: after the ignore rules changed, `skipped` being the folders git now ignores whole.
    pub async fn follow_again(&mut self, skipped: BTreeSet<PathBuf>) {
        let now_skipped: Vec<PathBuf> = self.folders.iter().filter(|folder| folder.ancestors().any(|above| skipped.contains(above))).cloned().collect();
        for folder in now_skipped {
            let _ = self.watcher.unwatch(&folder);
            self.folders.remove(&folder);
        }
        self.follow(vec![self.root.clone()], skipped).await;
    }

    /// The next batch, and when the last of it happened. None once the watcher is gone.
    pub async fn next(&mut self, root: &Path) -> Option<(Change, Instant)> {
        loop {
            let first = self.events.recv().await?;
            let mut last = first.0;
            let latest = Instant::now() + LONGEST_BATCH;
            let mut files: BTreeMap<Vec<u8>, bool> = BTreeMap::new();
            let mut everything = false;
            let mut changed_settings = false;
            let mut next = Some(first);
            while let Some((at, seen)) = next {
                last = at;
                match seen {
                    Seen::File(path, folders_matter) => *files.entry(path).or_default() |= folders_matter,
                    Seen::Git { settings } => {
                        everything = true;
                        changed_settings |= settings;
                    }
                    Seen::Overflow => {
                        everything = true;
                        changed_settings = true;
                    }
                }
                let wait = (Instant::now() + QUIET).min(latest);
                next = timeout_at(wait, self.events.recv()).await.ok().flatten();
            }
            if everything || files.len() > MOST_PATHS {
                return Some((Change::Everything { settings: changed_settings }, last));
            }
            let paths: BTreeSet<Vec<u8>> = files.into_iter().filter(|(path, folders_matter)| *folders_matter || !crate::paths::absolute(root, path).is_dir()).map(|(path, _)| path).collect();
            if !paths.is_empty() {
                return Some((Change::Files(paths), last));
            }
        }
    }
}
