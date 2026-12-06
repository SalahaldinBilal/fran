use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{GitError, GitResult};
use crate::undo::Head;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    Merge,
    Squash,
    Rebase,
    CherryPick,
    Revert,
    /// `git am`
    Patches,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stopped {
    pub commit: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub kind: OperationKind,
    pub branch: Option<String>,
    pub ours: String,
    pub theirs: String,
    pub message: Option<String>,
    pub done: u32,
    pub total: u32,
    pub stopped_at: Option<Stopped>,
    /// Stopped by an `edit` in a rebase, not by a conflict.
    pub editing: bool,
}

/// Written when Fran starts an operation, so the window can name its sides and finishing it is one Undo step.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Started {
    pub kind: OperationKind,
    pub head: Head,
    pub before: String,
    pub label: String,
    pub ours: Option<String>,
    pub theirs: String,
    #[serde(default)]
    pub splits: Vec<String>,
    /// By the commit reworded, or the first commit of a squash group.
    #[serde(default)]
    pub messages: BTreeMap<String, String>,
    /// Each squashed or fixed up commit with the first commit of its group.
    #[serde(default)]
    pub groups: BTreeMap<String, String>,
}

impl Started {
    fn file(git_dir: &Path) -> PathBuf {
        git_dir.join("fran-operation.json")
    }

    pub fn read(git_dir: &Path) -> Option<Self> {
        serde_json::from_slice(&crate::fs::read(Self::file(git_dir)).ok()?).ok()
    }

    pub fn read_for(git_dir: &Path, kind: OperationKind) -> Option<Self> {
        Self::read(git_dir).filter(|started| started.kind == kind)
    }

    pub fn write(&self, git_dir: &Path) -> GitResult<()> {
        let bytes = serde_json::to_vec(self).map_err(|error| GitError::general(error.to_string()))?;
        crate::fs::write(Self::file(git_dir), bytes)?;
        Ok(())
    }

    pub fn remove(git_dir: &Path) {
        let _ = crate::fs::remove_file(Self::file(git_dir));
    }

    /// For the commit the rebase is making now, found from the last line of its `done` file.
    pub fn planned_message(&self, git_dir: &Path) -> Option<String> {
        let done = crate::fs::read_to_string(git_dir.join("rebase-merge").join("done")).ok()?;
        let line = done.lines().rev().find(|line| !line.trim().is_empty() && !line.starts_with('#'))?;
        let commit = line.split_whitespace().nth(1)?;
        let same = |planned: &String| planned.starts_with(commit) || commit.starts_with(planned.as_str());
        let leader = self.groups.iter().find(|(member, _)| same(member)).map(|(_, leader)| leader.clone()).unwrap_or_else(|| commit.to_string());
        self.messages.iter().find(|(planned, _)| same(planned) || leader.starts_with(planned.as_str())).map(|(_, message)| message.clone())
    }
}

fn text(path: &Path) -> Option<String> {
    let text = crate::fs::read_to_string(path).ok()?;
    Some(text.trim_end().to_string()).filter(|text| !text.is_empty())
}

fn number(path: &Path) -> u32 {
    text(path).and_then(|text| text.trim().parse().ok()).unwrap_or(0)
}

pub(crate) fn short(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

fn without_comments(message: &str) -> Option<String> {
    let kept: Vec<&str> = message.lines().filter(|line| !line.starts_with('#')).collect();
    Some(kept.join("\n").trim().to_string()).filter(|message| !message.is_empty())
}

/// `feature` from `Merge branch 'feature' into main`.
fn merged_name(message: &str) -> Option<String> {
    let first = message.lines().next()?;
    let quoted = first.split('\'').nth(1)?;
    Some(quoted.to_string()).filter(|name| !name.is_empty())
}

fn branch_of(head_name: Option<String>) -> Option<String> {
    head_name.and_then(|name| name.strip_prefix("refs/heads/").map(str::to_string))
}

fn last_done(dir: &Path) -> Option<Stopped> {
    let done = crate::fs::read_to_string(dir.join("done")).ok()?;
    let line = done.lines().rev().find(|line| !line.trim().is_empty() && !line.starts_with('#'))?;
    let mut parts = line.splitn(3, ' ');
    let command = parts.next()?;
    if !matches!(command, "pick" | "p" | "reword" | "r" | "edit" | "e" | "squash" | "s" | "fixup" | "f" | "merge" | "m") {
        return None;
    }
    let commit = parts.next()?.to_string();
    let subject = parts.next().unwrap_or_default().trim_start_matches("# ").to_string();
    Some(Stopped { commit, subject })
}

pub(crate) fn read(git_dir: &Path, branch: Option<&str>) -> Option<Operation> {
    let current = branch.map(str::to_string);
    let rebase = [git_dir.join("rebase-merge"), git_dir.join("rebase-apply")].into_iter().find(|dir| crate::fs::is_dir(dir));
    if let Some(dir) = rebase {
        let merge_backend = dir.ends_with("rebase-merge");
        if !merge_backend && !crate::fs::exists(dir.join("rebasing")) {
            return Some(Operation { kind: OperationKind::Patches, branch: current, ours: "Current".into(), theirs: "Patch".into(), message: None, done: number(&dir.join("next")), total: number(&dir.join("last")), stopped_at: None, editing: false });
        }
        let started = Started::read_for(git_dir, OperationKind::Rebase);
        let (done, total) = if merge_backend { (number(&dir.join("msgnum")), number(&dir.join("end"))) } else { (number(&dir.join("next")), number(&dir.join("last"))) };
        let stopped_at = if merge_backend { last_done(&dir) } else { text(&dir.join("original-commit")).map(|commit| Stopped { commit, subject: String::new() }) };
        let onto = text(&dir.join("onto")).map(|onto| short(&onto).to_string()).unwrap_or_default();
        let theirs = match &stopped_at {
            Some(stopped) if stopped.subject.is_empty() => short(&stopped.commit).to_string(),
            Some(stopped) => format!("{} {}", short(&stopped.commit), stopped.subject),
            None => "Commit being applied".into(),
        };
        return Some(Operation {
            kind: OperationKind::Rebase,
            branch: branch_of(text(&dir.join("head-name"))).or(current),
            ours: started.and_then(|started| started.ours).unwrap_or(onto),
            theirs,
            message: None,
            done,
            total,
            stopped_at,
            editing: merge_backend && crate::fs::exists(dir.join("amend")),
        });
    }
    let ours = current.clone().unwrap_or_else(|| "Current".into());
    let message = text(&git_dir.join("MERGE_MSG"));
    if let Some(merging) = text(&git_dir.join("MERGE_HEAD")) {
        let theirs = Started::read_for(git_dir, OperationKind::Merge).map(|started| started.theirs).or_else(|| message.as_deref().and_then(merged_name)).unwrap_or_else(|| short(merging.lines().next().unwrap_or_default()).to_string());
        return Some(Operation { kind: OperationKind::Merge, branch: current, ours, theirs, message: message.as_deref().and_then(without_comments), done: 0, total: 0, stopped_at: None, editing: false });
    }
    let picking = [(OperationKind::CherryPick, "CHERRY_PICK_HEAD"), (OperationKind::Revert, "REVERT_HEAD")].into_iter().find_map(|(kind, file)| Some((kind, text(&git_dir.join(file))?)));
    // The todo list of several commits stays when one was committed by hand before going on.
    let todo = crate::fs::read_to_string(git_dir.join("sequencer").join("todo")).unwrap_or_default();
    let todo: Vec<&str> = todo.lines().filter(|line| !line.trim().is_empty() && !line.starts_with('#')).collect();
    let listed = todo.first().and_then(|line| match line.split_whitespace().next() {
        Some("pick" | "p") => Some(OperationKind::CherryPick),
        Some("revert") => Some(OperationKind::Revert),
        _ => None,
    });
    if let Some(kind) = picking.as_ref().map(|(kind, _)| *kind).or(listed) {
        let commit = picking.map(|(_, commit)| commit).or_else(|| todo.first().and_then(|line| line.split_whitespace().nth(1)).map(str::to_string)).unwrap_or_default();
        let subject = message.as_deref().and_then(|message| message.lines().next()).unwrap_or_default().to_string();
        let theirs = if subject.is_empty() { short(&commit).to_string() } else { format!("{} {subject}", short(&commit)) };
        let stopped_at = Some(Stopped { commit, subject }).filter(|stopped| !stopped.commit.is_empty());
        return Some(Operation { kind, branch: current, ours, theirs, message: None, done: 0, total: todo.len() as u32, stopped_at, editing: false });
    }
    if let Some(squashed) = text(&git_dir.join("SQUASH_MSG")) {
        let theirs = Started::read_for(git_dir, OperationKind::Squash).map(|started| started.theirs).unwrap_or_else(|| "Squashed changes".into());
        return Some(Operation { kind: OperationKind::Squash, branch: current, ours, theirs, message: without_comments(&squashed), done: 0, total: 0, stopped_at: None, editing: false });
    }
    None
}
