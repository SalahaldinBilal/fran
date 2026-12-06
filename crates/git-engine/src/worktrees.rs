//! Worktrees: more working folders of one repository, each on its own branch.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::host::Host;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub path: PathBuf,
    /// None before the first commit.
    pub head: Option<String>,
    /// Without `refs/heads/`. None on a detached HEAD.
    pub branch: Option<String>,
    /// The repository's own folder, which can't be removed or moved.
    pub main: bool,
    pub bare: bool,
    /// Why it's locked, empty when no reason was given. None when it isn't.
    pub locked: Option<String>,
    /// Its folder is gone, so `prune` would forget it.
    pub prunable: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorktreeStart {
    /// A new branch from `start`, or from HEAD.
    #[serde(rename_all = "camelCase")]
    NewBranch { name: String, start: Option<String> },
    /// A branch no other worktree has.
    #[serde(rename_all = "camelCase")]
    Branch { name: String },
    /// A commit with no branch.
    #[serde(rename_all = "camelCase")]
    Detached { commit: String },
}

/// `git worktree list --porcelain -z`: attributes ending in NUL, a worktree ending in an empty one.
fn parse_worktrees(output: &[u8], host: &Host) -> Vec<WorktreeInfo> {
    let mut found = Vec::new();
    let mut current: Option<WorktreeInfo> = None;
    for field in output.split(|byte| *byte == 0) {
        let field = String::from_utf8_lossy(field);
        if field.is_empty() {
            found.extend(current.take());
            continue;
        }
        let (name, value) = field.split_once(' ').unwrap_or((&field, ""));
        if name == "worktree" {
            found.extend(current.take());
            current = Some(WorktreeInfo { path: host.outside(value), head: None, branch: None, main: found.is_empty(), bare: false, locked: None, prunable: None });
            continue;
        }
        let Some(worktree) = current.as_mut() else { continue };
        match name {
            "HEAD" => worktree.head = Some(value.to_string()).filter(|head| head.bytes().any(|byte| byte != b'0')),
            "branch" => worktree.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string()),
            "bare" => worktree.bare = true,
            "locked" => worktree.locked = Some(value.to_string()),
            "prunable" => worktree.prunable = Some(value.to_string()),
            _ => {}
        }
    }
    found.extend(current);
    found
}

fn refused_path(path: &Path) -> GitResult<()> {
    let text = path.to_string_lossy();
    let absolute = path.is_absolute() || crate::remote::split(path).is_some();
    if !absolute || text.starts_with('-') {
        return Err(GitError::general(format!("{text} isn't a folder Fran puts a worktree in")));
    }
    Ok(())
}

fn checked_name(name: &str, what: &str) -> GitResult<String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') {
        return Err(GitError::general(format!("\"{name}\" can't be a {what}")));
    }
    Ok(name.to_string())
}

impl Checkout {
    /// The main folder first, like git lists them.
    pub async fn worktrees(&self) -> GitResult<Vec<WorktreeInfo>> {
        let output = self.command().args(["worktree", "list", "--porcelain", "-z"]).background().run().await?;
        Ok(parse_worktrees(&output.stdout, self.git().host()))
    }

    /// A new working folder at `path`, which must be missing or empty.
    pub async fn add_worktree(self: &Arc<Self>, path: PathBuf, start: WorktreeStart) -> GitResult<()> {
        refused_path(&path)?;
        if crate::fs::exists(&path) && !crate::fs::read_dir(&path)?.is_empty() {
            return Err(GitError::general(format!("{} already has files in it. Pick an empty or new folder.", path.display())));
        }
        let command = self.command().args(["worktree", "add", "--quiet"]);
        let command = match start {
            WorktreeStart::NewBranch { name, start } => {
                let name = checked_name(&name, "branch name")?;
                let command = command.args(["-b", &name, "--end-of-options"]).path_arg(&path);
                match start {
                    Some(start) => command.arg(checked_name(&start, "commit or branch")?),
                    None => command,
                }
            }
            WorktreeStart::Branch { name } => command.arg("--end-of-options").path_arg(&path).arg(checked_name(&name, "branch name")?),
            WorktreeStart::Detached { commit } => command.args(["--detach", "--end-of-options"]).path_arg(&path).arg(checked_name(&commit, "commit")?),
        };
        // Adding one writes branch refs and the new folder's index, not this folder's, so it needs no write turn.
        command.run().await?;
        Ok(())
    }

    /// Without `force`, git refuses a worktree with changes or untracked files.
    pub async fn remove_worktree(&self, path: &Path, force: bool) -> GitResult<()> {
        refused_path(path)?;
        let command = self.command().args(["worktree", "remove"]);
        let command = if force { command.arg("--force") } else { command };
        command.arg("--end-of-options").path_arg(path).run().await?;
        Ok(())
    }

    pub async fn lock_worktree(&self, path: &Path, reason: Option<String>) -> GitResult<()> {
        refused_path(path)?;
        let command = self.command().args(["worktree", "lock"]);
        let command = match reason.as_deref().map(str::trim).filter(|reason| !reason.is_empty()) {
            Some(reason) => command.arg("--reason").arg(reason),
            None => command,
        };
        command.arg("--end-of-options").path_arg(path).run().await?;
        Ok(())
    }

    pub async fn unlock_worktree(&self, path: &Path) -> GitResult<()> {
        refused_path(path)?;
        self.command().args(["worktree", "unlock", "--end-of-options"]).path_arg(path).run().await?;
        Ok(())
    }

    pub async fn move_worktree(&self, path: &Path, to: &Path) -> GitResult<()> {
        refused_path(path)?;
        refused_path(to)?;
        self.command().args(["worktree", "move", "--end-of-options"]).path_arg(path).path_arg(to).run().await?;
        Ok(())
    }

    /// Forgets worktrees whose folder is gone.
    pub async fn prune_worktrees(&self) -> GitResult<()> {
        self.command().args(["worktree", "prune"]).run().await?;
        Ok(())
    }

    /// A new worktree on a new branch from the commit a stash was made on, with the stash applied there. The stash
    /// stays, since it's still wanted where it was made until the user drops it.
    pub async fn worktree_from_stash(self: &Arc<Self>, path: PathBuf, branch: String, stash: String) -> GitResult<()> {
        let stash = crate::oid::Oid::parse(stash.as_bytes()).map(|oid| oid.to_string()).ok_or_else(|| GitError::general("That isn't a stash"))?;
        self.add_worktree(path.clone(), WorktreeStart::NewBranch { name: branch, start: Some(format!("{stash}^1")) }).await?;
        self.git().command(&path).args(["stash", "apply", "--quiet", &stash]).run().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    #[test]
    fn porcelain_with_a_locked_detached_worktree_and_a_gone_one() {
        let output = b"worktree /code/app\0HEAD 1111111111111111111111111111111111111111\0branch refs/heads/main\0\0worktree /code/app-fix\0HEAD 2222222222222222222222222222222222222222\0detached\0locked moving disks\0\0worktree /gone\0HEAD 3333333333333333333333333333333333333333\0branch refs/heads/old\0prunable gitdir file points to non-existent location\0\0";
        let found = parse_worktrees(output, &Host::Local);
        assert_eq!(found.len(), 3);
        assert!(found[0].main && !found[1].main);
        assert_eq!((found[0].branch.as_deref(), found[1].branch.as_deref()), (Some("main"), None));
        assert_eq!(found[1].locked.as_deref(), Some("moving disks"));
        assert!(found[2].prunable.is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn worktrees_are_added_from_a_new_branch_or_a_stash_locked_moved_removed_and_pruned() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();

        let fix = repo.folder().join("app fix");
        checkout.add_worktree(fix.clone(), WorktreeStart::NewBranch { name: "fix".into(), start: None }).await.unwrap();
        assert!(fix.join("a.txt").exists());
        let listed = checkout.worktrees().await.unwrap();
        assert_eq!(listed.iter().map(|worktree| (worktree.branch.clone(), worktree.main)).collect::<Vec<_>>(), [(Some("main".into()), true), (Some("fix".into()), false)]);
        assert!(checkout.add_worktree(repo.folder().join("again"), WorktreeStart::Branch { name: "fix".into() }).await.is_err(), "a branch is in one worktree at a time");

        checkout.lock_worktree(&fix, Some("on a USB disk".into())).await.unwrap();
        assert_eq!(checkout.worktrees().await.unwrap()[1].locked.as_deref(), Some("on a USB disk"));
        assert!(checkout.remove_worktree(&fix, false).await.is_err(), "a locked worktree stays");
        checkout.unlock_worktree(&fix).await.unwrap();
        let moved = repo.folder().join("moved");
        checkout.move_worktree(&fix, &moved).await.unwrap();
        assert!(moved.join("a.txt").exists() && !fix.exists());

        std::fs::write(moved.join("a.txt"), "edited\n").unwrap();
        assert!(checkout.remove_worktree(&moved, false).await.is_err(), "changes keep it");
        checkout.remove_worktree(&moved, true).await.unwrap();
        assert_eq!(checkout.worktrees().await.unwrap().len(), 1);

        repo.write("a.txt", "stashed\n");
        repo.git(&["stash", "push", "--quiet", "--message", "for a worktree"]).await;
        let stash = repo.git(&["rev-parse", "refs/stash"]).await.trim().to_string();
        let from_stash = repo.folder().join("from-stash");
        checkout.worktree_from_stash(from_stash.clone(), "stashed-work".into(), stash).await.unwrap();
        assert_eq!(std::fs::read_to_string(from_stash.join("a.txt")).unwrap(), "stashed\n");

        std::fs::remove_dir_all(&from_stash).unwrap();
        assert!(checkout.worktrees().await.unwrap()[1].prunable.is_some());
        checkout.prune_worktrees().await.unwrap();
        assert_eq!(checkout.worktrees().await.unwrap().len(), 1);
    }

    // On Windows a git running in the folder makes the removal fail, which a closed tab's checkout did while calls
    // still held it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_closed_checkout_leaves_nothing_running_in_its_folder_also_while_still_in_use() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let tree = repo.folder().join("tree");
        checkout.add_worktree(tree.clone(), WorktreeStart::NewBranch { name: "tree".into(), start: None }).await.unwrap();

        let held = Checkout::open(repo.program(), &tree).await.unwrap();
        let (first, second) = tokio::join!(held.reads().object(b"HEAD:a.txt", 100), held.reads().info(b"HEAD"));
        assert!(first.unwrap().is_some() && second.unwrap().is_some());
        held.attributes().of(b"a.txt").await.unwrap();
        held.close().await;
        assert!(held.reads().info(b"HEAD").await.unwrap().is_some(), "a call after closing still reads");
        held.attributes().of(b"b.txt").await.unwrap();

        checkout.remove_worktree(&tree, false).await.unwrap();
        assert!(!tree.exists());
        drop(held);
    }
}
