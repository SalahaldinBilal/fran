//! Stashes: listing, making, applying, dropping, and reading what's in one. Every call names a stash by its commit id,
//! since `stash@{n}` moves when one is made in a terminal. Only dropping needs the position, and it's looked up in the
//! write turn right before.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::diff::sides::Side;
use crate::error::{GitError, GitResult};
use crate::history::{CommitFile, CommitFiles, RENAME_LIMIT, Renames};
use crate::oid::Oid;
use crate::paths::{absolute, nul_list, to_os};
use crate::undo::Step;

const SEPARATOR: char = '\u{1f}';
const DESKTOP_PREFIX: &str = "!!GitHub_Desktop<";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StashInfo {
    pub id: String,
    /// What it was named, or git's own "WIP" line when it wasn't. Empty for one GitHub Desktop made.
    pub message: String,
    /// The branch it was made on. None on a detached HEAD.
    pub branch: Option<String>,
    /// Seconds since 1970.
    pub created_at: i64,
    pub files: u32,
    /// Holds files that weren't tracked.
    pub untracked: bool,
    /// Made by GitHub Desktop, which keeps one per branch.
    pub by_desktop: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewStash {
    pub message: Option<String>,
    /// Only these, None for every change.
    pub paths: Option<Vec<Vec<u8>>>,
    #[serde(default)]
    pub untracked: bool,
    /// Ignored files too, which takes untracked ones as well.
    #[serde(default)]
    pub ignored: bool,
}

/// What applying a stash would run into.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StashCheck {
    /// Files both the stash and the last commit changed, left with conflict markers.
    pub conflicts: Vec<String>,
    /// Files changed here that the stash changes too. Git refuses to apply over them.
    pub overwritten: Vec<String>,
    /// Untracked files in the stash that are on disk already. Git refuses those too.
    pub existing: Vec<String>,
}

/// `On main: message`, `WIP on main: 1a2b3c4 subject`, or `On main: !!GitHub_Desktop<main>`.
pub(crate) fn parse_subject(subject: &str) -> (Option<String>, String, bool) {
    let rest = subject.strip_prefix("WIP on ").or_else(|| subject.strip_prefix("On ")).unwrap_or(subject);
    let (branch, message) = match rest.split_once(": ") {
        Some((branch, message)) => (Some(branch.to_string()).filter(|branch| branch != "(no branch)"), message.to_string()),
        None => (None, rest.to_string()),
    };
    match message.strip_prefix(DESKTOP_PREFIX).and_then(|inner| inner.strip_suffix('>')) {
        Some(desktop) => (Some(desktop.to_string()), String::new(), true),
        None => (branch, message, false),
    }
}

fn checked_id(id: &str) -> GitResult<String> {
    Oid::parse(id.as_bytes()).map(|oid| oid.to_string()).ok_or_else(|| GitError::general(format!("\"{id}\" isn't a stash")))
}

fn shown(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn names(output: &[u8]) -> Vec<Vec<u8>> {
    output.split(|byte| *byte == 0).filter(|name| !name.is_empty()).map(<[u8]>::to_vec).collect()
}

impl Checkout {
    /// Newest first, like `git stash list`.
    pub async fn stashes(self: &Arc<Self>) -> GitResult<Vec<StashInfo>> {
        if self.commit_of("refs/stash").await.is_none() {
            return Ok(Vec::new());
        }
        let format = format!("--format=%H{SEPARATOR}%P{SEPARATOR}%ct{SEPARATOR}%gs");
        let output = self.command().args(["log", "-g", "-z", &format, "refs/stash", "--"]).background().text().await?;
        let mut found = Vec::new();
        for record in output.split('\0').filter(|record| !record.trim().is_empty()) {
            let mut parts = record.trim_start_matches('\n').splitn(4, SEPARATOR);
            let (Some(id), Some(parents), Some(created_at), Some(subject)) = (parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
            let parents: Vec<String> = parents.split_whitespace().map(str::to_string).collect();
            let (branch, message, by_desktop) = parse_subject(subject);
            found.push((id.to_string(), parents, created_at.parse().unwrap_or(0), branch, message, by_desktop));
        }
        // Counting runs for every stash at once, since each is a git of its own.
        let mut counting = tokio::task::JoinSet::new();
        for (at, (id, parents, ..)) in found.iter().enumerate() {
            let (checkout, id, parents) = (self.clone(), id.clone(), parents.clone());
            counting.spawn(async move { (at, checkout.stash_paths(&id, &parents).await.map(|paths| paths.len() as u32).unwrap_or(0)) });
        }
        let mut counts = vec![0; found.len()];
        while let Some(Ok((at, count))) = counting.join_next().await {
            counts[at] = count;
        }
        Ok(found
            .into_iter()
            .zip(counts)
            .map(|((id, parents, created_at, branch, message, by_desktop), files)| StashInfo { id, untracked: parents.len() > 2, message, branch, created_at, files, by_desktop })
            .collect())
    }

    async fn parents_of(&self, id: &str) -> GitResult<Vec<String>> {
        let line = self.command().args(["rev-list", "--parents", "--max-count=1", "--end-of-options", id, "--"]).background().text().await?;
        let mut parts = line.split_whitespace().skip(1).map(str::to_string).collect::<Vec<_>>();
        if parts.len() < 2 {
            parts.clear();
        }
        if parts.is_empty() {
            return Err(GitError::general(format!("{} isn't a stash", &id[..id.len().min(7)])));
        }
        Ok(parts)
    }

    /// Every path the stash holds, tracked and untracked.
    async fn stash_paths(&self, id: &str, parents: &[String]) -> GitResult<BTreeSet<Vec<u8>>> {
        let first = parents.first().ok_or_else(|| GitError::general("This stash has no commit it was made on"))?;
        let tracked = self.command().args(["diff-tree", "-r", "-z", "--name-only", "--no-renames", "--no-ext-diff", "--no-textconv", first, id]).background().run().await?;
        let mut paths: BTreeSet<Vec<u8>> = names(&tracked.stdout).into_iter().collect();
        if let Some(untracked) = parents.get(2) {
            paths.extend(self.untracked_in(untracked).await?);
        }
        Ok(paths)
    }

    async fn untracked_in(&self, commit: &str) -> GitResult<Vec<Vec<u8>>> {
        let listed = self.command().args(["ls-tree", "-r", "-z", "--name-only", "--end-of-options", commit]).background().run().await?;
        Ok(names(&listed.stdout))
    }

    /// The files a stash changed against the commit it was made on, then the untracked files it holds as added.
    pub async fn stash_files(&self, id: &str) -> GitResult<CommitFiles> {
        let id = checked_id(id)?;
        let parents = self.parents_of(&id).await?;
        let mut files = self.commit_files(&id, Renames::UpTo(RENAME_LIMIT)).await?;
        if let Some(untracked) = parents.get(2) {
            let listed = self.command().args(["ls-tree", "-r", "-z", "--end-of-options", untracked]).background().run().await?;
            for entry in listed.stdout.split(|byte| *byte == 0).filter(|entry| !entry.is_empty()) {
                let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else { continue };
                let mut head = entry[..tab].split(|byte| *byte == b' ');
                let (Some(mode), Some(_), Some(oid)) = (head.next(), head.next(), head.next()) else { continue };
                let (Some(mode), Some(oid)) = (std::str::from_utf8(mode).ok().and_then(|mode| u32::from_str_radix(mode, 8).ok()), Oid::parse(oid)) else { continue };
                files.files.push(CommitFile { path: entry[tab + 1..].to_vec(), original: None, status: b'A', old: Side::Nothing, new: Side::Object { oid, mode } });
            }
            files.files.sort_by(|a, b| a.path.cmp(&b.path));
        }
        Ok(files)
    }

    /// The stash's changes as a patch that `git apply` takes, untracked files included. `paths` limits it.
    pub async fn stash_patch(&self, id: &str, paths: Option<&[Vec<u8>]>) -> GitResult<Vec<u8>> {
        let id = checked_id(id)?;
        let parents = self.parents_of(&id).await?;
        let limited = |command: crate::run::GitCommand| match paths {
            Some(paths) => command.arg("--").args(paths.iter().map(|path| to_os(path))).env("GIT_LITERAL_PATHSPECS", "1"),
            None => command,
        };
        let diff = ["--binary", "--full-index", "--no-ext-diff", "--no-textconv", "--no-color"];
        let tracked = limited(self.command().args(["diff-tree", "-p", "-r"]).args(diff).arg(&parents[0]).arg(&id)).background().run().await?;
        let mut patch = tracked.stdout;
        if let Some(untracked) = parents.get(2) {
            let added = limited(self.command().args(["diff-tree", "-p", "-r", "--root"]).args(diff).arg(untracked)).background().run().await?;
            // A root commit's diff starts with its id, which isn't part of a patch.
            let body = added.stdout.iter().position(|byte| *byte == b'\n').map_or(&added.stdout[..], |end| &added.stdout[end + 1..]);
            patch.extend_from_slice(body);
        }
        Ok(patch)
    }

    /// What applying would run into, so the window can say which files before anything changes.
    pub async fn check_stash(&self, id: &str) -> GitResult<StashCheck> {
        let id = checked_id(id)?;
        let parents = self.parents_of(&id).await?;
        let mut check = StashCheck::default();
        if self.commit_of("HEAD").await.is_some() {
            let merged = self
                .command()
                .args(["merge-tree", "--write-tree", "-z", "--name-only", "--no-messages"])
                .arg(format!("--merge-base={}", parents[0]))
                .args(["HEAD", &id])
                .background()
                .output()
                .await?;
            if merged.status.code() == Some(1) {
                let mut parts = merged.stdout.split(|byte| *byte == 0).skip(1);
                check.conflicts = parts.by_ref().take_while(|name| !name.is_empty()).map(shown).collect::<BTreeSet<_>>().into_iter().collect();
            } else if !merged.status.success() {
                return Err(merged.error());
            }
        }
        let tracked = self.command().args(["diff-tree", "-r", "-z", "--name-only", "--no-renames", &parents[0], &id]).background().run().await?;
        let snapshot = self.snapshot();
        check.overwritten = names(&tracked.stdout).into_iter().filter(|path| snapshot.find(path).is_some()).map(|path| shown(&path)).collect();
        if let Some(untracked) = parents.get(2) {
            check.existing = self.untracked_in(untracked).await?.into_iter().filter(|path| crate::fs::symlink_metadata(absolute(self.root(), path)).is_ok()).map(|path| shown(&path)).collect();
        }
        Ok(check)
    }

    /// The new stash's id, None when there was nothing to stash.
    pub async fn stash(self: &Arc<Self>, new: NewStash) -> GitResult<Option<String>> {
        if new.paths.as_ref().is_some_and(Vec::is_empty) {
            return Ok(None);
        }
        self.write(move |checkout| async move {
            let before = checkout.commit_of("refs/stash").await;
            let mut command = checkout.command().args(["stash", "push", "--quiet"]);
            if new.ignored {
                command = command.arg("--all");
            } else if new.untracked {
                command = command.arg("--include-untracked");
            }
            if let Some(message) = new.message.as_deref().map(str::trim).filter(|message| !message.is_empty()) {
                command = command.arg("--message").arg(message);
            }
            if let Some(paths) = &new.paths {
                command = command.args(["--pathspec-from-file=-", "--pathspec-file-nul"]).env("GIT_LITERAL_PATHSPECS", "1").stdin(nul_list(paths.iter().map(Vec::as_slice)));
            }
            command.run().await?;
            let after = checkout.commit_of("refs/stash").await;
            Ok(after.filter(|after| before.as_ref() != Some(after)))
        })
        .await
    }

    /// Puts the stash's changes into the files, and with `drop` takes the stash away once that went without conflicts.
    /// A conflict leaves markers in the files and keeps the stash, like `git stash pop`.
    pub async fn apply_stash(self: &Arc<Self>, id: String, drop: bool) -> GitResult<()> {
        let id = checked_id(&id)?;
        self.write(move |checkout| async move {
            let applied = checkout.command().args(["stash", "apply", "--quiet", &id]).output().await?;
            if !applied.status.success() {
                let conflicted = checkout.command().args(["diff", "--name-only", "--diff-filter=U"]).text().await.unwrap_or_default();
                if conflicted.trim().is_empty() {
                    return Err(applied.error());
                }
                let files: Vec<&str> = conflicted.lines().collect();
                let kept = if drop { " The stash is kept." } else { "" };
                return Err(GitError::general(format!("Applied with conflicts in {}.{kept}", files.join(", "))));
            }
            if drop {
                checkout.drop_by_id(&id).await?;
            }
            Ok(())
        })
        .await
    }

    /// Only these files of the stash, put on top of what's there. Refused when one of them doesn't take it cleanly.
    pub async fn apply_stash_files(self: &Arc<Self>, id: String, paths: Vec<Vec<u8>>) -> GitResult<()> {
        let patch = self.stash_patch(&id, Some(&paths)).await?;
        if patch.is_empty() {
            return Err(GitError::general("The stash doesn't change these files"));
        }
        self.write(move |checkout| async move {
            checkout.command().args(["apply", "--whitespace=nowarn", "-"]).stdin(patch).run().await.map_err(|error| {
                let what = match paths.as_slice() {
                    [one] => shown(one),
                    many => format!("{} files", many.len()),
                };
                GitError::general(format!("The stash's changes to {what} don't fit what's there now. {}", error.message))
            })?;
            Ok(())
        })
        .await
    }

    pub async fn drop_stash(self: &Arc<Self>, id: String) -> GitResult<Step> {
        let id = checked_id(&id)?;
        self.write(move |checkout| async move {
            let message = checkout.drop_by_id(&id).await?;
            Ok(Step::DropStash { id, message })
        })
        .await
    }

    /// Keeps the stash under another name. It moves to the top of the list, since git only adds to the top.
    pub async fn rename_stash(self: &Arc<Self>, id: String, message: String) -> GitResult<()> {
        let id = checked_id(&id)?;
        let message = message.trim().to_string();
        if message.is_empty() {
            return Err(GitError::general("Give the stash a name"));
        }
        self.write(move |checkout| async move {
            let old = checkout.drop_by_id(&id).await?;
            let branch = parse_subject(&old).0;
            let line = match branch {
                Some(branch) => format!("On {branch}: {message}"),
                None => message,
            };
            checkout.store_stash(&id, &line).await
        })
        .await
    }

    /// A new branch from the commit the stash was made on, with the stash applied there and then dropped.
    pub async fn stash_to_branch(self: &Arc<Self>, id: String, name: String) -> GitResult<()> {
        let id = checked_id(&id)?;
        let name = name.trim().to_string();
        if name.is_empty() || name.starts_with('-') {
            return Err(GitError::general(format!("\"{name}\" can't be a branch name")));
        }
        self.command().args(["check-ref-format", "--branch", &name]).run().await.map_err(|_| GitError::general(format!("\"{name}\" can't be a branch name")))?;
        self.write(move |checkout| async move {
            let _switching = checkout.switching();
            let at = checkout.stash_position(&id).await?;
            checkout.command().args(["stash", "branch", &name, &format!("stash@{{{at}}}")]).run().await?;
            Ok(())
        })
        .await
    }

    async fn stash_position(&self, id: &str) -> GitResult<usize> {
        let listed = self.command().args(["log", "-g", "--format=%H", "refs/stash", "--"]).text().await.unwrap_or_default();
        listed.lines().position(|line| line.trim() == id).ok_or_else(|| GitError::general("This stash isn't there anymore"))
    }

    /// Returns the line it was listed with, to put it back with.
    async fn drop_by_id(&self, id: &str) -> GitResult<String> {
        let listed = self.command().args(["log", "-g", "--format=%H %gs", "refs/stash", "--"]).text().await.unwrap_or_default();
        let (at, line) = listed
            .lines()
            .enumerate()
            .find_map(|(at, line)| line.split_once(' ').filter(|(found, _)| *found == id).map(|(_, subject)| (at, subject.to_string())))
            .ok_or_else(|| GitError::general("This stash isn't there anymore"))?;
        self.command().args(["stash", "drop", "--quiet", &format!("stash@{{{at}}}")]).run().await?;
        Ok(line)
    }

    pub(crate) async fn store_stash(&self, id: &str, line: &str) -> GitResult<()> {
        self.command().args(["stash", "store", "--quiet", "--message", line, id]).run().await?;
        Ok(())
    }

    /// Dropping again, for Redo. Refused when it isn't in the list anymore.
    pub(crate) async fn drop_stash_again(&self, id: &str) -> GitResult<String> {
        self.drop_by_id(id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discarded::Discarded;
    use crate::testing::TestRepo;

    async fn open(repo: &TestRepo) -> Arc<Checkout> {
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        checkout
    }

    fn read(repo: &TestRepo, path: &str) -> String {
        std::fs::read_to_string(repo.dir().join(path)).unwrap_or_default()
    }

    #[test]
    fn stash_lines_give_branch_and_name() {
        assert_eq!(parse_subject("On main: try the parser"), (Some("main".into()), "try the parser".into(), false));
        assert_eq!(parse_subject("WIP on feature/x: 1a2b3c4 Fix it"), (Some("feature/x".into()), "1a2b3c4 Fix it".into(), false));
        assert_eq!(parse_subject("WIP on (no branch): 1a2b3c4 Fix it"), (None, "1a2b3c4 Fix it".into(), false));
        assert_eq!(parse_subject("On main: !!GitHub_Desktop<feature/y>"), (Some("feature/y".into()), String::new(), true));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stash_with_untracked_files_is_listed_shown_and_popped_by_its_id_after_a_newer_one_was_made() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("b.txt", "b\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "a changed\n");
        repo.write("new/file.txt", "new\n");
        let checkout = open(&repo).await;

        let first = checkout.stash(NewStash { message: Some("try the parser".into()), paths: None, untracked: true, ignored: false }).await.unwrap().unwrap();
        assert!(checkout.snapshot().is_empty());
        let listed = checkout.stashes().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].message.as_str(), listed[0].branch.as_deref(), listed[0].files, listed[0].untracked), ("try the parser", Some("main"), 2, true));

        let files: Vec<(u8, String)> = checkout.stash_files(&first).await.unwrap().files.iter().map(|file| (file.status, shown(&file.path))).collect();
        assert_eq!(files, [(b'M', "a.txt".to_string()), (b'A', "new/file.txt".to_string())]);
        let patch = String::from_utf8(checkout.stash_patch(&first, None).await.unwrap()).unwrap();
        assert!(patch.contains("+a changed") && patch.contains("+new"), "{patch}");

        // A newer stash made in a terminal moves the first to stash@{1}. Popping by id still takes the right one.
        repo.write("b.txt", "b changed\n");
        repo.git(&["stash", "push", "--quiet", "--message", "made in a terminal"]).await;
        checkout.apply_stash(first.clone(), true).await.unwrap();
        assert_eq!((read(&repo, "a.txt"), read(&repo, "new/file.txt"), read(&repo, "b.txt")), ("a changed\n".into(), "new\n".into(), "b\n".into()));
        let left: Vec<String> = checkout.stashes().await.unwrap().into_iter().map(|stash| stash.message).collect();
        assert_eq!(left, ["made in a terminal"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_the_files_asked_for_are_stashed_and_a_single_file_is_applied_alone() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("b.txt", "b\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "a changed\n");
        repo.write("b.txt", "b changed\n");
        let checkout = open(&repo).await;

        let id = checkout.stash(NewStash { message: None, paths: Some(vec![b"a.txt".to_vec(), b"b.txt".to_vec()]), untracked: false, ignored: false }).await.unwrap().unwrap();
        assert!(checkout.stash(NewStash { message: None, paths: None, untracked: false, ignored: false }).await.unwrap().is_none(), "nothing left to stash");
        checkout.apply_stash_files(id.clone(), vec![b"b.txt".to_vec()]).await.unwrap();
        assert_eq!((read(&repo, "a.txt"), read(&repo, "b.txt")), ("a\n".into(), "b changed\n".into()));

        // A file edited since doesn't take the stash's version over it.
        repo.write("a.txt", "edited here\n");
        assert!(checkout.apply_stash_files(id, vec![b"a.txt".to_vec()]).await.is_err());
        assert_eq!(read(&repo, "a.txt"), "edited here\n");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_check_names_conflicts_local_changes_in_the_way_and_untracked_files_already_there() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.write("b.txt", "b\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "one\nstashed\nthree\n");
        repo.write("b.txt", "b stashed\n");
        repo.write("new.txt", "stashed\n");
        let checkout = open(&repo).await;
        let id = checkout.stash(NewStash { message: Some("work".into()), paths: None, untracked: true, ignored: false }).await.unwrap().unwrap();
        let check = checkout.check_stash(&id).await.unwrap();
        assert!(check.conflicts.is_empty() && check.overwritten.is_empty() && check.existing.is_empty(), "{check:?}");

        repo.write("a.txt", "one\ncommitted\nthree\n");
        repo.commit_all("second").await;
        repo.write("b.txt", "b edited here\n");
        repo.write("new.txt", "made here\n");
        checkout.refresh().await.unwrap();
        let check = checkout.check_stash(&id).await.unwrap();
        assert_eq!((check.conflicts, check.overwritten, check.existing), (vec!["a.txt".to_string()], vec!["b.txt".to_string()], vec!["new.txt".to_string()]));

        // Popping into a conflict keeps the stash.
        repo.remove("new.txt");
        repo.write("b.txt", "b\n");
        checkout.refresh().await.unwrap();
        let error = checkout.apply_stash(id.clone(), true).await.unwrap_err();
        assert!(error.message.contains("conflicts in a.txt"), "{}", error.message);
        assert_eq!(checkout.stashes().await.unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dropped_stash_comes_back_on_undo_and_a_renamed_one_keeps_its_branch() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "a changed\n");
        let checkout = open(&repo).await;
        let id = checkout.stash(NewStash { message: Some("keep me".into()), paths: None, untracked: false, ignored: false }).await.unwrap().unwrap();

        let dropped = checkout.drop_stash(id.clone()).await.unwrap();
        assert_eq!(dropped.label(), "dropping stash \"keep me\"");
        assert!(checkout.stashes().await.unwrap().is_empty());
        let kept = Arc::new(Discarded::new(repo.folder().join("kept")));
        let (_, redo) = checkout.undo(dropped, kept.clone()).await.unwrap();
        let back = checkout.stashes().await.unwrap();
        assert_eq!((back[0].id.as_str(), back[0].message.as_str()), (id.as_str(), "keep me"));
        let (_, undo_again) = checkout.undo(redo.unwrap(), kept.clone()).await.unwrap();
        assert!(checkout.stashes().await.unwrap().is_empty());
        checkout.undo(undo_again.unwrap(), kept).await.unwrap();

        checkout.rename_stash(id.clone(), "a better name".into()).await.unwrap();
        let renamed = checkout.stashes().await.unwrap();
        assert_eq!((renamed[0].id.as_str(), renamed[0].message.as_str(), renamed[0].branch.as_deref()), (id.as_str(), "a better name", Some("main")));

        checkout.stash_to_branch(id, "from-stash".into()).await.unwrap();
        assert_eq!(checkout.snapshot().branch.name.as_deref(), Some("from-stash"));
        assert_eq!(read(&repo, "a.txt"), "a changed\n");
        assert!(checkout.stashes().await.unwrap().is_empty());
    }
}
