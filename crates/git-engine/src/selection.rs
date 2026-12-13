//! What goes into the next commit. Like GitHub Desktop, it's kept by Fran and not in git's index: every changed file is
//! in until it's taken out, and the index is only written when committing.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Serialize;

use crate::commit::{CommitOptions, Picked};
use crate::diff::open::{Compared, Diffs, comparison};
use crate::diff::stage::{Picks, Take, holds};
use crate::diff::text::Text;
use crate::diff::{Diff, Whitespace};
use crate::error::{GitError, GitResult};
use crate::oid::Oid;
use crate::paths::absolute;
use crate::status::{Kind, Section, Snapshot};
use crate::undo::Step;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Included {
    All,
    None,
    /// Some of its changed lines.
    Some,
}

#[derive(Debug, Clone, Default)]
pub struct Selection {
    /// Whole files taken out.
    off: HashSet<Vec<u8>>,
    /// Files with some lines taken out, with the diff from the last commit those lines are counted in.
    lines: HashMap<Vec<u8>, OffLines>,
}

#[derive(Debug, Clone)]
struct OffLines {
    diff: Arc<Diff>,
    off: Picks,
}

/// Whether two diffs are of the same two texts, so line numbers in one hold in the other.
fn same_texts(a: &Diff, b: &Diff) -> bool {
    std::ptr::eq(a, b) || (a.old.bytes() == b.old.bytes() && a.new.bytes() == b.new.bytes() && a.changes == b.changes)
}

fn every_changed_line(diff: &Diff) -> Picks {
    let mut all = Picks::default();
    for change in &diff.changes {
        change.old.clone().for_each(|line| all.add_old(line));
        change.new.clone().for_each(|line| all.add_new(line));
    }
    all
}

/// Carries the lines left out of one version of a file over to another, by content. A line of the last commit's
/// side keeps its number while that side is the same. A line on disk follows the file through a comparison of the two
/// versions on disk, so lines added above it move it down. `true` when a left out line was edited, so its new version
/// is in now. A left out line that was deleted or isn't changed anymore just goes. (GitHub Desktop keeps the numbers
/// and drops only the ones that aren't changed lines anymore, so a line added above shifts what's left out.)
fn carry(kept: &OffLines, diff: &Diff) -> (Picks, bool) {
    if kept.diff.old.bytes() != diff.old.bytes() {
        return (Picks::default(), !kept.off.is_empty());
    }
    let changed_old = |line: u32| diff.changes.iter().any(|change| change.old.contains(&line));
    let changed_new = |line: u32| diff.changes.iter().any(|change| change.new.contains(&line));
    let mut off = Picks::default();
    for line in kept.off.old.iter().flat_map(Clone::clone) {
        if changed_old(line) {
            off.add_old(line);
        }
    }
    if kept.off.new.is_empty() {
        return (off, false);
    }
    let between = Diff::compute(Text::new(kept.diff.new.bytes().to_vec()), Text::new(diff.new.bytes().to_vec()), Whitespace::Show);
    let mut edited = false;
    // The last change of the file on disk that's wholly before the line, as (old end, new end).
    let mut before = (0, 0);
    let mut changes = between.changes.iter().peekable();
    for line in kept.off.new.iter().flat_map(Clone::clone) {
        while let Some(change) = changes.next_if(|change| change.old.end <= line && !change.old.contains(&line)) {
            before = (change.old.end, change.new.end);
        }
        if let Some(change) = changes.peek().filter(|change| change.old.contains(&line)) {
            edited |= !change.new.is_empty();
            continue;
        }
        let moved = line - before.0 + before.1;
        if changed_new(moved) {
            off.add_new(moved);
        }
    }
    (off, edited)
}

/// The changed lines that aren't in `off`.
fn all_but(diff: &Diff, off: &Picks) -> Picks {
    let mut kept = Picks::default();
    for change in &diff.changes {
        change.old.clone().filter(|line| !holds(&off.old, *line)).for_each(|line| kept.add_old(line));
        change.new.clone().filter(|line| !holds(&off.new, *line)).for_each(|line| kept.add_new(line));
    }
    kept
}

impl Selection {
    pub fn included(&self, path: &[u8]) -> Included {
        if self.off.contains(path) {
            Included::None
        } else if self.lines.contains_key(path) {
            Included::Some
        } else {
            Included::All
        }
    }

    /// Puts whole files in or takes them out, dropping any lines picked in them.
    pub fn set(&mut self, paths: impl IntoIterator<Item = Vec<u8>>, included: bool) {
        for path in paths {
            self.lines.remove(&path);
            if included {
                self.off.remove(&path);
            } else {
                self.off.insert(path);
            }
        }
    }

    /// The changed lines of this diff of the path that are taken out. Lines left out of another version of the file are
    /// carried over by content, and `true` says one of them was edited, so its new version is in.
    pub fn off_lines(&mut self, path: &[u8], diff: &Arc<Diff>) -> (Picks, bool) {
        if self.off.contains(path) {
            return (every_changed_line(diff), false);
        }
        match self.lines.get(path) {
            Some(kept) if same_texts(&kept.diff, diff) => (kept.off.clone(), false),
            Some(kept) => {
                let (off, edited) = carry(kept, diff);
                self.keep(path, diff.clone(), off.clone());
                (off, edited)
            }
            None => (Picks::default(), false),
        }
    }

    /// Lines left out of a version of the file. None left is the whole file in, all of them the whole file out.
    fn keep(&mut self, path: &[u8], diff: Arc<Diff>, off: Picks) {
        if off.is_empty() {
            self.set([path.to_vec()], true);
        } else if off == every_changed_line(&diff) {
            self.set([path.to_vec()], false);
        } else {
            self.off.remove(path);
            self.lines.insert(path.to_vec(), OffLines { diff, off });
        }
    }

    /// Puts the picked lines in or takes them out, and says what's left of the file.
    pub fn set_lines(&mut self, path: &[u8], diff: Arc<Diff>, picks: &Picks, included: bool) -> Included {
        let (current, _) = self.off_lines(path, &diff);
        let mut off = Picks::default();
        for change in &diff.changes {
            for line in change.old.clone() {
                if if holds(&picks.old, line) { !included } else { holds(&current.old, line) } {
                    off.add_old(line);
                }
            }
            for line in change.new.clone() {
                if if holds(&picks.new, line) { !included } else { holds(&current.new, line) } {
                    off.add_new(line);
                }
            }
        }
        self.keep(path, diff, off);
        self.included(path)
    }

    /// The choices for one path, to work on without holding the whole selection, since carrying lines over compares
    /// two versions of the file.
    pub fn of(&self, path: &[u8]) -> Selection {
        let mut one = Selection::default();
        if self.off.contains(path) {
            one.off.insert(path.to_vec());
        }
        if let Some(kept) = self.lines.get(path) {
            one.lines.insert(path.to_vec(), kept.clone());
        }
        one
    }

    /// Puts back what was worked on from `of`, unless the path's choices changed here meanwhile. False then.
    pub fn put_back(&mut self, path: &[u8], before: &Selection, after: Selection) -> bool {
        let same_line_choices = match (self.lines.get(path), before.lines.get(path)) {
            (None, None) => true,
            (Some(now), Some(then)) => Arc::ptr_eq(&now.diff, &then.diff) && now.off == then.off,
            _ => false,
        };
        if self.off.contains(path) != before.off.contains(path) || !same_line_choices {
            return false;
        }
        self.off.remove(path);
        self.lines.remove(path);
        self.off.extend(after.off);
        self.lines.extend(after.lines);
        true
    }

    /// Forgets files that aren't changed anymore, so one that changes again starts out in.
    pub fn keep_only(&mut self, snapshot: &Snapshot) {
        self.off.retain(|path| snapshot.find(path).is_some());
        self.lines.retain(|path, _| snapshot.find(path).is_some());
    }

    /// After a commit, what's left of a file whose lines were picked starts out in again.
    pub fn committed(&mut self) {
        self.lines.clear();
    }

    /// How many rows of the list are in, wholly or partly, and how many partly.
    pub fn counts(&self, snapshot: &Snapshot) -> (usize, usize) {
        let all = snapshot.section_len(Section::All);
        let rows = || snapshot.rows(Section::All, 0, usize::MAX);
        let off = rows().filter(|entry| self.off.contains(entry.path)).count();
        let some = rows().filter(|entry| self.lines.contains_key(entry.path)).count();
        (all - off, some)
    }
}

/// Commits what the selection holds: whole files as they are on disk, and for files with lines taken out, the last
/// commit's version with only the other lines changed. `printed` gets each line git and its hooks print.
pub async fn commit_selected(diffs: &Diffs, options: CommitOptions, selection: &Selection, printed: impl FnMut(&str) + Send + 'static) -> GitResult<(Oid, Step)> {
    let checkout = diffs.checkout().clone();
    let snapshot = checkout.snapshot();
    let mut picked = Picked::default();
    for entry in snapshot.rows(Section::All, 0, usize::MAX) {
        let path = entry.path.to_vec();
        let in_last_commit = match entry.kind {
            Kind::Unmerged([_, ours, _]) => ours.mode != 0,
            _ => entry.head.mode != 0,
        };
        match selection.included(&path) {
            Included::None => continue,
            // A new file deleted since the list was read is in neither, and git would refuse its name.
            Included::All if !in_last_commit && crate::fs::symlink_metadata(absolute(checkout.root(), &path)).is_err() => {}
            Included::All => picked.whole.push(path),
            Included::Some => {
                let Some(kept) = selection.lines.get(&path) else { continue };
                let shown = String::from_utf8_lossy(&path).into_owned();
                let changed = || GitError::general(format!("A line you left out of {shown} was edited since. Look at the file again before committing."));
                let Compared::Text { diff, .. } = diffs.compare(&comparison(&entry, Section::All), Whitespace::Show).await? else {
                    return Err(changed());
                };
                // The file may have changed since its lines were picked. Untouched ones are carried over, and an
                // edited one stops the commit, since its new version wasn't seen.
                let off = if same_texts(&kept.diff, &diff) {
                    kept.off.clone()
                } else {
                    let (off, edited) = carry(kept, &diff);
                    if edited {
                        return Err(changed());
                    }
                    off
                };
                let mode = if entry.worktree_mode != 0 { entry.worktree_mode } else { entry.head.mode };
                picked.parts.push((path, mode, diff.take(&all_but(&diff, &off), Take::Make)));
            }
        }
        // A rename's old name is in the last commit and has to leave it.
        if let Some(original) = entry.original {
            picked.whole.push(original.to_vec());
        }
    }
    checkout.commit_telling(options, picked, printed).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Checkout;
    use crate::testing::TestRepo;

    fn message(text: &str) -> CommitOptions {
        CommitOptions { message: text.into(), amend: false, sign_off: false, skip_hooks: false }
    }

    async fn diff_of(diffs: &Diffs, path: &str) -> Arc<Diff> {
        let snapshot = diffs.checkout().snapshot();
        match diffs.compare(&comparison(&snapshot.find(path.as_bytes()).unwrap(), Section::All), Whitespace::Show).await.unwrap() {
            Compared::Text { diff, .. } => diff,
            _ => panic!("{path} isn't text"),
        }
    }

    #[tokio::test]
    async fn only_what_is_checked_is_committed_and_the_index_of_the_rest_is_left_alone() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.write("kept.txt", "kept\n");
        repo.write("gone.txt", "gone\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "one\ntwo changed\nthree\nfour\n");
        repo.write("kept.txt", "staged in a terminal\n");
        repo.git(&["add", "kept.txt"]).await;
        repo.remove("gone.txt");
        repo.write("new/file.txt", "new\n");
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let diffs = Diffs::new(checkout.clone());

        let mut selection = Selection::default();
        selection.set([b"kept.txt".to_vec()], false);
        // Leave out the line that was added at the end.
        let diff = diff_of(&diffs, "a.txt").await;
        let mut four = Picks::default();
        four.add_new(3);
        assert_eq!(selection.set_lines(b"a.txt", diff.clone(), &four, false), Included::Some);
        commit_selected(&diffs, message("second"), &selection, |_| {}).await.unwrap();

        assert_eq!(repo.git(&["show", "HEAD:a.txt"]).await, "one\ntwo changed\nthree\n");
        assert_eq!(repo.git(&["show", "HEAD:new/file.txt"]).await, "new\n");
        assert!(repo.command().args(["cat-file", "-e", "HEAD:gone.txt"]).run().await.is_err());
        assert_eq!(repo.git(&["show", "HEAD:kept.txt"]).await, "kept\n");
        // What was staged in the terminal and left out stays staged, the rest of a.txt waits on disk.
        let rows: Vec<String> = checkout.snapshot().entries().map(|entry| format!("{}{} {}", entry.staged as char, entry.unstaged as char, String::from_utf8_lossy(entry.path))).collect();
        assert_eq!(rows, [".M a.txt", "M. kept.txt"]);
        assert!(!std::fs::read_dir(repo.dir().join(".git")).unwrap().flatten().any(|item| item.file_name().to_string_lossy().starts_with("index.fran-")));
    }

    #[test]
    fn work_on_one_file_never_overwrites_a_change_made_to_it_meanwhile() {
        let mut selection = Selection::default();
        let before = selection.of(b"a.txt");
        let mut after = before.clone();
        after.set([b"a.txt".to_vec()], false);
        // Another file changing meanwhile is fine.
        selection.set([b"b.txt".to_vec()], false);
        assert!(selection.put_back(b"a.txt", &before, after));
        assert_eq!((selection.included(b"a.txt"), selection.included(b"b.txt")), (Included::None, Included::None));

        let before = selection.of(b"a.txt");
        selection.set([b"a.txt".to_vec()], true);
        assert!(!selection.put_back(b"a.txt", &before, before.clone()));
        assert_eq!(selection.included(b"a.txt"), Included::All);
    }

    fn new_lines(lines: &[u32]) -> Picks {
        let mut picks = Picks::default();
        lines.iter().for_each(|line| picks.add_new(*line));
        picks
    }

    #[tokio::test]
    async fn left_out_lines_follow_their_content_through_edits_and_an_edited_one_comes_back_in() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\nfive\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "one\ndebug\nthree\nfive\nlog\n");
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let diffs = Diffs::new(checkout.clone());
        let mut selection = Selection::default();
        // Leave out "debug" and "log".
        selection.set_lines(b"a.txt", diff_of(&diffs, "a.txt").await, &new_lines(&[1, 4]), false);

        // Lines added above move them down, and a commit made before the diff is opened again takes the same lines.
        repo.write("a.txt", "zero\none\ndebug\nthree\nfive\nlog\n");
        commit_selected(&diffs, message("second"), &selection, |_| {}).await.unwrap();
        assert_eq!(repo.git(&["show", "HEAD:a.txt"]).await, "zero\none\nthree\nfive\n");
        selection.committed();

        repo.write("a.txt", "one\nfive\n");
        repo.commit_all("back").await;
        repo.write("a.txt", "one\ndebug\nthree\nfive\nlog\n");
        checkout.refresh().await.unwrap();
        selection.set_lines(b"a.txt", diff_of(&diffs, "a.txt").await, &new_lines(&[1, 4]), false);
        // A left out line deleted on disk just goes, the other stays out where it moved to.
        repo.write("a.txt", "one\nthree\nfive\nlog\n");
        assert_eq!(selection.off_lines(b"a.txt", &diff_of(&diffs, "a.txt").await), (new_lines(&[3]), false));
        // An edited one is in again, and a commit that hasn't seen that is refused.
        repo.write("a.txt", "one\nthree\nfive\nlog more\n");
        let error = commit_selected(&diffs, message("third"), &selection, |_| {}).await.unwrap_err();
        assert!(error.message.contains("was edited since"), "{}", error.message);
        assert_eq!(selection.off_lines(b"a.txt", &diff_of(&diffs, "a.txt").await), (Picks::default(), true));
        assert_eq!(selection.included(b"a.txt"), Included::All);

        // Taking every changed line out is the same as taking the file out.
        let diff = diff_of(&diffs, "a.txt").await;
        assert_eq!(selection.set_lines(b"a.txt", diff, &new_lines(&[1, 3]), false), Included::None);
    }

    #[tokio::test]
    async fn discarding_lines_in_fran_keeps_what_else_was_left_out() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\nfive\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "one\ndebug\nthree\nfive\nlog\n");
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let diffs = Diffs::new(checkout.clone());
        let mut selection = Selection::default();
        let diff = diff_of(&diffs, "a.txt").await;
        selection.set_lines(b"a.txt", diff.clone(), &new_lines(&[4]), false);

        // Throw "debug" away, which was in.
        let compared = comparison(&checkout.snapshot().find(b"a.txt").unwrap(), Section::All);
        checkout.apply_lines(compared, diff, new_lines(&[1]), crate::staging::LinesAction::Discard, None).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "one\nthree\nfive\nlog\n");
        assert_eq!(selection.off_lines(b"a.txt", &diff_of(&diffs, "a.txt").await), (new_lines(&[3]), false));
    }

    #[tokio::test]
    async fn a_conflict_with_its_markers_still_in_is_refused_and_a_resolved_one_commits_the_merge() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "base\n");
        repo.commit_all("first").await;
        repo.git(&["checkout", "--quiet", "-b", "other"]).await;
        repo.write("a.txt", "theirs\n");
        repo.commit_all("theirs").await;
        repo.git(&["checkout", "--quiet", "-"]).await;
        repo.write("a.txt", "ours\n");
        repo.commit_all("ours").await;
        assert!(repo.command().args(["merge", "--quiet", "other"]).run().await.is_err());
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let diffs = Diffs::new(checkout.clone());

        let error = commit_selected(&diffs, message("merge"), &Selection::default(), |_| {}).await.unwrap_err();
        assert!(error.message.contains("conflict markers"), "{}", error.message);
        repo.write("a.txt", "both\n");
        checkout.refresh().await.unwrap();
        commit_selected(&diffs, message("merge"), &Selection::default(), |_| {}).await.unwrap();
        assert_eq!(repo.git(&["show", "HEAD:a.txt"]).await, "both\n");
        assert_eq!(repo.git(&["show", "-s", "--format=%P", "HEAD"]).await.split_whitespace().count(), 2);
        assert!(checkout.snapshot().is_empty());
    }
}
