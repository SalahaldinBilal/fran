//! One working folder of a repository: the main one, a worktree or a submodule.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::{Mutex, MutexGuard, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};

use crate::attributes::Attributes;
use crate::config::Config;
use crate::diff::convert::Converters;
use crate::error::{GitError, GitResult, Problem};
use crate::helper::Signing;
use crate::ignored::IgnoredFolders;
use crate::paths::{absolute, to_os};
use crate::program::Git;
use crate::reads::{GitProgramReads, GitReads};
use crate::run::GitCommand;
use crate::status::{Kind, Snapshot};
use crate::watch::{Change, FOLDER_BY_FOLDER, FileWatcher};

/// Above this many paths a look at everything is cheaper. The byte limit is what a Windows command line takes.
const MOST_PATHS: usize = 200;
const MOST_PATH_BYTES: usize = 20_000;
const ASKED_AHEAD: usize = 20;
/// An untracked folder with more files than this is one row.
const FOLD_PAST: usize = 10_000;
const STATUS_LIMIT: usize = 128 * 1024 * 1024;
/// A Windows command line holds about 32,000 characters.
const FOLDERS_AT_ONCE: usize = 50;
/// After a failed read, doubled with each one that fails again.
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LONGEST_RETRY: Duration = Duration::from_secs(30);

pub struct Checkout {
    git: Arc<Git>,
    root: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    config: RwLock<Arc<Config>>,
    attributes: Attributes,
    reads: GitProgramReads,
    converters: Converters,
    ignored: Mutex<IgnoredFolders>,
    same_content: Mutex<crate::same_content::Compared>,
    refreshing: Mutex<()>,
    writing: Mutex<()>,
    switches: watch::Sender<Switches>,
    /// Why the list couldn't be read, until a whole look at everything works again.
    unread: watch::Sender<Option<GitError>>,
    snapshot: watch::Sender<Arc<Snapshot>>,
    edits: watch::Sender<u64>,
    /// How long git took for the last whole status, in milliseconds.
    status_millis: std::sync::atomic::AtomicU64,
    /// `rerere`
    remember_resolutions: std::sync::atomic::AtomicBool,
    /// From an author profile, over git's config.
    author: std::sync::RwLock<Option<(String, String)>>,
    /// From an author profile with a signing key.
    signing: std::sync::RwLock<Option<Signing>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Switches {
    running: bool,
    /// The last one's own refresh starts after this, so it finds everything that changed before.
    ended: Option<Instant>,
}

/// Git is writing another commit's files. No list is read or published until it's dropped.
pub(crate) struct Switching<'a>(&'a Checkout);

impl Drop for Switching<'_> {
    fn drop(&mut self) {
        self.0.attributes.forget();
        self.0.switches.send_replace(Switches { running: false, ended: Some(Instant::now()) });
    }
}

/// Keeps the snapshot current until it's dropped.
pub struct Watching {
    task: JoinHandle<()>,
    limited: watch::Receiver<bool>,
    polled: bool,
}

impl Watching {
    /// True once the system's limit on watched folders was reached (Linux). Changes to files then only show after a
    /// refresh, changes git makes still show.
    pub fn limited(&self) -> watch::Receiver<bool> {
        self.limited.clone()
    }

    /// The folder sends no change events at all (a WSL folder), so nothing shows until it's refreshed.
    pub fn polled(&self) -> bool {
        self.polled
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn is_ignore_file(path: &[u8]) -> bool {
    path == b".gitignore" || path.ends_with(b"/.gitignore")
}

async fn read_config(git: &Arc<Git>, dir: &Path) -> GitResult<Config> {
    Ok(Config::parse(&git.command(dir).args(["config", "--list", "-z"]).background().run().await?.stdout))
}

impl Checkout {
    /// `path` is the folder itself or anywhere below it.
    pub async fn open(git: Arc<Git>, path: &Path) -> GitResult<Arc<Self>> {
        let found = git.command(path).args(["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"]).background().text();
        let (found, config) = tokio::join!(found, read_config(&git, path));
        let (found, config) = (found?, config?);
        let mut lines = found.lines().map(|line| git.host().outside(line));
        let (Some(root), Some(git_dir), Some(common_dir)) = (lines.next(), lines.next(), lines.next()) else {
            return Err(GitError::new(Problem::NotARepository, format!("{} isn't a git checkout", path.display())));
        };
        Ok(Arc::new(Self {
            reads: GitProgramReads::new(git.clone(), root.clone()),
            converters: Converters::default(),
            ignored: Mutex::new(IgnoredFolders::new(git.clone(), root.clone())),
            config: RwLock::new(Arc::new(config)),
            attributes: Attributes::new(git.clone(), root.clone()),
            git,
            root,
            git_dir,
            common_dir,
            same_content: Mutex::default(),
            refreshing: Mutex::new(()),
            writing: Mutex::new(()),
            switches: watch::Sender::new(Switches::default()),
            unread: watch::Sender::new(None),
            status_millis: std::sync::atomic::AtomicU64::new(0),
            remember_resolutions: std::sync::atomic::AtomicBool::new(false),
            author: std::sync::RwLock::new(None),
            signing: std::sync::RwLock::new(None),
            snapshot: watch::Sender::new(Arc::new(Snapshot::default())),
            edits: watch::Sender::new(0),
        }))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    pub fn git(&self) -> &Arc<Git> {
        &self.git
    }

    pub fn reads(&self) -> &dyn GitReads {
        &self.reads
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshot.borrow().clone()
    }

    /// Gets every new snapshot.
    pub fn snapshots(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshot.subscribe()
    }

    /// Goes up whenever something may have changed, also when the list of changed files stays the same. An open diff is then out of date.
    pub fn edits(&self) -> watch::Receiver<u64> {
        self.edits.subscribe()
    }

    pub fn command(&self) -> GitCommand {
        let mut command = self.git.command(&self.root);
        // On in Git for Windows' own config. Without that config a status takes about ten times as long.
        if cfg!(windows) {
            command = command.config("core.fscache", "true");
        }
        if let Some((name, email)) = self.author.read().ok().and_then(|author| author.clone()) {
            command = command.config("user.name", name).config("user.email", email);
        }
        if let Some(signing) = self.signing.read().ok().and_then(|signing| signing.clone()) {
            command = command.signed_by(signing);
        }
        // True turns on git's own file monitor. Anything else set there is a program, which a read never starts.
        if self.config().bool("core.fsmonitor") == Some(true) { command } else { command.config("core.fsmonitor", "false") }
    }

    /// Name and email every commit, merge, stash and tag made here uses, over git's config. None goes back to the config.
    pub fn commit_as(&self, author: Option<(String, String)>) {
        if let Ok(mut current) = self.author.write() {
            *current = author;
        }
    }

    /// Every commit and signed tag made here is signed this way, over git's config. None goes back to the config.
    pub fn sign_with(&self, signing: Option<Signing>) {
        if let Ok(mut current) = self.signing.write() {
            *current = signing;
        }
    }

    /// How long git took for the last whole status.
    pub fn status_millis(&self) -> u64 {
        self.status_millis.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_remember_resolutions(&self, on: bool) {
        self.remember_resolutions.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn remembers_resolutions(&self) -> bool {
        self.remember_resolutions.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn config(&self) -> Arc<Config> {
        self.config.read().map(|config| config.clone()).unwrap_or_default()
    }

    pub(crate) fn converters(&self) -> &Converters {
        &self.converters
    }

    pub(crate) fn same_content(&self) -> &Mutex<crate::same_content::Compared> {
        &self.same_content
    }

    pub(crate) fn attributes(&self) -> &Attributes {
        &self.attributes
    }

    pub async fn reload_config(&self) -> GitResult<()> {
        let fresh = read_config(&self.git, &self.root).await?;
        if *self.config() != fresh {
            if let Ok(mut config) = self.config.write() {
                *config = Arc::new(fresh);
            }
            self.attributes.forget();
        }
        Ok(())
    }

    /// Ends the git processes kept open in the folder and keeps none from then on, so Windows lets the folder be moved
    /// or deleted. Work still running on the checkout finishes, with processes that end when it's done.
    pub async fn close(&self) {
        tokio::join!(self.reads.close(), self.attributes.close(), self.converters.close());
    }

    /// Held while something changes the repository, so Fran never runs two such commands at once here.
    pub async fn write_turn(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().await
    }

    /// Runs a change in a task of its own, so a caller that stops waiting never stops git while it holds `index.lock`.
    /// The list is read again after it, also when it failed half way. When only that read fails, the change still counts
    /// as done, and `watch` says so and reads again.
    pub async fn write<T, F>(self: &Arc<Self>, work: impl FnOnce(Arc<Self>) -> F + Send + 'static) -> GitResult<T>
    where
        T: Send + 'static,
        F: Future<Output = GitResult<T>> + Send + 'static,
    {
        let checkout = self.clone();
        let task = tokio::spawn(async move {
            let result = {
                let _turn = checkout.write_turn().await;
                checkout.settle_same_content().await;
                work(checkout.clone()).await
            };
            let _ = checkout.refresh().await;
            result
        });
        task.await.map_err(|_| GitError::general("A change to the repository stopped unexpectedly"))?
    }

    /// Hold it in a `write` while git switches to another commit. The `write`'s own refresh then reads the result once.
    pub(crate) fn switching(&self) -> Switching<'_> {
        self.switches.send_modify(|switches| switches.running = true);
        Switching(self)
    }

    fn status(&self, folded: bool) -> GitCommand {
        let untracked = if folded { "--untracked-files=normal" } else { "--untracked-files=all" };
        self.command().args(["status", "--porcelain=v2", "-z", untracked]).limit(STATUS_LIMIT).background()
    }

    /// Waits for a switch that's running.
    pub async fn refresh(&self) -> GitResult<Arc<Snapshot>> {
        let _ = self.switches.subscribe().wait_for(|switches| !switches.running).await;
        let _turn = self.refreshing.lock().await;
        self.refresh_everything().await.inspect_err(|error| self.missed(error))
    }

    /// What changed isn't in the list, so only a whole look finds it now.
    fn missed(&self, error: &GitError) {
        self.unread.send_replace(Some(error.clone()));
    }

    async fn refresh_everything(&self) -> GitResult<Arc<Snapshot>> {
        let whole = |folded| self.status(folded).args(["--branch", "--show-stash"]);
        let started = std::time::Instant::now();
        let listed = match whole(false).run().await {
            Ok(output) => Some(Snapshot::parse(&output.stdout)?),
            Err(error) if error.problem == Problem::TooLarge => None,
            Err(error) => return Err(error),
        };
        let snapshot = match listed {
            Some(snapshot) if snapshot.entries().filter(|entry| entry.kind == Kind::Untracked).count() <= FOLD_PAST => snapshot,
            Some(snapshot) => snapshot.folding(&Snapshot::parse(&whole(true).run().await?.stdout)?, FOLD_PAST),
            // More than Fran reads: every untracked folder is one row.
            None => {
                let mut snapshot = Snapshot::parse(&whole(true).run().await?.stdout)?;
                snapshot.folded = true;
                snapshot
            }
        };
        self.status_millis.store(started.elapsed().as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
        let mut snapshot = self.without_same_content(snapshot).await;
        snapshot.branch.operation = crate::operation::read(&self.git_dir, snapshot.branch.name.as_deref());
        self.unread.send_if_modified(|unread| unread.take().is_some());
        Ok(self.publish(snapshot))
    }

    /// After these paths changed on disk. Ignored ones cost almost nothing.
    pub async fn refresh_paths(&self, paths: BTreeSet<Vec<u8>>) -> GitResult<Arc<Snapshot>> {
        let _turn = self.refreshing.lock().await;
        self.read_paths(paths).await.inspect_err(|error| self.missed(error))
    }

    async fn read_paths(&self, paths: BTreeSet<Vec<u8>>) -> GitResult<Arc<Snapshot>> {
        let mut ignored = self.ignored.lock().await;
        if self.unread.borrow().is_some() || paths.iter().any(|path| is_ignore_file(path) || path == b".gitattributes" || path.ends_with(b"/.gitattributes")) {
            ignored.forget();
            self.attributes.forget();
            return self.refresh_everything().await;
        }
        let paths = self.owners(paths);
        let current = self.snapshot();
        // A few files saved in a folder not seen before: asked about right away, instead of after learning about the folder.
        let ahead = if paths.len() <= ASKED_AHEAD && !ignored.knows(&paths) { Some(current.to_ask(&paths)) } else { None };
        let (visible, fresh) = match &ahead {
            Some(asked) => tokio::join!(ignored.visible(paths), self.status_of(asked, &current)),
            None => (ignored.visible(paths).await, Ok(Snapshot::default())),
        };
        let visible = visible?;
        if visible.is_empty() {
            return Ok(current);
        }
        let (asked, fresh) = match ahead {
            Some(asked) => (asked, fresh?),
            None => {
                let asked = current.to_ask(&visible);
                if asked.len() > MOST_PATHS || asked.iter().map(|path| path.len() + 3).sum::<usize>() > MOST_PATH_BYTES {
                    return self.refresh_everything().await;
                }
                let fresh = self.status_of(&asked, &current).await?;
                (asked, fresh)
            }
        };
        Ok(self.publish(current.replacing(&asked, &self.without_same_content(fresh).await)))
    }

    /// A folder that's one row in `current` is asked about as one row again.
    async fn status_of(&self, paths: &BTreeSet<Vec<u8>>, current: &Snapshot) -> GitResult<Snapshot> {
        let ask = |folded: bool, paths: &BTreeSet<Vec<u8>>| {
            let command = self.status(folded).env("GIT_LITERAL_PATHSPECS", "1").arg("--").args(paths.iter().map(|path| to_os(path)));
            async move { Snapshot::parse(&command.run().await?.stdout) }
        };
        let (folders, files): (BTreeSet<Vec<u8>>, BTreeSet<Vec<u8>>) = paths.iter().cloned().partition(|path| current.lists_as_folder(path));
        match (folders.is_empty(), files.is_empty()) {
            (true, _) => ask(false, &files).await,
            (false, true) => ask(true, &folders).await,
            (false, false) => {
                let (listed, folded) = tokio::try_join!(ask(false, &files), ask(true, &folders))?;
                Ok(listed.replacing(&folders, &folded))
            }
        }
    }

    /// Git reports a repository inside this one, like a submodule, as one path, so that's what to ask about.
    fn owners(&self, paths: BTreeSet<Vec<u8>>) -> BTreeSet<Vec<u8>> {
        let mut repositories: BTreeMap<Vec<u8>, bool> = BTreeMap::new();
        let mut owner = |path: Vec<u8>| {
            let ends = path.iter().enumerate().filter(|(_, byte)| **byte == b'/').map(|(end, _)| end);
            for end in ends {
                let folder = &path[..end];
                let holds_git = || crate::fs::exists(absolute(&self.root, folder).join(".git"));
                if *repositories.entry(folder.to_vec()).or_insert_with(holds_git) {
                    return folder.to_vec();
                }
            }
            path
        };
        paths.into_iter().map(&mut owner).collect()
    }

    fn publish(&self, snapshot: Snapshot) -> Arc<Snapshot> {
        let current = self.snapshot();
        // A read that was going when a switch began may have seen half of it.
        if self.switches.borrow().running {
            return current;
        }
        self.edits.send_modify(|count| *count += 1);
        if current.same_as(&snapshot) {
            return current;
        }
        let snapshot = Arc::new(snapshot);
        self.snapshot.send_replace(snapshot.clone());
        snapshot
    }

    /// Shows what was there the last time, until the first refresh is done.
    pub fn show_saved(&self, saved: &[u8]) -> GitResult<()> {
        self.publish(Snapshot::parse(saved)?);
        Ok(())
    }

    /// The folders git ignores whole, below `within` or anywhere. Below them nothing is watched folder by folder.
    async fn ignored_folders(&self, within: &[PathBuf]) -> GitResult<BTreeSet<PathBuf>> {
        let mut found = BTreeSet::new();
        let pathspecs: Vec<Vec<u8>> = within.iter().filter_map(|folder| crate::paths::relative(&self.root, folder)).collect();
        if !within.is_empty() && pathspecs.is_empty() {
            return Ok(found);
        }
        let groups: Vec<&[Vec<u8>]> = if pathspecs.is_empty() { vec![&[]] } else { pathspecs.chunks(FOLDERS_AT_ONCE).collect() };
        for group in groups {
            let command = self.command().args(["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory", "--"]).args(group.iter().map(|path| to_os(path)));
            let output = command.env("GIT_LITERAL_PATHSPECS", "1").background().run().await?;
            let folders = output.stdout.split(|byte| *byte == 0).filter_map(|path| path.strip_suffix(b"/"));
            found.extend(folders.map(|folder| absolute(&self.root, folder)));
        }
        Ok(found)
    }

    /// Follows changes on disk. `failed` gets what went wrong in a refresh, and None once one works again.
    pub async fn watch(self: &Arc<Self>, failed: impl Fn(Option<GitError>) + Send + 'static) -> GitResult<Watching> {
        if self.git.host().sends_no_events() {
            let (_, limited) = watch::channel(true);
            return Ok(Watching { task: tokio::spawn(async {}), limited, polled: true });
        }
        let mut watcher = FileWatcher::start(&self.root, &[&self.git_dir, &self.common_dir]).map_err(|error| GitError::general(format!("This folder can't be watched for changes: {error}")))?;
        if FOLDER_BY_FOLDER {
            watcher.follow(vec![self.root.clone()], self.ignored_folders(&[]).await?).await;
        }
        let (limits, limited) = watch::channel(watcher.limited());
        let checkout = self.clone();
        let following = async move {
            while let Some((change, last)) = watcher.next(&checkout.root).await {
                let mut unseen = false;
                if FOLDER_BY_FOLDER {
                    unseen = checkout.follow_changes(&mut watcher, &change).await;
                    limits.send_if_modified(|limited| std::mem::replace(limited, watcher.limited()) != *limited);
                }
                let switches = *checkout.switches.borrow();
                // A switch's own refresh finds these, except in a folder that was only watched once it had begun.
                let covered = switches.running || (!unseen && switches.ended.is_some_and(|ended| last < ended));
                match change {
                    Change::Files(paths) if !covered => {
                        let _ = checkout.refresh_paths(paths).await;
                    }
                    change => {
                        checkout.ignored.lock().await.forget();
                        let reloaded = if change == (Change::Everything { settings: true }) { checkout.reload_settings().await } else { Ok(()) };
                        if !covered {
                            let _ = checkout.refresh().await;
                        }
                        if let Err(error) = reloaded {
                            checkout.missed(&error);
                        }
                    }
                }
            }
        };
        let checkout = self.clone();
        let task = tokio::spawn(async move {
            tokio::join!(following, checkout.retry_reads(failed));
        });
        Ok(Watching { task, limited, polled: false })
    }

    async fn reload_settings(&self) -> GitResult<()> {
        self.attributes.forget();
        self.reload_config().await
    }

    /// Says when the list can't be read, and reads it again until it can, since nothing else may happen on disk.
    async fn retry_reads(&self, failed: impl Fn(Option<GitError>)) {
        let mut unread = self.unread.subscribe();
        while unread.wait_for(Option::is_some).await.is_ok() {
            let mut wait = FIRST_RETRY;
            loop {
                let Some(error) = self.unread.borrow().clone() else { break };
                failed(Some(error));
                if timeout(wait, unread.wait_for(Option::is_none)).await.is_err() {
                    let reloaded = self.reload_settings().await;
                    let _ = self.refresh().await;
                    if let Err(error) = reloaded {
                        self.missed(&error);
                    }
                    wait = (wait * 2).min(LONGEST_RETRY);
                }
            }
            failed(None);
        }
    }

    /// Folder by folder: new folders get watched unless ignored, and new ignore rules change which are. Says whether
    /// there may be folders that weren't watched until now.
    async fn follow_changes(&self, watcher: &mut FileWatcher, change: &Change) -> bool {
        let mut unseen = false;
        let rules_changed = match change {
            Change::Files(paths) => {
                let new = watcher.new_folders(paths);
                unseen = !new.is_empty();
                if unseen
                    && let Ok(skipped) = self.ignored_folders(&new).await
                {
                    watcher.follow(new, skipped).await;
                }
                paths.iter().any(|path| is_ignore_file(path))
            }
            Change::Everything { settings } => *settings,
        };
        if rules_changed && let Ok(skipped) = self.ignored_folders(&[]).await {
            watcher.follow_again(skipped).await;
        }
        unseen || rules_changed
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::TestRepo;

    async fn open(repo: &TestRepo) -> Arc<Checkout> {
        Checkout::open(repo.program(), repo.dir()).await.unwrap()
    }

    fn list(snapshot: &Snapshot) -> Vec<String> {
        let row = |entry: crate::status::Entry<'_>| format!("{}{} {}", entry.staged as char, entry.unstaged as char, String::from_utf8_lossy(entry.path));
        snapshot.entries().map(row).collect()
    }

    /// Whatever a partial refresh ends with has to be what a whole one finds.
    async fn changed(checkout: &Checkout, paths: &[&str]) -> Vec<String> {
        let paths = paths.iter().map(|path| path.as_bytes().to_vec()).collect();
        let partial = list(&*checkout.refresh_paths(paths).await.unwrap());
        assert_eq!(partial, list(&*checkout.refresh().await.unwrap()));
        partial
    }

    #[tokio::test]
    async fn a_partial_refresh_finds_what_a_whole_one_would() {
        let repo = TestRepo::new().await;
        for path in ["a.txt", "dir/b.txt", "dir/c.txt", "dir2/d.txt", "moved.txt", "[odd].txt"] {
            repo.write(path, &format!("{path}\nsome lines\nso a rename\nis recognised\n"));
        }
        repo.write(".gitignore", "*.log\n");
        repo.commit_all("first").await;
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();

        repo.write("a.txt", "changed");
        repo.write("[odd].txt", "changed");
        assert_eq!(changed(&checkout, &["a.txt", "[odd].txt"]).await, [".M [odd].txt", ".M a.txt"]);

        repo.git(&["checkout", "--quiet", "--", "a.txt", "[[]odd].txt"]).await;
        assert!(changed(&checkout, &["a.txt", "[odd].txt"]).await.is_empty());

        // A folder that goes away, and one that looks like it by name but didn't change.
        std::fs::remove_dir_all(repo.dir().join("dir")).unwrap();
        assert_eq!(changed(&checkout, &["dir"]).await, [".D dir/b.txt", ".D dir/c.txt"]);
        repo.write("dir/new/e.txt", "x");
        repo.write("dir/new/x.log", "x");
        assert_eq!(changed(&checkout, &["dir/new", "dir/new/x.log"]).await, [".D dir/b.txt", ".D dir/c.txt", ".? dir/new/e.txt"]);

        // A rename is staged, then the new file is edited.
        repo.git(&["checkout", "--quiet", "--", "dir"]).await;
        repo.remove("dir/new/e.txt");
        repo.git(&["mv", "moved.txt", "dir2/renamed.txt"]).await;
        checkout.refresh().await.unwrap();
        repo.write("dir2/renamed.txt", "moved.txt\nsome lines\nso a rename\nis recognised\nand more\n");
        assert_eq!(changed(&checkout, &["dir2/renamed.txt"]).await, ["RM dir2/renamed.txt"]);

        repo.write(".gitignore", "");
        assert_eq!(changed(&checkout, &[".gitignore"]).await, [".M .gitignore", ".? dir/new/x.log", "RM dir2/renamed.txt"]);
    }

    /// A build writes its files with other line endings than git checked them out with.
    #[tokio::test]
    async fn a_file_whose_line_endings_only_changed_on_disk_isnt_listed_and_doesnt_stop_a_branch_switch() {
        let repo = TestRepo::new().await;
        repo.git(&["config", "core.autocrlf", "true"]).await;
        repo.write("dist/worker.js", "one\r\ntwo\r\n");
        repo.write("dist/main.js", "one\r\ntwo\r\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "other"]).await;
        repo.write("dist/worker.js", "one\r\ntwo\r\nthree\r\n");
        repo.commit_all("second").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();

        repo.write("dist/worker.js", "one\ntwo\n");
        repo.write("dist/main.js", "one\n2\n");
        assert_eq!(changed(&checkout, &["dist/worker.js", "dist/main.js"]).await, [".M dist/main.js"]);
        repo.write("dist/worker.js", "one\nTWO\n");
        assert_eq!(changed(&checkout, &["dist/worker.js"]).await, [".M dist/main.js", ".M dist/worker.js"]);
        repo.write("dist/worker.js", "one\ntwo\n");
        assert_eq!(changed(&checkout, &["dist/worker.js"]).await, [".M dist/main.js"]);

        checkout.switch_branch("other".into(), false).await.unwrap();
        assert_eq!(list(&checkout.snapshot()), [".M dist/main.js"]);
    }

    #[tokio::test]
    async fn repositories_inside_this_one_stay_one_row() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "x");
        repo.commit_all("first").await;
        let other = TestRepo::new().await;
        other.write("lib.txt", "x");
        other.commit_all("lib").await;
        repo.git(&["submodule", "--quiet", "add", &other.dir().to_string_lossy(), "vendor/lib"]).await;
        repo.git(&["commit", "--quiet", "--message", "submodule"]).await;
        repo.git(&["clone", "--quiet", &other.dir().to_string_lossy(), "nested"]).await;
        let checkout = open(&repo).await;
        assert_eq!(list(&*checkout.refresh().await.unwrap()), [".? nested/"]);

        repo.write("vendor/lib/lib.txt", "changed");
        repo.write("nested/lib.txt", "changed");
        assert_eq!(changed(&checkout, &["vendor/lib/lib.txt", "nested/lib.txt"]).await, [".? nested/", ".M vendor/lib"]);
        assert!(checkout.snapshot().find(b"vendor/lib").unwrap().submodule.modified);

        repo.write("vendor/lib/lib.txt", "x");
        assert_eq!(changed(&checkout, &["vendor/lib/lib.txt"]).await, [".? nested/"]);
    }

    #[tokio::test]
    async fn worktrees_and_repositories_without_commits_open() {
        let repo = TestRepo::new().await;
        let empty = open(&repo).await;
        repo.write("a.txt", "x");
        let snapshot = empty.refresh().await.unwrap();
        assert_eq!((snapshot.branch.commit, snapshot.branch.name.as_deref()), (None, Some("main")));
        assert_eq!(list(&snapshot), [".? a.txt"]);

        repo.commit_all("first").await;
        let tree = repo.folder().join("tree");
        repo.git(&["worktree", "add", "--quiet", "-b", "other", &tree.to_string_lossy()]).await;
        let checkout = Checkout::open(repo.program(), &tree.join("..").join("tree")).await.unwrap();
        assert_eq!(checkout.common_dir(), empty.git_dir());
        assert_ne!(checkout.git_dir(), checkout.common_dir());
        assert_eq!(checkout.refresh().await.unwrap().branch.name.as_deref(), Some("other"));

        assert_eq!(Checkout::open(repo.program(), repo.folder()).await.err().unwrap().problem, Problem::NotARepository);
    }

    #[tokio::test]
    async fn a_program_named_in_the_repositorys_config_isnt_started_by_a_read() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "x");
        repo.commit_all("first").await;
        repo.git(&["config", "core.fsmonitor", "touch started; false"]).await;
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();
        assert!(!repo.dir().join("started").exists());
    }

    async fn until(checkout: &Checkout, wanted: &[&str]) {
        let mut snapshots = checkout.snapshots();
        let waited = tokio::time::timeout(Duration::from_secs(10), snapshots.wait_for(|snapshot| list(snapshot) == wanted)).await;
        assert!(waited.is_ok(), "wanted {wanted:?}, got {:?}", list(&checkout.snapshot()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn changes_on_disk_and_in_a_terminal_show_on_their_own() {
        let repo = TestRepo::new().await;
        repo.write(".gitignore", "target/\n");
        repo.write("a.txt", "x");
        repo.commit_all("first").await;
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();
        let _watching = checkout.watch(|error| panic!("{error:?}")).await.unwrap();

        repo.write("a.txt", "changed");
        until(&checkout, &[".M a.txt"]).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut edits = checkout.edits();
        repo.write("a.txt", "changed once more");
        tokio::time::timeout(Duration::from_secs(10), edits.changed()).await.expect("an open diff has to hear about this").unwrap();
        repo.write("src/deep/new.txt", "x");
        until(&checkout, &[".M a.txt", ".? src/deep/new.txt"]).await;
        repo.git(&["add", "a.txt"]).await;
        until(&checkout, &["M. a.txt", ".? src/deep/new.txt"]).await;
        std::fs::rename(repo.dir().join("src"), repo.dir().join("lib")).unwrap();
        until(&checkout, &["M. a.txt", ".? lib/deep/new.txt"]).await;

        tokio::time::sleep(Duration::from_millis(500)).await;
        let before = *checkout.edits().borrow();
        for number in 0..3000 {
            repo.write(&format!("target/debug/folder-{}/{number}.o", number % 70), "x");
        }
        tokio::time::sleep(Duration::from_millis(2000)).await;
        assert_eq!(before, *checkout.edits().borrow(), "build output must not cause a new look at the repository");

        repo.commit_all("second").await;
        until(&checkout, &[]).await;
        repo.git(&["checkout", "--quiet", "-b", "other"]).await;
        let mut snapshots = checkout.snapshots();
        let switched = snapshots.wait_for(|snapshot| snapshot.branch.name.as_deref() == Some("other"));
        tokio::time::timeout(Duration::from_secs(10), switched).await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_switch_shows_once_and_edits_made_during_it_arent_lost() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "x");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "other"]).await;
        for number in 0..500 {
            repo.write(&format!("folder-{}/{number}.txt", number % 20), "x");
        }
        repo.write(".gitignore", "*.log\n");
        repo.commit_all("second").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        // Git has written the files by then, and the watcher has told about them while the switch still runs.
        repo.hook("post-checkout", "echo edited > a.txt\nsleep 2\n");
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();
        let _watching = checkout.watch(|error| panic!("{error:?}")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;

        let before = *checkout.edits().borrow();
        let mut snapshots = checkout.snapshots();
        let switching = tokio::spawn({
            let checkout = checkout.clone();
            async move { checkout.switch_branch("other".into(), false).await }
        });
        // A refresh asked for meanwhile waits, so it can't show half a switch.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert!(tokio::time::timeout(Duration::from_millis(200), checkout.refresh()).await.is_err());
        switching.await.unwrap().unwrap();
        assert_eq!(list(&checkout.snapshot()), [".M a.txt"]);
        assert_eq!(checkout.snapshot().branch.name.as_deref(), Some("other"));
        assert!(snapshots.has_changed().unwrap());
        snapshots.mark_unchanged();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        if !FOLDER_BY_FOLDER {
            assert_eq!(*checkout.edits().borrow(), before + 1, "the switch's own files must not be looked at again");
        }
        assert!(!snapshots.has_changed().unwrap());

        // The new branch's ignore rules count, and edits in its folders show.
        repo.write("folder-3/new.log", "x");
        repo.write("folder-3/new.txt", "x");
        until(&checkout, &[".M a.txt", ".? folder-3/new.txt"]).await;
    }

    /// The hook hides the repository's objects once the switch is done, which the watcher isn't told about.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_switch_whose_list_cant_be_read_still_counts_and_the_list_catches_up_by_itself() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "x");
        repo.commit_all("first").await;
        repo.git(&["branch", "other"]).await;
        repo.hook("post-checkout", "mkdir .git/hidden && mv .git/objects/?? .git/hidden\n");
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();
        let (send, mut said) = tokio::sync::mpsc::unbounded_channel();
        let _watching = checkout.watch(move |error| send.send(error.is_some()).unwrap()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;

        checkout.switch_branch("other".into(), false).await.unwrap();
        assert_eq!(checkout.snapshot().branch.name.as_deref(), Some("main"), "the list can't have been read");
        assert_eq!(said.recv().await, Some(true));

        for folder in std::fs::read_dir(repo.dir().join(".git/hidden")).unwrap().flatten() {
            std::fs::rename(folder.path(), repo.dir().join(".git/objects").join(folder.file_name())).unwrap();
        }
        let mut snapshots = checkout.snapshots();
        let caught_up = snapshots.wait_for(|snapshot| snapshot.branch.name.as_deref() == Some("other"));
        timeout(Duration::from_secs(15), caught_up).await.unwrap().unwrap();
        while timeout(Duration::from_secs(5), said.recv()).await.expect("has to say that it works again").unwrap() {}
    }

    /// Needs `sudo sysctl fs.inotify.max_user_watches=100` first, and the old value put back after.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn past_the_watch_limit_edits_show_after_a_refresh_and_git_still_shows_on_its_own() {
        let limit: usize = std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches").unwrap().trim().parse().unwrap();
        assert!(limit <= 1000, "lower fs.inotify.max_user_watches to 100 first");

        let repo = TestRepo::new().await;
        repo.write(".gitignore", "node_modules/
");
        repo.write("src/a.txt", "x");
        repo.commit_all("first").await;
        for number in 0..limit * 2 {
            std::fs::create_dir_all(repo.dir().join(format!("node_modules/package-{number}/lib"))).unwrap();
        }
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();
        let watching = checkout.watch(|error| panic!("{error:?}")).await.unwrap();
        assert!(!*watching.limited().borrow(), "ignored folders must not use up the limit");
        repo.write("src/a.txt", "changed");
        until(&checkout, &[".M src/a.txt"]).await;
        drop(watching);

        for number in 0..limit * 2 {
            repo.write(&format!("src/folder-{number}/file.txt"), "x");
        }
        repo.commit_all("second").await;
        let checkout = open(&repo).await;
        checkout.refresh().await.unwrap();
        let watching = checkout.watch(|error| panic!("{error:?}")).await.unwrap();
        assert!(*watching.limited().borrow());
        repo.write("src/a.txt", "changed again");
        repo.git(&["add", "src/a.txt"]).await;
        until(&checkout, &["M. src/a.txt"]).await;
        repo.write("src/folder-3/file.txt", "changed");
        tokio::time::sleep(Duration::from_millis(500)).await;
        checkout.refresh().await.unwrap();
        assert_eq!(list(&checkout.snapshot()), ["M. src/a.txt", ".M src/folder-3/file.txt"]);
    }

    #[tokio::test]
    async fn only_an_untracked_folder_with_too_many_files_becomes_one_row() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "x");
        repo.write("tracked/kept.txt", "x");
        repo.commit_all("first").await;
        for number in 0..FOLD_PAST + 10 {
            let path = repo.dir().join(format!("big/{}/{number}", number % 100));
            if number < 100 {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            }
            std::fs::write(path, "").unwrap();
        }
        repo.write("small/one.txt", "x");
        repo.write("tracked/new.txt", "x");
        let checkout = open(&repo).await;
        assert_eq!(list(&*checkout.refresh().await.unwrap()), [".? big/", ".? small/one.txt", ".? tracked/new.txt"]);

        repo.write("a.txt", "changed");
        repo.remove("big/7/7");
        repo.write("small/two.txt", "x");
        assert_eq!(changed(&checkout, &["a.txt", "big/7/7", "small/two.txt"]).await, [".M a.txt", ".? big/", ".? small/one.txt", ".? small/two.txt", ".? tracked/new.txt"]);

        let saved = checkout.snapshot().to_porcelain();
        let reopened = open(&repo).await;
        reopened.show_saved(&saved).unwrap();
        assert_eq!(list(&reopened.snapshot()), [".M a.txt", ".? big/", ".? small/one.txt", ".? small/two.txt", ".? tracked/new.txt"]);
        assert!(reopened.snapshot().folded);
    }
}
