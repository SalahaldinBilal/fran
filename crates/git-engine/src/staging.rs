//! Moving files and lines between the working folder and the index, and throwing changes away.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::checkout::Checkout;
use crate::diff::Diff;
use crate::diff::open::comparison;
use crate::diff::sides::{Comparison, Side};
use crate::diff::stage::{Picks, Take};
use crate::discarded::Discarded;
use crate::error::{GitError, GitResult};
use crate::oid::Oid;
use crate::paths::{absolute, nul_list, to_os};
use crate::status::{Kind, Section, Snapshot};
use crate::undo::{Step, conflicts_among};

const FROM_STDIN: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinesAction {
    Stage,
    Unstage,
    Discard,
}

/// The paths with where their renames came from, since a rename moves as one.
fn with_originals(snapshot: &Snapshot, paths: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut all = BTreeSet::new();
    for path in paths {
        if let Some(original) = snapshot.find(&path).and_then(|entry| entry.original) {
            all.insert(original.to_vec());
        }
        all.insert(path);
    }
    all.into_iter().collect()
}

/// A `.gitignore` line that matches this path from the root and nothing else. A folded folder keeps its `/`.
fn ignore_pattern(path: &[u8]) -> Vec<u8> {
    let mut pattern = vec![b'/'];
    for &byte in path {
        if matches!(byte, b'*' | b'?' | b'[' | b'\\' | b'!' | b'#') {
            pattern.push(b'\\');
        }
        pattern.push(byte);
    }
    // Trailing spaces are dropped by git unless escaped.
    let spaces = pattern.iter().rev().take_while(|byte| **byte == b' ').count();
    if spaces > 0 {
        let end = pattern.len() - spaces;
        let tail: Vec<u8> = std::iter::repeat_n(b"\\ ".iter().copied(), spaces).flatten().collect();
        pattern.truncate(end);
        pattern.extend(tail);
    }
    pattern
}

/// A submodule's changed files, by its own paths and by this repository's.
#[derive(Clone)]
struct SubmoduleWork {
    checkout: Arc<Checkout>,
    outer: Vec<Vec<u8>>,
    tracked: Vec<Vec<u8>>,
    untracked: Vec<Vec<u8>>,
}

impl Checkout {
    async fn has_commits(&self) -> GitResult<bool> {
        Ok(self.reads().info(b"HEAD").await?.is_some())
    }

    pub async fn stage(self: &Arc<Self>, paths: Vec<Vec<u8>>) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        self.write(move |checkout| async move {
            let command = checkout.command().args(["add", "--all"]).args(FROM_STDIN).env("GIT_LITERAL_PATHSPECS", "1");
            command.stdin(nul_list(paths.iter().map(Vec::as_slice))).run().await?;
            Ok(())
        })
        .await
    }

    /// Stages conflicted files that both sides changed once no conflict markers are left in them, the way a merge tool
    /// marks them resolved. Binary files and conflicts where a side deleted the file have no markers, so they wait for
    /// the user. Returns the paths it staged.
    pub async fn stage_resolved_conflicts(self: &Arc<Self>) -> GitResult<Vec<Vec<u8>>> {
        let snapshot = self.snapshot();
        let resolved: Vec<Vec<u8>> = snapshot
            .entries()
            .filter(|entry| matches!(entry.kind, Kind::Unmerged(_)) && matches!((entry.staged, entry.unstaged), (b'U', b'U') | (b'A', b'A')))
            .filter(|entry| {
                let file = absolute(self.root(), entry.path);
                let text = crate::fs::read(&file).ok().filter(|bytes| !bytes[..bytes.len().min(8000)].contains(&0));
                text.is_some() && !crate::commit::has_conflict_markers(&file)
            })
            .map(|entry| entry.path.to_vec())
            .collect();
        if !resolved.is_empty() {
            self.stage(resolved.clone()).await?;
        }
        Ok(resolved)
    }

    /// Works before the first commit too.
    pub async fn unstage(self: &Arc<Self>, paths: Vec<Vec<u8>>) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let paths = with_originals(&self.snapshot(), paths);
        self.write(move |checkout| async move {
            let command = if checkout.has_commits().await? {
                checkout.command().args(["reset", "--quiet"]).args(FROM_STDIN).arg("HEAD")
            } else {
                checkout.command().args(["rm", "--cached", "--quiet", "-r", "--ignore-unmatch"]).args(FROM_STDIN)
            };
            command.env("GIT_LITERAL_PATHSPECS", "1").stdin(nul_list(paths.iter().map(Vec::as_slice))).run().await?;
            Ok(())
        })
        .await
    }

    /// `staged_too` also throws away what's staged, back to the last commit. Without it the files go back to their
    /// staged version. What's on disk is copied to `keep` first, when given.
    /// Returns how to take it back, when a copy was kept.
    pub async fn discard(self: &Arc<Self>, paths: Vec<Vec<u8>>, staged_too: bool, keep: Option<Arc<Discarded>>) -> GitResult<Option<Step>> {
        if paths.is_empty() {
            return Ok(None);
        }
        let snapshot = self.snapshot();
        let paths = if staged_too { with_originals(&snapshot, paths) } else { paths };
        let untracked: Vec<Vec<u8>> = paths.iter().filter(|path| snapshot.find(path).is_some_and(|entry| entry.kind == Kind::Untracked)).cloned().collect();
        let tracked: Vec<Vec<u8>> = paths.iter().filter(|path| !untracked.contains(path)).cloned().collect();
        let folders: Vec<Vec<u8>> = paths.iter().filter(|path| snapshot.find(path).is_some_and(|entry| entry.submodule.is)).cloned().collect();
        let inside = self.submodule_work(&snapshot, &folders).await?;
        // A submodule's folder is copied as the files changed in it, never whole.
        let files: Vec<Vec<u8>> = paths.iter().filter(|path| !folders.contains(path)).cloned().chain(inside.iter().flat_map(|work| work.outer.clone())).collect();
        let heads = self.submodule_heads(&folders).await;
        let kept = match &keep {
            Some(keep) => keep.keep(self.root(), files.clone()).await.map(Some),
            None => Ok(None),
        };
        let submodules = inside.clone();
        let conflicts = conflicts_among(&snapshot, &paths);
        let moved = folders.clone();
        let discarded = match kept {
            Ok(kept) => {
                self.write(move |checkout| async move {
                    let index = if staged_too { checkout.index_tree().await } else { None };
                    checkout.discard_now(staged_too, &tracked, &untracked).await?;
                    for work in &submodules {
                        work.checkout.discard_now(true, &work.tracked, &work.untracked).await?;
                    }
                    for folder in &moved {
                        checkout.check_out_recorded(folder).await;
                    }
                    let staged = if index.is_some() { checkout.index_tree().await } else { None };
                    Ok(kept.map(|kept| Step::Discard { kept, index, staged, files: checkout.fingerprints(&files), lines: false, restored: false, submodules: heads, conflicts }))
                })
                .await
            }
            Err(error) => Err(error),
        };
        for work in inside {
            work.checkout.close().await;
        }
        discarded
    }

    /// What's changed inside each submodule in `folders` that has work, from its own checkout, which the caller closes.
    async fn submodule_work(&self, snapshot: &Snapshot, folders: &[Vec<u8>]) -> GitResult<Vec<SubmoduleWork>> {
        let mut found = Vec::new();
        for folder in folders {
            if !snapshot.find(folder).is_some_and(|entry| entry.submodule.modified || entry.submodule.untracked) {
                continue;
            }
            let read = async {
                let checkout = self.submodule_checkout(&String::from_utf8_lossy(folder)).await?;
                let inner = match checkout.refresh().await {
                    Ok(inner) => inner,
                    Err(error) => {
                        checkout.close().await;
                        return Err(error);
                    }
                };
                let mut work = SubmoduleWork { checkout, outer: Vec::new(), tracked: Vec::new(), untracked: Vec::new() };
                // A submodule inside this one is left as it is.
                for entry in inner.entries().filter(|entry| !entry.submodule.is) {
                    work.outer.push([folder.as_slice(), b"/", entry.path].concat());
                    let list = if entry.kind == Kind::Untracked { &mut work.untracked } else { &mut work.tracked };
                    list.push(entry.path.to_vec());
                }
                Ok(work)
            };
            match read.await {
                Ok(work) => found.push(work),
                Err(error) => {
                    for work in found {
                        work.checkout.close().await;
                    }
                    return Err(error);
                }
            }
        }
        Ok(found)
    }

    async fn discard_now(&self, staged_too: bool, tracked: &[Vec<u8>], untracked: &[Vec<u8>]) -> GitResult<()> {
        let snapshot = self.snapshot();
        // A conflict in a file the last commit doesn't have. `restore` refuses those.
        let not_ours = |path: &Vec<u8>| staged_too && snapshot.find(path).is_some_and(|entry| matches!(entry.kind, Kind::Unmerged([_, ours, _]) if ours.mode == 0));
        let (gone, tracked): (Vec<Vec<u8>>, Vec<Vec<u8>>) = tracked.iter().cloned().partition(not_ours);
        if !gone.is_empty() {
            let command = self.command().args(["rm", "--force", "--quiet", "--ignore-unmatch"]).args(FROM_STDIN).env("GIT_LITERAL_PATHSPECS", "1");
            command.stdin(nul_list(gone.iter().map(Vec::as_slice))).run().await?;
        }
        if !tracked.is_empty() {
            let list = nul_list(tracked.iter().map(Vec::as_slice));
            let command = match (staged_too, self.has_commits().await?) {
                (false, _) => self.command().args(["restore", "--worktree"]).args(FROM_STDIN),
                // A path that isn't in the last commit is removed from the index and the disk.
                (true, true) => self.command().args(["restore", "--source=HEAD", "--staged", "--worktree"]).args(FROM_STDIN),
                (true, false) => self.command().args(["rm", "--cached", "--quiet", "-r", "--ignore-unmatch"]).args(FROM_STDIN),
            };
            command.env("GIT_LITERAL_PATHSPECS", "1").stdin(list).run().await?;
            if staged_too && !self.has_commits().await? {
                remove_files(self, &tracked).await?;
            }
        }
        remove_files(self, untracked).await
    }

    /// Adds the paths to the `.gitignore` at the root, each matching only itself. Only untracked paths, since git keeps
    /// tracking a file that's ignored later.
    pub async fn ignore(self: &Arc<Self>, paths: Vec<Vec<u8>>) -> GitResult<()> {
        let snapshot = self.snapshot();
        let untracked: Vec<Vec<u8>> = paths.into_iter().filter(|path| snapshot.find(path).is_some_and(|entry| entry.kind == Kind::Untracked)).collect();
        if untracked.is_empty() {
            return Err(GitError::general("Only files git doesn't track yet can be ignored"));
        }
        self.write(move |checkout| async move {
            let file = checkout.root().join(".gitignore");
            let mut text = match crate::fs::read(&file) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(error) => return Err(error.into()),
            };
            let newline: &[u8] = if text.windows(2).any(|pair| pair == b"\r\n") { b"\r\n" } else { b"\n" };
            if !text.is_empty() && !text.ends_with(b"\n") {
                text.extend_from_slice(newline);
            }
            for path in &untracked {
                text.extend_from_slice(&ignore_pattern(path));
                text.extend_from_slice(newline);
            }
            crate::fs::write(&file, text)?;
            Ok(())
        })
        .await
    }

    /// Stages, unstages or discards the picked lines of an open diff. `compared` is what the diff was made from, and
    /// the call is refused when the index moved on since. Discarding with a copy returns how to take it back.
    pub async fn apply_lines(self: &Arc<Self>, compared: Comparison, diff: Arc<Diff>, picks: Picks, action: LinesAction, keep: Option<Arc<Discarded>>) -> GitResult<Option<Step>> {
        if picks.is_empty() {
            return Ok(None);
        }
        let fits = match action {
            LinesAction::Unstage => matches!(compared.new, Side::Object { .. }),
            LinesAction::Stage | LinesAction::Discard => compared.new == Side::Worktree,
        };
        if !fits {
            return Err(GitError::general("These lines can't be changed from this diff"));
        }
        let kept = match &keep {
            Some(keep) if action == LinesAction::Discard => Some(keep.keep(self.root(), vec![compared.path.clone()]).await?),
            _ => None,
        };
        let files = self
            .write(move |checkout| async move {
                checkout.apply_lines_now(&compared, &diff, &picks, action).await?;
                Ok(checkout.fingerprints(&[compared.path]))
            })
            .await?;
        Ok(kept.map(|kept| Step::Discard { kept, index: None, staged: None, files, lines: true, restored: false, submodules: Vec::new(), conflicts: Vec::new() }))
    }

    async fn apply_lines_now(&self, compared: &Comparison, diff: &Diff, picks: &Picks, action: LinesAction) -> GitResult<()> {
        let section = match action {
            LinesAction::Unstage => Section::Staged,
            LinesAction::Stage | LinesAction::Discard => Section::Changes,
        };
        let snapshot = self.snapshot();
        let entry = snapshot.find(&compared.path);
        let current = entry.map(|entry| comparison(&entry, section));
        // Lines are also thrown away from the one list's diff, which starts from the last commit.
        let from_last_commit = action == LinesAction::Discard && entry.map(|entry| comparison(&entry, Section::All)).as_ref() == Some(compared);
        if current.as_ref() != Some(compared) && !from_last_commit {
            return Err(GitError::general("This file changed since its diff was shown. Look at it again and pick the lines once more."));
        }
        let worktree_mode = entry.map_or(0o100644, |entry| entry.worktree_mode);
        let path = &compared.path;
        match action {
            LinesAction::Stage => {
                let mode = match compared.old {
                    Side::Object { mode, .. } => mode,
                    _ => worktree_mode,
                };
                let oid = self.write_blob(diff.take(picks, Take::Make)).await?;
                self.set_index(path, Some((mode, oid))).await
            }
            LinesAction::Unstage => {
                let Side::Object { mode, .. } = compared.new else { unreachable!("checked above") };
                if compared.old == Side::Nothing && takes_everything(diff, picks) {
                    return self.set_index(path, None).await;
                }
                let oid = self.write_blob(diff.take(picks, Take::Undo)).await?;
                self.set_index(path, Some((mode, oid))).await
            }
            LinesAction::Discard => {
                let file = absolute(self.root(), path);
                if compared.old == Side::Nothing && takes_everything(diff, picks) {
                    let removed = file.clone();
                    return crate::fs::off_thread(move || crate::fs::remove_file(removed)).await.map_err(|error| GitError::general(format!("{} couldn't be removed: {error}", file.display())));
                }
                let oid = self.write_blob(diff.take(picks, Take::Undo)).await?;
                // Back to the form it has on disk: line endings, filters and encoding.
                let bytes = self.command().arg("cat-file").arg("--filters").arg({
                    let mut flag = std::ffi::OsString::from("--path=");
                    flag.push(to_os(path));
                    flag
                });
                let bytes = bytes.arg(oid.to_string()).run().await?.stdout;
                let written = file.clone();
                crate::fs::off_thread(move || crate::fs::write(written, bytes)).await.map_err(|error| GitError::general(format!("{} couldn't be written: {error}", file.display())))
            }
        }
    }

    /// Stores bytes as they are, without filters, since a diff's sides are already in the stored form.
    async fn write_blob(&self, bytes: Vec<u8>) -> GitResult<Oid> {
        let output = self.command().args(["hash-object", "-w", "--no-filters", "--stdin"]).stdin(bytes).text().await?;
        Oid::parse(output.trim().as_bytes()).ok_or_else(|| GitError::general(format!("git hash-object printed something Fran can't read: {}", output.trim())))
    }

    /// None takes the path out of the index.
    pub(crate) async fn set_index(&self, path: &[u8], object: Option<(u32, Oid)>) -> GitResult<()> {
        let mut line = match object {
            Some((mode, oid)) => format!("{mode:06o} {oid}\t").into_bytes(),
            None => format!("0 {}\t", "0".repeat(40)).into_bytes(),
        };
        line.extend_from_slice(path);
        line.push(0);
        self.command().args(["update-index", "-z", "--index-info"]).stdin(line).run().await?;
        Ok(())
    }
}

fn takes_everything(diff: &Diff, picks: &Picks) -> bool {
    let mut all = Picks::default();
    for change in &diff.changes {
        change.old.clone().for_each(|line| all.add_old(line));
        change.new.clone().for_each(|line| all.add_new(line));
    }
    all == *picks
}

async fn remove_files(checkout: &Checkout, paths: &[Vec<u8>]) -> GitResult<()> {
    for path in paths {
        let file = absolute(checkout.root(), path.strip_suffix(b"/").unwrap_or(path));
        let gone = file.clone();
        let removed = match crate::fs::off_thread(move || crate::fs::remove_any(gone)).await {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
        removed.map_err(|error| GitError::general(format!("{} couldn't be removed: {error}", file.display())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::Whitespace;
    use crate::diff::open::Diffs;
    use crate::diff::rows::{Mode, Options};
    use crate::testing::TestRepo;

    const OPTIONS: Options = Options { mode: Mode::Unified, context: 3, tab: 4, wrap: None };

    async fn open(repo: &TestRepo) -> Arc<Checkout> {
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        checkout
    }

    fn letters(checkout: &Checkout) -> Vec<String> {
        let row = |entry: crate::status::Entry<'_>| format!("{}{} {}", entry.staged as char, entry.unstaged as char, String::from_utf8_lossy(entry.path));
        checkout.snapshot().entries().map(row).collect()
    }

    #[tokio::test]
    async fn files_move_both_ways_also_before_the_first_commit() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("b.txt", "b\n");
        let checkout = open(&repo).await;
        checkout.stage(vec![b"a.txt".to_vec()]).await.unwrap();
        assert_eq!(letters(&checkout), ["A. a.txt", ".? b.txt"]);
        checkout.unstage(vec![b"a.txt".to_vec()]).await.unwrap();
        assert_eq!(letters(&checkout), [".? a.txt", ".? b.txt"]);

        repo.commit_all("first").await;
        repo.git(&["mv", "a.txt", "moved.txt"]).await;
        repo.remove("b.txt");
        checkout.refresh().await.unwrap();
        // Unstaging the new name of a rename brings both names back.
        checkout.unstage(vec![b"moved.txt".to_vec()]).await.unwrap();
        assert_eq!(letters(&checkout), [".D a.txt", ".D b.txt", ".? moved.txt"]);
        checkout.stage(vec![b"b.txt".to_vec()]).await.unwrap();
        assert_eq!(letters(&checkout), [".D a.txt", "D. b.txt", ".? moved.txt"]);
    }

    #[tokio::test]
    async fn ignoring_a_file_hides_only_that_file_even_with_pattern_characters_in_its_name() {
        let repo = TestRepo::new().await;
        repo.write(".gitignore", "target/");
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        // Unescaped, `[draft]` would be a set of letters and match `d notes.txt` too.
        repo.write("[draft] notes.txt", "x\n");
        repo.write("d notes.txt", "x\n");
        repo.write("logs/!old.txt", "x\n");
        repo.write("logs/kept.txt", "x\n");
        let checkout = open(&repo).await;

        checkout.ignore(vec![b"[draft] notes.txt".to_vec(), b"logs/!old.txt".to_vec()]).await.unwrap();
        assert_eq!(letters(&checkout), [".M .gitignore", ".? d notes.txt", ".? logs/kept.txt"]);
        assert!(std::fs::read_to_string(repo.dir().join(".gitignore")).unwrap().starts_with("target/\n/"));
        assert!(checkout.ignore(vec![b"a.txt".to_vec()]).await.is_err());
    }

    #[tokio::test]
    async fn staging_lines_leaves_the_rest_of_the_file_unstaged() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\r\ntwo\r\nthree\r\nfour\r\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "ONE\r\ntwo\r\nthree\r\nFOUR\r\n");
        let checkout = open(&repo).await;
        let diffs = Diffs::new(checkout.clone());
        let entry_comparison = comparison(&checkout.snapshot().find(b"a.txt").unwrap(), Section::Changes);
        let opened = diffs.open(&entry_comparison, Whitespace::Show, OPTIONS).await.unwrap();
        let (id, _) = opened.view.unwrap();
        let (compared, diff) = diffs.source(id).unwrap();
        let first = diff.changes[0].clone();
        let picks = Picks { old: vec![first.old.clone()], new: vec![first.new.clone()] };
        checkout.apply_lines(compared, diff, picks, LinesAction::Stage, None).await.unwrap();

        assert_eq!(letters(&checkout), ["MM a.txt"]);
        assert_eq!(repo.git(&["show", ":a.txt"]).await, "ONE\r\ntwo\r\nthree\r\nfour\r\n");
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "ONE\r\ntwo\r\nthree\r\nFOUR\r\n");
    }

    #[tokio::test]
    async fn discarding_lines_keeps_the_files_line_endings_and_a_copy() {
        let repo = TestRepo::new().await;
        repo.git(&["config", "core.autocrlf", "true"]).await;
        repo.write("a.txt", "one\r\ntwo\r\nthree\r\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "ONE\r\ntwo\r\nTHREE\r\n");
        let checkout = open(&repo).await;
        let diffs = Diffs::new(checkout.clone());
        let entry_comparison = comparison(&checkout.snapshot().find(b"a.txt").unwrap(), Section::Changes);
        let (id, _) = diffs.open(&entry_comparison, Whitespace::Show, OPTIONS).await.unwrap().view.unwrap();
        let (compared, diff) = diffs.source(id).unwrap();
        let last = diff.changes.last().unwrap().clone();
        let picks = Picks { old: vec![last.old.clone()], new: vec![last.new.clone()] };
        let keep = Arc::new(Discarded::new(repo.folder().join("discarded")));
        let step = checkout.apply_lines(compared, diff, picks, LinesAction::Discard, Some(keep.clone())).await.unwrap().unwrap();

        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "ONE\r\ntwo\r\nthree\r\n");
        let kept: Vec<_> = std::fs::read_dir(repo.folder().join("discarded")).unwrap().flatten().collect();
        assert_eq!(std::fs::read_to_string(kept[0].path().join("files").join("a.txt")).unwrap(), "ONE\r\ntwo\r\nTHREE\r\n");
        assert_eq!(step.label(), "discarding lines in a.txt");
        checkout.undo(step, keep).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "ONE\r\ntwo\r\nTHREE\r\n");
    }

    #[tokio::test]
    async fn a_line_staged_from_an_old_diff_is_refused_once_the_index_moved() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\ntwo\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "ONE\ntwo\n");
        let checkout = open(&repo).await;
        let diffs = Diffs::new(checkout.clone());
        let entry_comparison = comparison(&checkout.snapshot().find(b"a.txt").unwrap(), Section::Changes);
        let (id, _) = diffs.open(&entry_comparison, Whitespace::Show, OPTIONS).await.unwrap().view.unwrap();
        let (compared, diff) = diffs.source(id).unwrap();
        // Staged in a terminal meanwhile.
        repo.write("a.txt", "ONE\nTWO\n");
        repo.git(&["add", "a.txt"]).await;
        repo.write("a.txt", "ONE\ntwo\n");
        checkout.refresh().await.unwrap();
        let picks = Picks { old: vec![0..1], new: vec![0..1] };
        assert!(checkout.apply_lines(compared, diff, picks, LinesAction::Stage, None).await.is_err());
        assert_eq!(repo.git(&["show", ":a.txt"]).await, "ONE\nTWO\n");
    }

    #[tokio::test]
    async fn discarding_a_staged_new_file_removes_it_and_a_changed_one_goes_back_to_its_staged_version() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.write("new.txt", "new\n");
        repo.git(&["add", "new.txt"]).await;
        repo.write("a.txt", "staged\n");
        repo.git(&["add", "a.txt"]).await;
        repo.write("a.txt", "staged and more\n");
        repo.write("loose.txt", "x\n");
        let checkout = open(&repo).await;

        checkout.discard(vec![b"a.txt".to_vec(), b"loose.txt".to_vec()], false, None).await.unwrap();
        assert_eq!(letters(&checkout), ["M. a.txt", "A. new.txt"]);
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "staged\n");

        checkout.discard(vec![b"a.txt".to_vec(), b"new.txt".to_vec()], true, None).await.unwrap();
        assert!(letters(&checkout).is_empty());
        assert!(!repo.dir().join("new.txt").exists());
    }

    #[tokio::test]
    async fn a_conflict_from_a_stash_is_staged_once_its_markers_are_gone_and_a_deleted_side_waits() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "base\n");
        repo.write("b.txt", "base\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "stashed\n");
        repo.write("b.txt", "stashed\n");
        repo.git(&["stash", "--quiet"]).await;
        repo.write("a.txt", "committed\n");
        repo.remove("b.txt");
        repo.commit_all("second").await;
        assert!(repo.command().args(["stash", "pop", "--quiet"]).run().await.is_err());
        let checkout = open(&repo).await;
        assert_eq!(letters(&checkout), ["UU a.txt", "DU b.txt"]);

        // Markers still in: nothing happens.
        assert!(checkout.stage_resolved_conflicts().await.unwrap().is_empty());
        repo.write("a.txt", "committed and stashed\n");
        checkout.refresh().await.unwrap();
        assert_eq!(checkout.stage_resolved_conflicts().await.unwrap(), [b"a.txt".to_vec()]);
        assert_eq!(letters(&checkout), ["M. a.txt", "DU b.txt"]);
    }
}
