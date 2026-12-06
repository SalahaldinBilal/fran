//! The diffs that are open, and the ones kept because they may be opened again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::rows::{Options, View};
use super::sides::{Comparison, Content, SUBMODULE, Side, Stamp};
use super::text::Text;
use super::{Diff, Whitespace};
use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::oid::Oid;
use crate::status::{Entry, Kind, Section};

const CACHE_BYTES: usize = 256 * 1024 * 1024;
const AT_ONCE: usize = 8;
const COUNTS_KEPT: usize = 200_000;

#[derive(Clone)]
pub enum Compared {
    /// `partial` is false when its lines don't match the file's bytes, so they can't be staged.
    Text { diff: Arc<Diff>, partial: bool },
    /// Sizes in bytes.
    Binary { old: u64, new: u64 },
    TooLarge { old: u64, new: u64 },
    Submodule { old: Option<Oid>, new: Option<Oid> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub added: u32,
    pub removed: u32,
}

type Key = (Vec<u8>, Stamp, Stamp, Whitespace);

#[derive(Default)]
struct Cache {
    diffs: HashMap<Key, (Compared, usize, u64)>,
    bytes: usize,
    used: u64,
    counts: HashMap<Key, Option<Counts>>,
}

impl Cache {
    fn get(&mut self, key: &Key) -> Option<Compared> {
        self.used += 1;
        let found = self.diffs.get_mut(key)?;
        found.2 = self.used;
        Some(found.0.clone())
    }

    fn put(&mut self, key: Key, compared: Compared) {
        let bytes = key.0.len() + 256 + if let Compared::Text { diff, .. } = &compared { diff.memory() } else { 0 };
        if bytes > CACHE_BYTES {
            return;
        }
        self.used += 1;
        if let Some((_, old, _)) = self.diffs.insert(key, (compared, bytes, self.used)) {
            self.bytes -= old;
        }
        self.bytes += bytes;
        while self.bytes > CACHE_BYTES {
            let Some(oldest) = self.diffs.iter().min_by_key(|(_, (_, _, used))| *used).map(|(key, _)| key.clone()) else {
                break;
            };
            if let Some((_, bytes, _)) = self.diffs.remove(&oldest) {
                self.bytes -= bytes;
            }
        }
    }
}

pub struct Diffs {
    checkout: Arc<Checkout>,
    cache: Mutex<Cache>,
    open: Mutex<HashMap<u64, (Comparison, Arc<Mutex<View>>)>>,
    next: Mutex<u64>,
    quiet: Arc<Semaphore>,
}

pub struct Opened {
    pub compared: Compared,
    /// Set for text.
    pub view: Option<(u64, Arc<Mutex<View>>)>,
}

/// The two versions a row of the list is about.
pub fn comparison(entry: &Entry<'_>, section: Section) -> Comparison {
    let stored = |side: crate::status::Side| if side.mode == 0 { Side::Nothing } else { Side::Object { oid: side.oid, mode: side.mode } };
    let on_disk = if entry.worktree_mode == 0 { Side::Nothing } else { Side::Worktree };
    let (old, new) = match (section, entry.kind) {
        (Section::Staged, _) => (stored(entry.head), stored(entry.index)),
        // For a rename, the head side is the original's version in the last commit.
        (Section::All, Kind::Tracked | Kind::Renamed(_)) => (stored(entry.head), on_disk),
        (_, Kind::Untracked) => (Side::Nothing, Side::Worktree),
        (_, Kind::Unmerged([_, ours, _])) => (stored(ours), on_disk),
        _ => (stored(entry.index), on_disk),
    };
    Comparison { path: entry.path.to_vec(), old, new }
}

impl Diffs {
    pub fn new(checkout: Arc<Checkout>) -> Arc<Self> {
        Arc::new(Self { checkout, cache: Mutex::default(), open: Mutex::default(), next: Mutex::new(1), quiet: Arc::new(Semaphore::new(AT_ONCE)) })
    }

    /// Starts the git processes the first diff needs, so it doesn't wait for them.
    pub async fn warm_up(&self) {
        let _ = tokio::join!(self.checkout.attributes().of(b"."), self.checkout.reads().info(b"HEAD"));
    }

    pub fn checkout(&self) -> &Arc<Checkout> {
        &self.checkout
    }

    async fn key(&self, comparison: &Comparison, whitespace: Whitespace) -> Key {
        let old = self.checkout.stamp(&comparison.path, comparison.old).await;
        let new = self.checkout.stamp(&comparison.path, comparison.new).await;
        (comparison.path.clone(), old, new, whitespace)
    }

    pub async fn compare(&self, comparison: &Comparison, whitespace: Whitespace) -> GitResult<Compared> {
        let key = self.key(comparison, whitespace).await;
        if let Some(found) = self.cache.lock().ok().and_then(|mut cache| cache.get(&key)) {
            return Ok(found);
        }
        let compared = self.read_and_compare(comparison, whitespace).await?;
        // Read again: when the file changed meanwhile, what was read can be either version.
        if self.key(comparison, whitespace).await == key
            && let Ok(mut cache) = self.cache.lock()
        {
            cache.put(key, compared.clone());
        }
        Ok(compared)
    }

    async fn read_and_compare(&self, comparison: &Comparison, whitespace: Whitespace) -> GitResult<Compared> {
        let Comparison { path, old, new } = comparison;
        let submodule_side = matches!(old, Side::Object { mode: SUBMODULE, .. });
        let (old, new) = if !submodule_side && self.checkout.converts_text(path).await {
            // A converter takes a while to start, so both sides run at once.
            let (old, new) = tokio::join!(self.checkout.content(path, *old, None), self.checkout.content(path, *new, None));
            (old?, new?)
        } else {
            let old = self.checkout.content(path, *old, None).await?;
            let stored = match &old {
                Content::Text(bytes) if *new == Side::Worktree => Some(bytes.as_slice()),
                _ => None,
            };
            let new = match (&old, *new) {
                // A submodule's folder isn't a file to read.
                (Content::Submodule(_), Side::Worktree) => return Ok(Compared::Submodule { old: submodule(&old), new: None }),
                (_, new) => self.checkout.content(path, new, stored).await?,
            };
            (old, new)
        };
        let size = |content: &Content| match content {
            Content::Text(bytes) | Content::Recoded(bytes) => bytes.len() as u64,
            Content::Binary { size } | Content::TooLarge { size } => *size,
            Content::Submodule(_) => 0,
        };
        let sizes = (size(&old), size(&new));
        match (old, new) {
            (old @ Content::Submodule(_), new) | (old, new @ Content::Submodule(_)) => Ok(Compared::Submodule { old: submodule(&old), new: submodule(&new) }),
            (Content::TooLarge { .. }, _) | (_, Content::TooLarge { .. }) => Ok(Compared::TooLarge { old: sizes.0, new: sizes.1 }),
            (Content::Binary { .. }, _) | (_, Content::Binary { .. }) => Ok(Compared::Binary { old: sizes.0, new: sizes.1 }),
            (old, new) => {
                let partial = matches!((&old, &new), (Content::Text(_), Content::Text(_)));
                let (Content::Text(old) | Content::Recoded(old), Content::Text(new) | Content::Recoded(new)) = (old, new) else {
                    return Err(GitError::general("This file can't be compared"));
                };
                let diff = tokio::task::spawn_blocking(move || Diff::compute(Text::new(old), Text::new(new), whitespace)).await;
                let diff = diff.map_err(|_| GitError::general("Comparing this file failed"))?;
                Ok(Compared::Text { diff: Arc::new(diff), partial })
            }
        }
    }

    pub async fn open(&self, comparison: &Comparison, whitespace: Whitespace, options: Options) -> GitResult<Opened> {
        let compared = self.compare(comparison, whitespace).await?;
        let Compared::Text { diff, .. } = &compared else {
            return Ok(Opened { compared, view: None });
        };
        let diff = diff.clone();
        let view = tokio::task::spawn_blocking(move || View::new(diff, options)).await.map_err(|_| GitError::general("Laying out this file failed"))?;
        let view = Arc::new(Mutex::new(view));
        let id = match self.next.lock() {
            Ok(mut next) => {
                *next += 1;
                *next
            }
            Err(_) => return Err(GitError::general("The list of open diffs is damaged")),
        };
        if let Ok(mut open) = self.open.lock() {
            open.insert(id, (comparison.clone(), view.clone()));
        }
        Ok(Opened { compared, view: Some((id, view)) })
    }

    pub fn view(&self, id: u64) -> GitResult<Arc<Mutex<View>>> {
        self.opened(id).map(|(_, view)| view)
    }

    /// The two versions an open diff compares, and the diff.
    pub fn source(&self, id: u64) -> GitResult<(Comparison, Arc<Diff>)> {
        let (comparison, view) = self.opened(id)?;
        let diff = view.lock().map_err(|_| GitError::general("This diff is damaged. Open it again."))?.diff().clone();
        Ok((comparison, diff))
    }

    fn opened(&self, id: u64) -> GitResult<(Comparison, Arc<Mutex<View>>)> {
        let found = self.open.lock().ok().and_then(|open| open.get(&id).cloned());
        found.ok_or_else(|| GitError::general("This diff isn't open anymore"))
    }

    pub fn close(&self, id: u64) {
        if let Ok(mut open) = self.open.lock() {
            open.remove(&id);
        }
    }

    /// Compares what will probably be opened next. Opening one of them then finds it ready.
    pub async fn prepare(&self, comparisons: &[Comparison], whitespace: Whitespace) {
        for comparison in comparisons {
            let _ = self.compare(comparison, whitespace).await;
        }
    }

    /// Added and removed lines, in the order asked. None for files that aren't text.
    pub async fn counts(self: &Arc<Self>, comparisons: Vec<Comparison>, whitespace: Whitespace) -> Vec<Option<Counts>> {
        let mut tasks = JoinSet::new();
        let total = comparisons.len();
        for (index, comparison) in comparisons.into_iter().enumerate() {
            let diffs = self.clone();
            tasks.spawn(async move {
                let _turn = diffs.quiet.acquire().await;
                (index, diffs.count(&comparison, whitespace).await)
            });
        }
        let mut counts = vec![None; total];
        while let Some(done) = tasks.join_next().await {
            if let Ok((index, found)) = done {
                counts[index] = found;
            }
        }
        counts
    }

    async fn count(&self, comparison: &Comparison, whitespace: Whitespace) -> Option<Counts> {
        let key = self.key(comparison, whitespace).await;
        if let Ok(mut cache) = self.cache.lock() {
            if let Some(known) = cache.counts.get(&key) {
                return *known;
            }
            if let Some(known) = cache.get(&key) {
                return counts_of(&known);
            }
        }
        // Not kept as a diff: counting a thousand files would push out the ones being looked at.
        let counts = counts_of(&self.read_and_compare(comparison, whitespace).await.ok()?);
        if let Ok(mut cache) = self.cache.lock() {
            if cache.counts.len() >= COUNTS_KEPT {
                cache.counts.clear();
            }
            cache.counts.insert(key, counts);
        }
        counts
    }
}

fn counts_of(compared: &Compared) -> Option<Counts> {
    match compared {
        Compared::Text { diff, .. } => Some(Counts { added: diff.added, removed: diff.removed }),
        _ => None,
    }
}

fn submodule(content: &Content) -> Option<Oid> {
    match content {
        Content::Submodule(oid) => Some(*oid),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::rows::Mode;
    use super::super::stage::Take;
    use super::*;
    use crate::testing::TestRepo;

    const OPTIONS: Options = Options { mode: Mode::Unified, context: 3, tab: 4, wrap: None };

    async fn diffs(repo: &TestRepo) -> Arc<Diffs> {
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        Diffs::new(checkout)
    }

    async fn find(diffs: &Diffs, section: Section, path: &str) -> Comparison {
        let snapshot = diffs.checkout().refresh().await.unwrap();
        comparison(&snapshot.find(path.as_bytes()).unwrap_or_else(|| panic!("{path} isn't changed")), section)
    }

    async fn compare(diffs: &Diffs, section: Section, path: &str) -> Compared {
        let comparison = find(diffs, section, path).await;
        diffs.compare(&comparison, Whitespace::Show).await.unwrap()
    }

    fn texts(compared: &Compared) -> (String, String) {
        let Compared::Text { diff, .. } = compared else { panic!("not text") };
        (String::from_utf8_lossy(diff.old.bytes()).into_owned(), String::from_utf8_lossy(diff.new.bytes()).into_owned())
    }

    #[tokio::test]
    async fn a_file_on_disk_is_read_exactly_as_git_would_store_it() {
        let repo = TestRepo::new().await;
        let contents: [&[u8]; 7] = [b"a\nb\n", b"a\r\nb\r\n", b"a\r\nb\n", b"a\rb\r\n", b"a\0b\r\n", b"\x01\x02\x03\r\n", b"a\r\n\x1a"];
        let attributes = ["", "* text", "* -text", "* text=auto", "* eol=crlf", "* eol=lf", "* text=auto eol=crlf", "* binary", "* crlf", "* -crlf", "* crlf=input"];
        repo.write("a.txt", "x");
        repo.commit_all("first").await;
        let mut cases = Vec::new();
        for stored in [&b"old\n"[..], b"old\r\n"] {
            let oid = repo.command().args(["hash-object", "-w", "--stdin", "--no-filters"]).stdin(stored.to_vec()).text().await.unwrap();
            for content in contents {
                cases.push((format!("{}.txt", cases.len()), oid.trim().to_string(), stored, content));
            }
        }
        let index: String = cases.iter().map(|(name, oid, _, _)| format!("100644 {oid} 0\t{name}\n")).collect();

        let mut differing = Vec::new();
        for autocrlf in ["false", "true", "input"] {
            repo.git(&["config", "core.autocrlf", autocrlf]).await;
            for rule in attributes {
                repo.write(".gitattributes", rule);
                repo.command().args(["update-index", "--index-info"]).stdin(index.clone().into_bytes()).run().await.unwrap();
                for (name, _, _, content) in &cases {
                    std::fs::write(repo.dir().join(name), content).unwrap();
                }
                let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
                let mut ours = Vec::new();
                for (name, _, stored, _) in &cases {
                    ours.push(checkout.side_as_stored(name.as_bytes(), stored).await);
                }
                repo.git(&["add", "."]).await;
                for ((name, _, stored, content), ours) in cases.iter().zip(ours) {
                    let theirs = checkout.reads().object(format!(":{name}").as_bytes(), 1000).await.unwrap().unwrap().1;
                    if ours != theirs {
                        differing.push(format!("autocrlf={autocrlf} {rule:?} stored={stored:?} {content:?}: ours {ours:?}, git {theirs:?}"));
                    }
                }
            }
        }
        assert!(differing.is_empty(), "{}\n{}", differing.len(), differing.join("\n"));
    }

    #[tokio::test]
    async fn each_section_compares_its_own_two_versions() {
        let repo = TestRepo::new().await;
        repo.write("both.txt", "committed\n");
        repo.write("gone.txt", "gone\n");
        repo.commit_all("first").await;
        repo.write("both.txt", "staged\n");
        repo.git(&["add", "both.txt"]).await;
        repo.write("both.txt", "on disk\n");
        repo.write("new.txt", "new\n");
        repo.remove("gone.txt");

        let diffs = diffs(&repo).await;
        let pair = |old: &str, new: &str| (old.to_string(), new.to_string());
        assert_eq!(texts(&compare(&diffs, Section::Staged, "both.txt").await), pair("committed\n", "staged\n"));
        assert_eq!(texts(&compare(&diffs, Section::Changes, "both.txt").await), pair("staged\n", "on disk\n"));
        assert_eq!(texts(&compare(&diffs, Section::Changes, "new.txt").await), pair("", "new\n"));
        assert_eq!(texts(&compare(&diffs, Section::Changes, "gone.txt").await), pair("gone\n", ""));

        // An edit that leaves the list as it was still shows.
        repo.write("both.txt", "on dusk\n");
        assert_eq!(texts(&compare(&diffs, Section::Changes, "both.txt").await).1, "on dusk\n");
    }

    #[tokio::test]
    async fn files_that_arent_lines_say_what_they_are() {
        let repo = TestRepo::new().await;
        let other = TestRepo::new().await;
        other.write("lib.txt", "x");
        other.commit_all("lib").await;
        repo.git(&["submodule", "--quiet", "add", &other.dir().to_string_lossy(), "lib"]).await;
        std::fs::write(repo.dir().join("picture.png"), b"\x89PNG\0\0").unwrap();
        repo.write("marked.min.js", "a\n");
        repo.write(".gitattributes", "*.min.js -diff\n");
        repo.commit_all("first").await;

        std::fs::write(repo.dir().join("picture.png"), b"\x89PNG\0\0\0").unwrap();
        repo.write("marked.min.js", "b\n");
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain("héllo\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        std::fs::write(repo.dir().join("wide.txt"), utf16).unwrap();
        let lib = repo.dir().join("lib");
        std::fs::write(lib.join("lib.txt"), "y").unwrap();
        repo.command_in(&lib).args(["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "--quiet", "--all", "--message", "more"]).run().await.unwrap();

        let diffs = diffs(&repo).await;
        assert!(matches!(compare(&diffs, Section::Changes, "picture.png").await, Compared::Binary { old: 6, new: 7 }));
        assert!(matches!(compare(&diffs, Section::Changes, "marked.min.js").await, Compared::Binary { .. }));
        assert!(matches!(compare(&diffs, Section::Changes, "lib").await, Compared::Submodule { old: Some(_), .. }));
        let wide = compare(&diffs, Section::Changes, "wide.txt").await;
        assert_eq!(texts(&wide).1, "héllo\n");
        assert!(matches!(wide, Compared::Text { partial: false, .. }));
    }

    #[tokio::test]
    async fn a_picture_kept_in_lfs_is_read_as_the_picture_and_not_its_pointer() {
        let repo = TestRepo::new().await;
        if repo.command().args(["lfs", "version"]).run().await.is_err() {
            eprintln!("skipped: git-lfs isn't installed");
            return;
        }
        for (name, value) in [("filter.lfs.process", "git-lfs filter-process"), ("filter.lfs.clean", "git-lfs clean -- %f"), ("filter.lfs.smudge", "git-lfs smudge -- %f"), ("filter.lfs.required", "true")] {
            repo.git(&["config", name, value]).await;
        }
        repo.write(".gitattributes", "*.png filter=lfs diff=lfs merge=lfs -text\n");
        std::fs::write(repo.dir().join("logo.png"), b"\x89PNG\r\n\x1a\nold picture").unwrap();
        repo.commit_all("first").await;
        std::fs::write(repo.dir().join("logo.png"), b"\x89PNG\r\n\x1a\nnew picture").unwrap();

        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let snapshot = checkout.snapshot();
        let compared = comparison(&snapshot.find(b"logo.png").unwrap(), Section::All);
        let stored = checkout.side_bytes(b"logo.png", compared.old, 1 << 20).await.unwrap();
        assert!(stored.starts_with(b"version https://git-lfs"), "the commit holds a pointer");
        assert_eq!(checkout.checked_out_bytes(b"logo.png", compared.old, 1 << 20).await.unwrap(), b"\x89PNG\r\n\x1a\nold picture");
        assert_eq!(checkout.checked_out_bytes(b"logo.png", compared.new, 1 << 20).await.unwrap(), b"\x89PNG\r\n\x1a\nnew picture");
    }

    #[tokio::test]
    async fn filter_programs_and_text_converters_run_without_leaving_objects_behind() {
        let repo = TestRepo::new().await;
        repo.write(".gitattributes", "*.up filter=upper\n*.doc diff=doc\n");
        repo.write("a.up", "hello\n");
        repo.write("b.doc", "word\n");
        repo.git(&["config", "filter.upper.clean", "tr a-z A-Z"]).await;
        repo.git(&["config", "diff.doc.textconv", "sed s/^/converted:/"]).await;
        repo.commit_all("first").await;
        repo.write("a.up", "hello there\n");
        repo.write("b.doc", "words\n");

        let diffs = diffs(&repo).await;
        let count = || std::fs::read_dir(repo.dir().join(".git/objects")).unwrap().count();
        let before = count();
        let pair = |old: &str, new: &str| (old.to_string(), new.to_string());
        assert_eq!(texts(&compare(&diffs, Section::Changes, "a.up").await), pair("HELLO\n", "HELLO THERE\n"));
        assert_eq!(texts(&compare(&diffs, Section::Changes, "b.doc").await), pair("converted:word\n", "converted:words\n"));
        assert_eq!(count(), before);
    }

    #[tokio::test]
    async fn counts_are_the_ones_git_gives() {
        let repo = TestRepo::new().await;
        for number in 0..40 {
            repo.write(&format!("{number}.txt"), &(0..50).map(|line| format!("{number} {line}\n")).collect::<String>());
        }
        std::fs::write(repo.dir().join("40.bin"), b"\0").unwrap();
        repo.commit_all("first").await;
        for number in 0..40u32 {
            let text: String = (0..50 + number % 7).filter(|line| line % (number % 9 + 2) != 0).map(|line| format!("{number} {line}\n")).collect();
            repo.write(&format!("{number}.txt"), &text);
        }
        std::fs::write(repo.dir().join("40.bin"), b"\0\0").unwrap();

        let diffs = diffs(&repo).await;
        let snapshot = diffs.checkout().snapshot();
        let comparisons: Vec<Comparison> = snapshot.rows(Section::Changes, 0, 100).map(|entry| comparison(&entry, Section::Changes)).collect();
        let ours = diffs.counts(comparisons.clone(), Whitespace::Show).await;
        let theirs = repo.git(&["diff", "--numstat", "--diff-algorithm=histogram"]).await;
        for line in theirs.lines() {
            let mut parts = line.split('\t');
            let (added, removed, path) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
            let index = comparisons.iter().position(|comparison| comparison.path == path.as_bytes()).unwrap();
            let wanted = added.parse().ok().zip(removed.parse().ok()).map(|(added, removed)| Counts { added, removed });
            assert_eq!(ours[index], wanted, "{path}");
        }
        assert_eq!(diffs.counts(comparisons, Whitespace::Show).await, ours);
    }

    #[tokio::test]
    async fn staged_lines_end_up_in_the_index_the_way_git_apply_would_do_it() {
        let repo = TestRepo::new().await;
        repo.git(&["config", "core.autocrlf", "true"]).await;
        repo.write("a.txt", "one\r\ntwo\r\nthree\r\nfour\r\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "one\r\nTWO\r\nthree\r\nfour\r\nfive\r\n");
        let diffs = diffs(&repo).await;
        let opened = diffs.open(&find(&diffs, Section::Changes, "a.txt").await, Whitespace::Show, OPTIONS).await.unwrap();
        let (_, view) = opened.view.unwrap();
        // Rows: one, -two, +TWO, three, four, +five
        let staged = {
            let view = view.lock().unwrap();
            view.diff().take(&view.picks(5, 6, None), Take::Make)
        };
        repo.command().args(["apply", "--cached"]).stdin(b"--- a/a.txt\n+++ b/a.txt\n@@ -3,2 +3,3 @@\n three\n four\n+five\n".to_vec()).run().await.unwrap();
        assert_eq!(diffs.checkout().reads().object(b":a.txt", 1000).await.unwrap().unwrap().1, staged);
    }
}
