use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::helper::HelperServer;
use crate::merging::{Outcome, checked_commit};
use crate::operation::{OperationKind, Started, short};
use crate::undo::Head;

const MOST_COMMITS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanAction {
    Pick,
    Reword,
    Edit,
    /// Stops with the commit taken apart, to commit its changes in pieces.
    Split,
    Squash,
    Fixup,
    Drop,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedCommit {
    pub commit: String,
    pub subject: String,
    pub message: String,
    pub author: String,
    pub at: i64,
    pub action: PlanAction,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    pub commit: String,
    pub action: PlanAction,
    /// Also the message of the commit its group makes when squashes or fixups follow it.
    #[serde(default)]
    pub message: Option<String>,
}

/// Like `git rebase --autosquash`.
fn autosquashed(commits: Vec<PlannedCommit>) -> Vec<PlannedCommit> {
    let mut bases: Vec<(PlannedCommit, Vec<PlannedCommit>)> = Vec::new();
    for mut commit in commits {
        let mut target = commit.subject.as_str();
        let mut action = None;
        while let Some((prefix, rest)) = target.split_once("! ").filter(|(prefix, _)| matches!(*prefix, "fixup" | "squash" | "amend")) {
            action = action.or(Some(if prefix == "squash" { PlanAction::Squash } else { PlanAction::Fixup }));
            target = rest;
        }
        let found = action.and_then(|_| bases.iter().position(|(base, _)| base.subject == target || (target.len() >= 4 && base.commit.starts_with(target))));
        match (found, action) {
            (Some(at), Some(action)) => {
                commit.action = action;
                bases[at].1.push(commit);
            }
            _ => bases.push((commit, Vec::new())),
        }
    }
    bases.into_iter().flat_map(|(base, attached)| std::iter::once(base).chain(attached)).collect()
}

struct Todo {
    text: String,
    messages: BTreeMap<String, String>,
    groups: BTreeMap<String, String>,
    splits: Vec<String>,
}

fn todo(steps: &[PlanStep]) -> GitResult<Todo> {
    let mut lines = String::new();
    let (mut messages, mut groups, mut splits) = (BTreeMap::new(), BTreeMap::new(), Vec::new());
    let mut leader: Option<&str> = None;
    for step in steps {
        let message = step.message.as_deref().map(str::trim).filter(|message| !message.is_empty());
        let command = match step.action {
            PlanAction::Drop => "drop",
            PlanAction::Squash | PlanAction::Fixup => {
                let Some(leader) = leader else {
                    return Err(GitError::general("The first commit kept can't be squashed or fixed up, since the commit before it isn't part of the plan"));
                };
                groups.insert(step.commit.clone(), leader.to_string());
                if step.action == PlanAction::Squash { "squash" } else { "fixup" }
            }
            action => {
                leader = Some(&step.commit);
                if let Some(message) = message {
                    messages.insert(step.commit.clone(), message.to_string());
                }
                match action {
                    PlanAction::Edit => "edit",
                    PlanAction::Split => {
                        splits.push(step.commit.clone());
                        "edit"
                    }
                    // A fixup-only group never opens the editor, so its new message goes in with a reword.
                    _ if message.is_some() || action == PlanAction::Reword => "reword",
                    _ => "pick",
                }
            }
        };
        lines.push_str(&format!("{command} {}\n", step.commit));
    }
    Ok(Todo { text: lines, messages, groups, splits })
}

impl Checkout {
    /// Oldest first. Every commit of the branch when `base` is None.
    pub async fn rebase_plan(&self, base: Option<String>) -> GitResult<Vec<PlannedCommit>> {
        let base = base.map(|base| checked_commit(&base)).transpose()?;
        let range = match &base {
            Some(base) => format!("{base}..HEAD"),
            None => "HEAD".to_string(),
        };
        let output = self.command().args(["log", "--reverse", "-z", "--format=%H%x1f%P%x1f%an%x1f%at%x1f%B", "--end-of-options"]).arg(range).background().run().await?;
        let mut commits = Vec::new();
        for record in output.stdout.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
            let text = String::from_utf8_lossy(record);
            let mut fields = text.splitn(5, '\u{1f}');
            let (Some(commit), Some(parents), Some(author), Some(at), Some(message)) = (fields.next(), fields.next(), fields.next(), fields.next(), fields.next()) else { continue };
            if parents.split_whitespace().count() > 1 {
                return Err(GitError::general(format!("{} is a merge commit. History with merges in it can't be planned here yet.", short(commit))));
            }
            let message = message.trim_end().to_string();
            let subject = message.lines().next().unwrap_or_default().to_string();
            commits.push(PlannedCommit { commit: commit.to_string(), subject, message, author: author.to_string(), at: at.parse().unwrap_or(0), action: PlanAction::Pick });
            if commits.len() > MOST_COMMITS {
                return Err(GitError::general(format!("That's more than {MOST_COMMITS} commits. Start the plan at a later commit.")));
            }
        }
        Ok(autosquashed(commits))
    }

    pub async fn run_rebase_plan(self: &Arc<Self>, base: Option<String>, steps: Vec<PlanStep>, helper: Arc<HelperServer>) -> GitResult<Outcome> {
        let base = base.map(|base| checked_commit(&base)).transpose()?;
        self.write(move |checkout| async move {
            checkout.refuse_while_going()?;
            let head = checkout.head().await?;
            let Head::Branch { name } = &head else {
                return Err(GitError::general("Switch to a branch to change its history"));
            };
            let listed: BTreeSet<String> = checkout.rebase_plan(base.clone()).await?.into_iter().map(|commit| commit.commit).collect();
            let planned: BTreeSet<String> = steps.iter().map(|step| step.commit.clone()).collect();
            if planned.len() != steps.len() || planned != listed {
                return Err(GitError::general("The branch changed since this plan was made. Open the plan again."));
            }
            let todo = todo(&steps)?;
            let before = checkout.commit_of("HEAD").await.ok_or_else(|| GitError::general("This branch has no commits"))?;
            let changed = steps.iter().filter(|step| step.action != PlanAction::Pick || step.message.is_some()).count();
            let label = match changed {
                0 => "reordering commits".to_string(),
                1 => "changing 1 commit".to_string(),
                many => format!("changing {many} commits"),
            };
            let ours = base.as_deref().map(|base| short(base).to_string()).unwrap_or_else(|| "Start of history".into());
            let started = Started { kind: OperationKind::Rebase, label, ours: Some(ours), theirs: name.clone(), head, before, splits: todo.splits, messages: todo.messages, groups: todo.groups };
            let command = checkout.merging().args(["rebase", "--interactive", "--no-autosquash"]);
            let command = match &base {
                Some(base) => command.args(["--end-of-options", base]),
                None => command.arg("--root"),
            };
            let (command, session) = checkout.with_plan(command, Some(&started), Some(todo.text), Some(&helper))?;
            checkout.start_operation(started, command, session).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit::{CommitOptions, Picked};
    use crate::discarded::Discarded;
    use crate::testing::{TestRepo, helper_program};

    async fn open(repo: &TestRepo) -> Arc<Checkout> {
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        checkout
    }

    fn step(commit: &PlannedCommit, action: PlanAction, message: Option<&str>) -> PlanStep {
        PlanStep { commit: commit.commit.clone(), action, message: message.map(str::to_string) }
    }

    async fn subjects(repo: &TestRepo) -> String {
        repo.git(&["log", "--format=%s"]).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_reorders_rewords_squashes_fixes_up_and_drops_and_is_undone_whole() {
        let repo = TestRepo::new().await;
        repo.write("base.txt", "base\n");
        repo.commit_all("base").await;
        let base = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        for (path, text, subject) in [("a.txt", "a\n", "add a"), ("b.txt", "b\n", "add b"), ("a.txt", "a, fixed\n", "fixup! add a"), ("d.txt", "d\n", "add d"), ("wip.txt", "wip\n", "wip")] {
            repo.write(path, text);
            repo.commit_all(subject).await;
        }
        let before = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        let checkout = open(&repo).await;

        let plan = checkout.rebase_plan(Some(base.clone())).await.unwrap();
        let listed: Vec<(&str, PlanAction)> = plan.iter().map(|commit| (commit.subject.as_str(), commit.action)).collect();
        assert_eq!(listed, [("add a", PlanAction::Pick), ("fixup! add a", PlanAction::Fixup), ("add b", PlanAction::Pick), ("add d", PlanAction::Pick), ("wip", PlanAction::Pick)]);

        let steps = vec![
            step(&plan[0], PlanAction::Pick, Some("Add the a file")),
            step(&plan[1], PlanAction::Fixup, None),
            step(&plan[3], PlanAction::Pick, Some("Add d and b")),
            step(&plan[2], PlanAction::Squash, None),
            step(&plan[4], PlanAction::Drop, None),
        ];
        let helper = Arc::new(HelperServer::start(helper_program()).unwrap());
        let mut outcome = checkout.run_rebase_plan(Some(base), steps, helper).await.unwrap();
        assert!(!outcome.stopped && checkout.snapshot().branch.operation.is_none());
        assert_eq!(subjects(&repo).await, "Add d and b\nAdd the a file\nbase\n");
        assert_eq!(repo.git(&["show", "HEAD~1:a.txt"]).await, "a, fixed\n");
        assert_eq!(repo.git(&["ls-tree", "--name-only", "HEAD"]).await, "a.txt\nb.txt\nbase.txt\nd.txt\n");

        let step = outcome.steps.pop().unwrap();
        assert_eq!(step.label(), "changing 5 commits");
        checkout.undo(step, Arc::new(Discarded::new(repo.folder().join("kept")))).await.unwrap();
        assert_eq!(repo.git(&["rev-parse", "HEAD"]).await.trim(), before);
        assert!(repo.dir().join("wip.txt").exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_split_stops_with_its_changes_out_of_the_commit_to_commit_in_pieces() {
        let repo = TestRepo::new().await;
        repo.write("base.txt", "base\n");
        repo.commit_all("base").await;
        repo.write("x.txt", "x\n");
        repo.write("y.txt", "y\n");
        repo.commit_all("two files").await;
        repo.write("z.txt", "z\n");
        repo.commit_all("later").await;
        let checkout = open(&repo).await;

        let plan = checkout.rebase_plan(None).await.unwrap();
        let steps = vec![step(&plan[0], PlanAction::Pick, None), step(&plan[1], PlanAction::Split, None), step(&plan[2], PlanAction::Pick, None)];
        let helper = Arc::new(HelperServer::start(helper_program()).unwrap());
        assert!(checkout.run_rebase_plan(None, steps, helper.clone()).await.unwrap().stopped);
        let editing = checkout.snapshot().branch.operation.clone().unwrap();
        assert!(editing.editing);
        let listed: Vec<String> = checkout.snapshot().entries().map(|entry| String::from_utf8_lossy(entry.path).into_owned()).collect();
        assert_eq!(listed, ["x.txt", "y.txt"]);

        for path in ["x.txt", "y.txt"] {
            let options = CommitOptions { message: format!("add {path}"), amend: false, sign_off: false, skip_hooks: false };
            checkout.commit(options, Picked { whole: vec![path.as_bytes().to_vec()], parts: Vec::new() }).await.unwrap();
        }
        let outcome = checkout.continue_operation(Vec::new(), Some(helper)).await.unwrap();
        assert!(!outcome.stopped && outcome.steps.len() == 1);
        assert_eq!(subjects(&repo).await, "later\nadd y.txt\nadd x.txt\nbase\n");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_that_stops_at_a_conflict_in_the_middle_keeps_its_planned_messages_after_continue() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\n");
        repo.commit_all("base").await;
        let base = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        for (path, text, subject) in [("x.txt", "x\n", "add x"), ("a.txt", "one changed\n", "change a"), ("a.txt", "one changed again\n", "change a again"), ("y.txt", "y\n", "add y"), ("z.txt", "z\n", "add z")] {
            repo.write(path, text);
            repo.commit_all(subject).await;
        }
        let checkout = open(&repo).await;
        let plan = checkout.rebase_plan(Some(base.clone())).await.unwrap();
        // Dropping "change a" makes "change a again" conflict, before the reword and the squash are reached.
        let steps = vec![
            step(&plan[0], PlanAction::Pick, None),
            step(&plan[1], PlanAction::Drop, None),
            step(&plan[2], PlanAction::Pick, None),
            step(&plan[3], PlanAction::Reword, Some("Add y and z")),
            step(&plan[4], PlanAction::Squash, None),
        ];
        let helper = Arc::new(HelperServer::start(helper_program()).unwrap());
        assert!(checkout.run_rebase_plan(Some(base), steps, helper.clone()).await.unwrap().stopped);
        let stopped = checkout.snapshot().branch.operation.clone().unwrap();
        assert_eq!((stopped.done, stopped.total, stopped.editing), (3, 5, false));
        assert_eq!(checkout.snapshot().section_len(crate::status::Section::Conflicts), 1);

        checkout.take_side(vec![b"a.txt".to_vec()], crate::conflicts::Side::Theirs).await.unwrap();
        let mut outcome = checkout.continue_operation(Vec::new(), Some(helper)).await.unwrap();
        assert!(!outcome.stopped && checkout.snapshot().branch.operation.is_none());
        assert_eq!(subjects(&repo).await, "Add y and z\nchange a again\nadd x\nbase\n");
        assert_eq!(repo.git(&["ls-tree", "--name-only", "HEAD"]).await, "a.txt\nx.txt\ny.txt\nz.txt\n");
        assert_eq!(outcome.steps.pop().unwrap().label(), "changing 3 commits");
    }
}
