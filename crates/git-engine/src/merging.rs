use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::helper::{HelperHandler, HelperServer, HelperSession};
use crate::operation::{Operation, OperationKind, Started, short};
use crate::paths::nul_list;
use crate::run::GitCommand;
use crate::undo::{Head, Step};

const FROM_STDIN: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];

pub fn named(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::Merge => "merge",
        OperationKind::Squash => "squash merge",
        OperationKind::Rebase => "rebase",
        OperationKind::CherryPick => "cherry-pick",
        OperationKind::Revert => "revert",
        OperationKind::Patches => "patches being applied",
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub steps: Vec<Step>,
    /// Also true for a squash merge, which waits for its commit.
    pub stopped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeHow {
    Merge,
    Squash,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergePreview {
    pub incoming: u32,
    pub outgoing: u32,
    pub conflicts: Vec<String>,
    /// Of the outgoing commits, how many the upstream already has.
    pub pushed: u32,
}

pub(crate) fn checked_ref(name: &str) -> GitResult<String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') {
        return Err(GitError::general(format!("\"{name}\" isn't a branch or commit")));
    }
    Ok(name.to_string())
}

pub(crate) fn checked_commit(commit: &str) -> GitResult<String> {
    let commit = commit.trim();
    if commit.len() < 4 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GitError::general(format!("\"{commit}\" isn't a commit id")));
    }
    Ok(commit.to_string())
}

fn files_named(count: usize) -> String {
    if count == 1 { "1 file".into() } else { format!("{count} files") }
}

pub(crate) struct PlanEditor {
    pub todo: Option<String>,
    pub started: Started,
    pub git_dir: std::path::PathBuf,
}

#[async_trait]
impl HelperHandler for PlanEditor {
    async fn edit(&self, name: String, text: String) -> Option<String> {
        if name == "git-rebase-todo" {
            return Some(self.todo.clone().unwrap_or(text));
        }
        Some(self.started.planned_message(&self.git_dir).unwrap_or(text))
    }
}

impl Checkout {
    pub(crate) fn merging(&self) -> GitCommand {
        let command = self.command();
        if self.remembers_resolutions() { command.config("rerere.enabled", "true") } else { command }
    }

    pub(crate) fn refuse_while_going(&self) -> GitResult<()> {
        match crate::operation::read(self.git_dir(), None) {
            Some(going) => Err(GitError::general(format!("Finish or abort the {} first", named(going.kind)))),
            None => Ok(()),
        }
    }

    async fn unmerged(&self) -> GitResult<BTreeSet<Vec<u8>>> {
        let output = self.command().args(["ls-files", "--unmerged", "-z"]).run().await?;
        let paths = output.stdout.split(|byte| *byte == 0).filter_map(|line| line.iter().position(|byte| *byte == b'\t').map(|tab| line[tab + 1..].to_vec()));
        Ok(paths.collect())
    }

    /// Without planned messages the editor is `true`, so git keeps its own message and never waits.
    pub(crate) fn with_plan(&self, command: GitCommand, started: Option<&Started>, todo: Option<String>, helper: Option<&HelperServer>) -> GitResult<(GitCommand, Option<HelperSession>)> {
        match (started, helper) {
            (Some(started), Some(helper)) if todo.is_some() || !started.messages.is_empty() => {
                let editor = PlanEditor { todo, started: started.clone(), git_dir: self.git_dir().to_path_buf() };
                let session = helper.session(Arc::new(editor))?.with_editor();
                Ok((command.helper(&session), Some(session)))
            }
            _ => Ok((command.env("GIT_EDITOR", "true"), None)),
        }
    }

    pub(crate) async fn start_operation(&self, started: Started, command: GitCommand, session: Option<HelperSession>) -> GitResult<Outcome> {
        started.write(self.git_dir())?;
        let result = command.run().await.map(|_| ());
        drop(session);
        self.settle(result, Some(started)).await
    }

    async fn settle(&self, result: GitResult<()>, started: Option<Started>) -> GitResult<Outcome> {
        if let Some(going) = crate::operation::read(self.git_dir(), None) {
            self.split_if_planned(&going, started.as_ref()).await?;
            return Ok(Outcome { steps: Vec::new(), stopped: true });
        }
        Started::remove(self.git_dir());
        result?;
        let Some(started) = started else { return Ok(Outcome::default()) };
        let after = match &started.head {
            Head::Branch { name } => self.commit_of(&format!("refs/heads/{name}")).await,
            Head::Detached { .. } => self.commit_of("HEAD").await,
        };
        let steps = match after {
            Some(after) if after != started.before => vec![Step::Moved { label: started.label, head: started.head, before: started.before, after, files: true }],
            _ => Vec::new(),
        };
        Ok(Outcome { steps, stopped: false })
    }

    /// A split is an `edit` stop followed by taking the commit apart.
    async fn split_if_planned(&self, going: &Operation, started: Option<&Started>) -> GitResult<()> {
        let (Some(started), Some(stopped)) = (started, &going.stopped_at) else { return Ok(()) };
        let planned = started.splits.iter().any(|split| split.starts_with(&stopped.commit) || stopped.commit.starts_with(split.as_str()));
        if going.kind != OperationKind::Rebase || !going.editing || !planned {
            return Ok(());
        }
        // `amend` holds the commit git stopped at. Once HEAD moved off it, it was taken apart already.
        let stopped_at = crate::fs::read_to_string(self.git_dir().join("rebase-merge").join("amend")).unwrap_or_default();
        if self.commit_of("HEAD").await.as_deref() == Some(stopped_at.trim()) {
            self.command().args(["reset", "--quiet", "HEAD^"]).run().await?;
        }
        Ok(())
    }

    pub async fn merge(self: &Arc<Self>, branch: String, how: MergeHow) -> GitResult<Outcome> {
        let branch = checked_ref(&branch)?;
        self.write(move |checkout| async move {
            checkout.refuse_while_going()?;
            let head = checkout.head().await?;
            let before = checkout.commit_of("HEAD").await.ok_or_else(|| GitError::general("Make a first commit before merging"))?;
            let squash = how == MergeHow::Squash;
            let (kind, label) = if squash { (OperationKind::Squash, format!("squashing {branch}")) } else { (OperationKind::Merge, format!("merging {branch}")) };
            let started = Started { kind, head, before, label, ours: None, theirs: branch.clone(), splits: Vec::new(), messages: Default::default(), groups: Default::default() };
            let command = checkout.merging().args(["merge", "--no-edit"]);
            let command = if squash { command.arg("--squash") } else { command };
            checkout.start_operation(started, command.arg("--end-of-options").arg(&branch).env("GIT_EDITOR", "true"), None).await
        })
        .await
    }

    pub async fn rebase(self: &Arc<Self>, onto: String) -> GitResult<Outcome> {
        let onto = checked_ref(&onto)?;
        self.write(move |checkout| async move {
            checkout.refuse_while_going()?;
            let head = checkout.head().await?;
            let Head::Branch { name } = &head else {
                return Err(GitError::general("Switch to a branch to rebase it"));
            };
            let before = checkout.commit_of("HEAD").await.ok_or_else(|| GitError::general("This branch has no commits to rebase"))?;
            let label = format!("rebasing {name} onto {onto}");
            let started = Started { kind: OperationKind::Rebase, label, ours: Some(onto.clone()), theirs: name.clone(), head, before, splits: Vec::new(), messages: Default::default(), groups: Default::default() };
            let command = checkout.merging().args(["rebase", "--end-of-options"]).arg(&onto).env("GIT_EDITOR", "true");
            checkout.start_operation(started, command, None).await
        })
        .await
    }

    /// `commits` oldest first.
    pub async fn cherry_pick(self: &Arc<Self>, commits: Vec<String>, onto: Option<String>) -> GitResult<Outcome> {
        self.pick(OperationKind::CherryPick, commits, onto).await
    }

    /// `commits` newest first.
    pub async fn revert(self: &Arc<Self>, commits: Vec<String>) -> GitResult<Outcome> {
        self.pick(OperationKind::Revert, commits, None).await
    }

    async fn pick(self: &Arc<Self>, kind: OperationKind, commits: Vec<String>, onto: Option<String>) -> GitResult<Outcome> {
        let commits: Vec<String> = commits.iter().map(|commit| checked_commit(commit)).collect::<GitResult<_>>()?;
        if commits.is_empty() {
            return Err(GitError::general("Pick a commit first"));
        }
        let onto = onto.map(|branch| checked_ref(&branch)).transpose()?;
        self.write(move |checkout| async move {
            checkout.refuse_while_going()?;
            let mut steps = Vec::new();
            if let Some(branch) = &onto {
                let _switching = checkout.switching();
                let from = checkout.head().await?;
                if from != (Head::Branch { name: branch.clone() }) {
                    checkout.command().args(["switch", "--quiet", "--no-guess"]).arg(branch).run().await?;
                    steps.push(Step::Switch { from, to: checkout.head().await?, created: None, remake: None });
                }
            }
            let head = checkout.head().await?;
            let before = checkout.commit_of("HEAD").await.ok_or_else(|| GitError::general("Make a first commit first"))?;
            let reverting = kind == OperationKind::Revert;
            let what = match commits.as_slice() {
                [one] => short(one).to_string(),
                many => format!("{} commits", many.len()),
            };
            let label = format!("{} {what}", if reverting { "reverting" } else { "cherry-picking" });
            let started = Started { kind, head, before, label, ours: None, theirs: what, splits: Vec::new(), messages: Default::default(), groups: Default::default() };
            let merges = checkout.command().args(["rev-list", "--no-walk", "--min-parents=2", "--end-of-options"]).args(&commits).text().await?;
            let command = checkout.merging().arg(if reverting { "revert" } else { "cherry-pick" }).arg("--no-edit");
            // A merge commit is taken against its first parent, the branch it was merged into.
            let command = if merges.trim().is_empty() { command } else { command.args(["--mainline", "1"]) };
            let command = command.arg("--end-of-options").args(&commits).env("GIT_EDITOR", "true");
            let mut outcome = checkout.start_operation(started, command, None).await?;
            steps.append(&mut outcome.steps);
            outcome.steps = steps;
            Ok(outcome)
        })
        .await
    }

    pub async fn reset_to(self: &Arc<Self>, commit: String) -> GitResult<Step> {
        let commit = checked_commit(&commit)?;
        self.write(move |checkout| async move {
            checkout.refuse_while_going()?;
            let head = checkout.head().await?;
            let before = checkout.commit_of("HEAD").await.ok_or_else(|| GitError::general("There's no commit to reset"))?;
            checkout.command().args(["reset", "--quiet", "--soft", "--end-of-options"]).arg(&commit).run().await?;
            let after = checkout.commit_of("HEAD").await.ok_or_else(|| GitError::general("The reset left no commit"))?;
            let head = match head {
                Head::Detached { .. } => Head::Detached { commit: after.clone() },
                head => head,
            };
            Ok(Step::Moved { label: format!("resetting to {}", short(&after)), head, before, after, files: false })
        })
        .await
    }

    pub async fn continue_operation(self: &Arc<Self>, paths: Vec<Vec<u8>>, helper: Option<Arc<HelperServer>>) -> GitResult<Outcome> {
        self.write(move |checkout| async move {
            let going = crate::operation::read(checkout.git_dir(), None).ok_or_else(|| GitError::general("There's nothing to go on with"))?;
            let verb = verb(going.kind)?;
            let paths: Vec<&[u8]> = paths.iter().map(|path| path.strip_suffix(b"/").unwrap_or(path)).collect();
            if !paths.is_empty() {
                let command = checkout.command().args(["add", "--all"]).args(FROM_STDIN).env("GIT_LITERAL_PATHSPECS", "1");
                command.stdin(nul_list(paths.iter().copied())).run().await?;
            }
            let left = checkout.unmerged().await?.len();
            if left > 0 {
                return Err(GitError::general(format!("{} still {} conflicts. Resolve them first.", files_named(left), if left == 1 { "has" } else { "have" })));
            }
            let started = Started::read_for(checkout.git_dir(), going.kind);
            let (command, session) = checkout.with_plan(checkout.merging().args([verb, "--continue"]), started.as_ref(), None, helper.as_deref())?;
            let result = command.run().await.map(|_| ());
            drop(session);
            checkout.settle(result, started).await
        })
        .await
    }

    pub async fn skip_commit(self: &Arc<Self>, helper: Option<Arc<HelperServer>>) -> GitResult<Outcome> {
        self.write(move |checkout| async move {
            let going = crate::operation::read(checkout.git_dir(), None).ok_or_else(|| GitError::general("There's nothing to skip"))?;
            let verb = verb(going.kind)?;
            let started = Started::read_for(checkout.git_dir(), going.kind);
            let (command, session) = checkout.with_plan(checkout.merging().args([verb, "--skip"]), started.as_ref(), None, helper.as_deref())?;
            let result = command.run().await.map(|_| ());
            drop(session);
            checkout.settle(result, started).await
        })
        .await
    }

    pub async fn abort_operation(self: &Arc<Self>) -> GitResult<()> {
        self.write(move |checkout| async move {
            let Some(going) = crate::operation::read(checkout.git_dir(), None) else { return Ok(()) };
            let args: &[&str] = match going.kind {
                OperationKind::Merge => &["merge", "--abort"],
                // A squash merge leaves no merge going, only what it staged.
                OperationKind::Squash => &["reset", "--quiet", "--merge"],
                OperationKind::Rebase => &["rebase", "--abort"],
                OperationKind::CherryPick => &["cherry-pick", "--abort"],
                OperationKind::Revert => &["revert", "--abort"],
                OperationKind::Patches => &["am", "--abort"],
            };
            checkout.command().args(args).run().await?;
            Started::remove(checkout.git_dir());
            Ok(())
        })
        .await
    }

    pub async fn merge_preview(&self, branch: String, rebase: bool) -> GitResult<MergePreview> {
        let branch = checked_ref(&branch)?;
        let count = |range: Vec<String>| async move {
            let text = self.command().args(["rev-list", "--count", "--end-of-options"]).args(range).background().text().await?;
            GitResult::Ok(text.trim().parse::<u32>().unwrap_or(0))
        };
        let (incoming, outgoing) = tokio::try_join!(count(vec![format!("HEAD..{branch}")]), count(vec![format!("{branch}..HEAD")]))?;
        let pushed = if rebase && outgoing > 0 {
            match count(vec![format!("{branch}..HEAD"), "^@{upstream}".to_string()]).await {
                Ok(only_here) => outgoing.saturating_sub(only_here),
                Err(_) => 0,
            }
        } else {
            0
        };
        let mut conflicts = Vec::new();
        if !rebase && incoming > 0 && outgoing > 0 {
            let output = self.command().args(["merge-tree", "--write-tree", "--name-only", "-z", "--no-messages", "--end-of-options", "HEAD"]).arg(&branch).background().output().await?;
            match output.status.code() {
                Some(0) => {}
                // The tree, then each conflicted path, then an empty field.
                Some(1) => {
                    let paths = output.stdout.split(|byte| *byte == 0).skip(1).take_while(|path| !path.is_empty());
                    let unique: BTreeSet<String> = paths.map(|path| String::from_utf8_lossy(path).into_owned()).collect();
                    conflicts = unique.into_iter().collect();
                }
                _ => return Err(output.error()),
            }
        }
        Ok(MergePreview { incoming, outgoing, conflicts, pushed })
    }
}

fn verb(kind: OperationKind) -> GitResult<&'static str> {
    match kind {
        OperationKind::Rebase => Ok("rebase"),
        OperationKind::CherryPick => Ok("cherry-pick"),
        OperationKind::Revert => Ok("revert"),
        OperationKind::Merge | OperationKind::Squash => Err(GitError::general("Commit to finish the merge")),
        OperationKind::Patches => Err(GitError::general("Patches started in a terminal are finished there, or aborted here")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit::{CommitOptions, Picked};
    use crate::conflicts::{Choice, Side};
    use crate::discarded::Discarded;
    use crate::operation::Operation;
    use crate::testing::TestRepo;

    async fn open(repo: &TestRepo) -> Arc<Checkout> {
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        checkout
    }

    fn kept(repo: &TestRepo) -> Arc<Discarded> {
        Arc::new(Discarded::new(repo.folder().join("kept")))
    }

    fn going(checkout: &Checkout) -> Option<Operation> {
        checkout.snapshot().branch.operation.clone()
    }

    fn read(repo: &TestRepo, path: &str) -> String {
        std::fs::read_to_string(repo.dir().join(path)).unwrap()
    }

    async fn head(repo: &TestRepo) -> String {
        repo.git(&["rev-parse", "HEAD"]).await.trim().to_string()
    }

    fn commit_of(message: &str, paths: &[&str]) -> (CommitOptions, Picked) {
        (CommitOptions { message: message.into(), amend: false, sign_off: false, skip_hooks: false }, Picked { whole: paths.iter().map(|path| path.as_bytes().to_vec()).collect(), parts: Vec::new() })
    }

    async fn diverged() -> TestRepo {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "feature"]).await;
        repo.write("a.txt", "one from feature\ntwo\nthree\n");
        repo.write("b.txt", "b\n");
        repo.commit_all("feature work").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("a.txt", "one from main\ntwo\nthree\n");
        repo.commit_all("main work").await;
        repo
    }

    #[tokio::test]
    async fn a_merge_whose_conflict_was_foreseen_stops_and_a_commit_of_what_is_checked_finishes_it() {
        let repo = diverged().await;
        let checkout = open(&repo).await;
        let preview = checkout.merge_preview("feature".into(), false).await.unwrap();
        assert_eq!((preview.incoming, preview.outgoing, preview.conflicts), (1, 1, vec!["a.txt".to_string()]));

        repo.write("notes.txt", "mine\n");
        let outcome = checkout.merge("feature".into(), MergeHow::Merge).await.unwrap();
        assert!(outcome.stopped && outcome.steps.is_empty());
        let merging = going(&checkout).unwrap();
        assert_eq!((merging.kind, merging.ours.as_str(), merging.theirs.as_str()), (OperationKind::Merge, "main", "feature"));
        let message = merging.message.unwrap();
        assert!(message.starts_with("Merge branch 'feature'") && !message.contains('#'), "{message}");
        assert!(checkout.rebase("feature".into()).await.unwrap_err().message.contains("Finish or abort the merge"));

        let view = checkout.conflict(b"a.txt").unwrap();
        checkout.resolve_blocks(b"a.txt".to_vec(), view.version, vec![Choice::TheirsThenOurs]).await.unwrap();
        assert_eq!(read(&repo, "a.txt"), "one from feature\none from main\ntwo\nthree\n");
        let (options, picked) = commit_of(&message, &["a.txt", "b.txt"]);
        checkout.commit(options, picked).await.unwrap();
        assert!(going(&checkout).is_none());
        assert_eq!(repo.git(&["rev-list", "--parents", "-n", "1", "HEAD"]).await.split_whitespace().count(), 3);
        assert_eq!(read(&repo, "notes.txt"), "mine\n");
    }

    #[tokio::test]
    async fn aborting_a_merge_puts_everything_back() {
        let repo = diverged().await;
        let checkout = open(&repo).await;
        let before = head(&repo).await;
        assert!(checkout.merge("feature".into(), MergeHow::Merge).await.unwrap().stopped);
        checkout.abort_operation().await.unwrap();
        assert!(going(&checkout).is_none() && checkout.snapshot().is_empty());
        assert_eq!((head(&repo).await, read(&repo, "a.txt")), (before, "one from main\ntwo\nthree\n".to_string()));
    }

    #[tokio::test]
    async fn a_clean_merge_is_one_undo_step_that_keeps_local_changes_both_ways() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "feature"]).await;
        repo.write("b.txt", "b\n");
        repo.commit_all("feature work").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("c.txt", "c\n");
        repo.commit_all("main work").await;
        let main_work = head(&repo).await;
        repo.write("a.txt", "edited here\n");
        let checkout = open(&repo).await;

        let mut outcome = checkout.merge("feature".into(), MergeHow::Merge).await.unwrap();
        assert!(!outcome.stopped);
        let step = outcome.steps.pop().unwrap();
        assert_eq!(step.label(), "merging feature");
        let merged = head(&repo).await;
        let (_, redo) = checkout.undo(step, kept(&repo)).await.unwrap();
        assert_eq!(head(&repo).await, main_work);
        assert!(!repo.dir().join("b.txt").exists());
        assert_eq!(read(&repo, "a.txt"), "edited here\n");
        checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(head(&repo).await, merged);
        assert_eq!((read(&repo, "b.txt"), read(&repo, "a.txt")), ("b\n".to_string(), "edited here\n".to_string()));
    }

    #[tokio::test]
    async fn a_squash_merge_waits_for_one_commit_with_one_parent_or_is_taken_back() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "feature"]).await;
        repo.write("b.txt", "b\n");
        repo.commit_all("feature one").await;
        repo.write("b.txt", "b, more\n");
        repo.commit_all("feature two").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("a.txt", "edited here\n");
        let checkout = open(&repo).await;

        assert!(checkout.merge("feature".into(), MergeHow::Squash).await.unwrap().stopped);
        let squashing = going(&checkout).unwrap();
        assert_eq!((squashing.kind, squashing.theirs.as_str()), (OperationKind::Squash, "feature"));
        assert!(squashing.message.unwrap().contains("feature two"));
        checkout.abort_operation().await.unwrap();
        assert!(going(&checkout).is_none() && !repo.dir().join("b.txt").exists());
        assert_eq!(read(&repo, "a.txt"), "edited here\n");

        checkout.merge("feature".into(), MergeHow::Squash).await.unwrap();
        let (options, picked) = commit_of("Feature in one", &["b.txt"]);
        checkout.commit(options, picked).await.unwrap();
        assert!(going(&checkout).is_none());
        assert_eq!(repo.git(&["log", "--format=%s %p"]).await.lines().count(), 2);
        assert_eq!(repo.git(&["rev-list", "--parents", "-n", "1", "HEAD"]).await.split_whitespace().count(), 2);
    }

    #[tokio::test]
    async fn a_rebase_stops_at_the_commit_in_the_middle_that_conflicts_and_finishes_as_one_undo_step() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "feature"]).await;
        repo.write("f1.txt", "1\n");
        repo.commit_all("f1").await;
        repo.write("a.txt", "one from feature\ntwo\nthree\n");
        repo.commit_all("f2").await;
        repo.write("f3.txt", "3\n");
        repo.commit_all("f3").await;
        let before = head(&repo).await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("a.txt", "one from main\ntwo\nthree\n");
        repo.commit_all("main work").await;
        repo.git(&["switch", "--quiet", "feature"]).await;
        let checkout = open(&repo).await;

        let preview = checkout.merge_preview("main".into(), true).await.unwrap();
        assert_eq!((preview.incoming, preview.outgoing), (1, 3));
        assert!(checkout.rebase("main".into()).await.unwrap().stopped);
        let rebasing = going(&checkout).unwrap();
        assert_eq!((rebasing.kind, rebasing.branch.as_deref(), rebasing.ours.as_str()), (OperationKind::Rebase, Some("feature"), "main"));
        assert_eq!((rebasing.done, rebasing.total, rebasing.stopped_at.unwrap().subject.as_str(), rebasing.editing), (2, 3, "f2", false));
        assert!(checkout.continue_operation(Vec::new(), None).await.unwrap_err().message.contains("1 file still has conflicts"));

        checkout.take_side(vec![b"a.txt".to_vec()], Side::Theirs).await.unwrap();
        let mut outcome = checkout.continue_operation(Vec::new(), None).await.unwrap();
        assert!(!outcome.stopped && going(&checkout).is_none());
        assert_eq!(repo.git(&["log", "--format=%s"]).await, "f3\nf2\nf1\nmain work\nfirst\n");
        assert_eq!(read(&repo, "a.txt"), "one from feature\ntwo\nthree\n");

        let step = outcome.steps.pop().unwrap();
        assert_eq!(step.label(), "rebasing feature onto main");
        checkout.undo(step, kept(&repo)).await.unwrap();
        assert_eq!(head(&repo).await, before);
        assert_eq!(repo.git(&["symbolic-ref", "--short", "HEAD"]).await.trim(), "feature");
    }

    #[tokio::test]
    async fn a_cherry_pick_onto_another_branch_switches_there_first_and_both_are_undone() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let first = head(&repo).await;
        repo.git(&["branch", "release"]).await;
        repo.write("fix.txt", "fix\n");
        repo.commit_all("fix").await;
        let fix = head(&repo).await;
        repo.write("c.txt", "c\n");
        repo.commit_all("main work").await;
        let checkout = open(&repo).await;

        let outcome = checkout.cherry_pick(vec![fix.clone()], Some("release".into())).await.unwrap();
        assert!(!outcome.stopped);
        assert_eq!(outcome.steps.iter().map(Step::label).collect::<Vec<_>>(), ["switching to release".to_string(), format!("cherry-picking {}", short(&fix))]);
        assert_eq!(repo.git(&["log", "--format=%s"]).await, "fix\nfirst\n");
        assert!(!repo.dir().join("c.txt").exists());

        let mut steps = outcome.steps;
        checkout.undo(steps.pop().unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(head(&repo).await, first);
        checkout.undo(steps.pop().unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(repo.git(&["symbolic-ref", "--short", "HEAD"]).await.trim(), "main");
    }
    #[tokio::test]
    async fn a_revert_that_conflicts_is_aborted_or_skipped_and_a_reset_keeps_the_work_both_ways() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one
");
        repo.commit_all("first").await;
        let first = head(&repo).await;
        repo.write("a.txt", "two
");
        repo.write("b.txt", "b
");
        repo.commit_all("second").await;
        let second = head(&repo).await;
        repo.write("a.txt", "three
");
        repo.commit_all("third").await;
        let third = head(&repo).await;
        let checkout = open(&repo).await;

        assert!(checkout.revert(vec![second.clone()]).await.unwrap().stopped);
        assert_eq!(going(&checkout).unwrap().kind, OperationKind::Revert);
        checkout.abort_operation().await.unwrap();
        assert!(going(&checkout).is_none());
        assert_eq!((head(&repo).await, read(&repo, "a.txt")), (third.clone(), "three
".to_string()));
        assert!(checkout.revert(vec![second]).await.unwrap().stopped);
        let skipped = checkout.skip_commit(None).await.unwrap();
        assert!(!skipped.stopped && skipped.steps.is_empty() && going(&checkout).is_none());
        assert_eq!(head(&repo).await, third);

        repo.write("c.txt", "mine
");
        let step = checkout.reset_to(first.clone()).await.unwrap();
        assert_eq!(head(&repo).await, first);
        assert_eq!((read(&repo, "a.txt"), read(&repo, "b.txt"), read(&repo, "c.txt")), ("three
".to_string(), "b
".to_string(), "mine
".to_string()));
        let (_, redo) = checkout.undo(step, kept(&repo)).await.unwrap();
        assert_eq!(head(&repo).await, third);
        let listed: Vec<String> = checkout.snapshot().entries().map(|entry| String::from_utf8_lossy(entry.path).into_owned()).collect();
        assert_eq!(listed, ["c.txt"]);
        checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(head(&repo).await, first);
    }
}
