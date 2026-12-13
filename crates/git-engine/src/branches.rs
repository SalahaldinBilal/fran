//! Local and remote branches: listing, switching, making, renaming and deleting them.

use std::collections::HashSet;
use std::sync::Arc;

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::undo::{Head, Step};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchInfo {
    /// Without `refs/heads/` or `refs/remotes/`, like `main` or `origin/main`.
    pub name: String,
    pub remote: bool,
    /// The short name of what it follows, like `origin/main`.
    pub upstream: Option<String>,
    pub current: bool,
    /// A remote's default branch, or the local one of that name.
    pub is_default: bool,
    pub commit: String,
    /// Seconds since 1970.
    pub committed_at: i64,
    pub subject: String,
}

struct FoundRef {
    name: String,
    oid: String,
    upstream: Option<String>,
    symbolic: Option<String>,
    committed_at: i64,
    subject: String,
}

fn parse_branch_ref(line: &[u8]) -> Option<FoundRef> {
    let text = |part: &[u8]| String::from_utf8_lossy(part).into_owned();
    let optional = |part: &[u8]| (!part.is_empty()).then(|| text(part));
    let mut parts = line.split(|byte| *byte == 0);
    Some(FoundRef {
        name: text(parts.next().filter(|name| !name.is_empty())?),
        oid: text(parts.next()?),
        upstream: optional(parts.next()?),
        symbolic: optional(parts.next()?),
        committed_at: text(parts.next()?).parse().unwrap_or(0),
        subject: text(parts.next()?),
    })
}

/// Names come from people and from remotes, so one that git would read as an option is refused before it's passed on.
async fn checked(checkout: &Checkout, name: &str) -> GitResult<String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') {
        return Err(GitError::general(format!("\"{name}\" can't be a branch name")));
    }
    let normal = checkout.command().args(["check-ref-format", "--branch", name]).background().text().await;
    normal.map(|text| text.trim().to_string()).map_err(|_| GitError::general(format!("\"{name}\" can't be a branch name")))
}

impl Checkout {
    /// Only branches, since a repository can have thousands of tags.
    pub async fn branches(&self) -> GitResult<Vec<BranchInfo>> {
        const FORMAT: &str = "%(refname)%00%(objectname)%00%(upstream)%00%(symref)%00%(committerdate:unix)%00%(subject)";
        let current = self.snapshot().branch.name.clone();
        let output = self.command().args(["for-each-ref", "--format", FORMAT, "refs/heads", "refs/remotes"]).background().run().await?;
        let refs: Vec<FoundRef> = output.stdout.split(|byte| *byte == b'\n').filter_map(parse_branch_ref).collect();
        // `origin/HEAD` points at the default branch of origin. Both as `origin/main` and as `main`.
        let defaults: HashSet<String> = refs
            .iter()
            .filter_map(|found| Some((found.name.strip_prefix("refs/remotes/")?.strip_suffix("HEAD")?, found.symbolic.as_deref()?.strip_prefix("refs/remotes/")?)))
            .flat_map(|(remote, target)| [Some(target.to_string()), target.strip_prefix(remote).map(str::to_string)])
            .flatten()
            .collect();
        let mut branches: Vec<BranchInfo> = refs
            .into_iter()
            .filter(|found| found.symbolic.is_none())
            .filter_map(|found| {
                let (name, remote) = match (found.name.strip_prefix("refs/heads/"), found.name.strip_prefix("refs/remotes/")) {
                    (Some(name), _) => (name.to_string(), false),
                    (_, Some(name)) => (name.to_string(), true),
                    _ => return None,
                };
                let upstream = found.upstream.as_deref().map(|upstream| upstream.strip_prefix("refs/remotes/").or_else(|| upstream.strip_prefix("refs/heads/")).unwrap_or(upstream).to_string());
                Some(BranchInfo {
                    current: !remote && current.as_deref() == Some(name.as_str()),
                    is_default: defaults.contains(&name),
                    name,
                    remote,
                    upstream,
                    commit: found.oid,
                    committed_at: found.committed_at,
                    subject: found.subject,
                })
            })
            .collect();
        branches.sort_by(|a, b| (a.remote, &a.name).cmp(&(b.remote, &b.name)));
        Ok(branches)
    }

    /// A remote branch, like `origin/feature`, gets a local branch that follows it.
    pub async fn switch_branch(self: &Arc<Self>, name: String, remote: bool) -> GitResult<Step> {
        let name = checked(self, &name).await?;
        self.write(move |checkout| async move {
            let _switching = checkout.switching();
            let from = checkout.head().await?;
            let command = if remote { checkout.command().args(["switch", "--quiet", "--track"]).arg(&name) } else { checkout.command().args(["switch", "--quiet", "--no-guess"]).arg(&name) };
            command.run().await?;
            let to = checkout.head().await?;
            let created = match (&to, remote) {
                (Head::Branch { name }, true) => Some(checkout.branch_as_it_is(name).await?),
                _ => None,
            };
            Ok(Step::Switch { from, to, created, remake: None })
        })
        .await
    }

    /// From `start`, or from where HEAD is. Switches to it.
    pub async fn create_branch(self: &Arc<Self>, name: String, start: Option<String>) -> GitResult<Step> {
        let name = checked(self, &name).await?;
        let start = match start {
            Some(start) if start.starts_with('-') => return Err(GitError::general(format!("\"{start}\" isn't a commit or branch"))),
            other => other,
        };
        self.write(move |checkout| async move {
            let _switching = checkout.switching();
            let from = checkout.head().await?;
            let mut command = checkout.command().args(["switch", "--quiet", "--no-track", "--create"]).arg(&name);
            if let Some(start) = start {
                command = command.arg(start);
            }
            command.run().await?;
            let created = checkout.branch_as_it_is(&name).await?;
            Ok(Step::Switch { from, to: Head::Branch { name }, created: Some(created), remake: None })
        })
        .await
    }

    /// A new branch called `name` that follows `upstream`, like `origin/feature`, without switching to it.
    pub async fn make_tracking_branch(self: &Arc<Self>, name: String, upstream: String) -> GitResult<()> {
        let name = checked(self, &name).await?;
        if upstream.starts_with('-') || !upstream.contains('/') {
            return Err(GitError::general(format!("\"{upstream}\" isn't a remote branch")));
        }
        self.write(move |checkout| async move {
            checkout.command().args(["branch", "--quiet", "--track", "--end-of-options"]).arg(&name).arg(&upstream).run().await?;
            checkout.reload_config().await?;
            Ok(())
        })
        .await
    }

    /// What a local branch follows, as `remote/branch`, from the config.
    pub fn upstream_of(&self, branch: &str) -> Option<(String, String)> {
        let config = self.config();
        let remote = config.text(&format!("branch.{branch}.remote"))?.to_string();
        let merge = config.text(&format!("branch.{branch}.merge"))?.strip_prefix("refs/heads/")?.to_string();
        Some((remote, merge))
    }

    /// Leaves HEAD on the commit with no branch. Git refuses when local changes would be overwritten.
    pub async fn checkout_commit(self: &Arc<Self>, commit: String) -> GitResult<Step> {
        if commit.len() < 4 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(GitError::general(format!("\"{commit}\" isn't a commit id")));
        }
        self.write(move |checkout| async move {
            let _switching = checkout.switching();
            let from = checkout.head().await?;
            checkout.command().args(["switch", "--quiet", "--detach", "--end-of-options"]).arg(&commit).run().await?;
            Ok(Step::Switch { from, to: checkout.head().await?, created: None, remake: None })
        })
        .await
    }

    pub async fn rename_branch(self: &Arc<Self>, from: String, to: String) -> GitResult<Step> {
        let from = checked(self, &from).await?;
        let to = checked(self, &to).await?;
        self.write(move |checkout| async move {
            checkout.command().args(["branch", "--move", "--end-of-options"]).arg(&from).arg(&to).run().await?;
            Ok(Step::RenameBranch { from, to })
        })
        .await
    }

    /// Without `force`, git refuses a branch whose commits aren't merged anywhere.
    pub async fn delete_branch(self: &Arc<Self>, name: String, force: bool) -> GitResult<Step> {
        let name = checked(self, &name).await?;
        self.write(move |checkout| async move {
            let branch = checkout.branch_as_it_is(&name).await?;
            checkout.command().arg("branch").arg(if force { "-D" } else { "-d" }).arg("--end-of-options").arg(&name).run().await?;
            checkout.reload_config().await?;
            Ok(Step::DeleteBranch { branch })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    #[tokio::test]
    async fn branches_are_made_switched_renamed_and_deleted() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();

        checkout.create_branch("feature/one".into(), None).await.unwrap();
        assert_eq!(checkout.snapshot().branch.name.as_deref(), Some("feature/one"));
        checkout.switch_branch("main".into(), false).await.unwrap();
        checkout.rename_branch("feature/one".into(), "feature/two".into()).await.unwrap();
        let names: Vec<(String, bool)> = checkout.branches().await.unwrap().into_iter().map(|branch| (branch.name, branch.current)).collect();
        assert_eq!(names, [("feature/two".to_string(), false), ("main".to_string(), true)]);
        checkout.delete_branch("feature/two".into(), false).await.unwrap();
        assert_eq!(checkout.branches().await.unwrap().len(), 1);

        assert!(checkout.create_branch("--orphan".into(), None).await.is_err());
        assert!(checkout.create_branch("two words".into(), None).await.is_err());
    }

    #[tokio::test]
    async fn checking_out_an_older_commit_leaves_no_branch_and_a_branch_can_start_there() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let first = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        repo.write("a.txt", "b\n");
        repo.commit_all("second").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();

        checkout.checkout_commit(first.clone()).await.unwrap();
        let branch = checkout.snapshot().branch.clone();
        assert_eq!((branch.name, branch.commit.map(|oid| oid.to_string())), (None, Some(first.clone())));
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "a\n");

        checkout.create_branch("from-first".into(), Some(first.clone())).await.unwrap();
        assert_eq!(checkout.snapshot().branch.name.as_deref(), Some("from-first"));
        assert!(checkout.checkout_commit("--orphan".into()).await.is_err());
    }

    #[tokio::test]
    async fn switching_to_a_remote_branch_makes_a_local_one_that_follows_it() {
        let origin = TestRepo::new().await;
        origin.write("a.txt", "a\n");
        origin.commit_all("first").await;
        origin.git(&["branch", "feature"]).await;
        let repo = TestRepo::new().await;
        repo.git(&["remote", "add", "origin", &origin.dir().to_string_lossy()]).await;
        repo.git(&["fetch", "--quiet", "origin"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();

        checkout.switch_branch("origin/feature".into(), true).await.unwrap();
        let local = checkout.branches().await.unwrap().into_iter().find(|branch| branch.name == "feature").unwrap();
        assert_eq!((local.current, local.upstream.as_deref()), (true, Some("origin/feature")));
    }

    #[tokio::test]
    async fn the_default_branch_is_the_remotes_and_not_a_branch_that_only_follows_it() {
        let origin = TestRepo::new().await;
        origin.write("a.txt", "a\n");
        origin.commit_all("first").await;
        origin.git(&["switch", "--quiet", "-c", "team/develop"]).await;
        let repo = TestRepo::new().await;
        repo.git(&["remote", "add", "origin", &origin.dir().to_string_lossy()]).await;
        repo.git(&["fetch", "--quiet", "origin"]).await;
        repo.git(&["remote", "set-head", "origin", "--auto"]).await;
        repo.git(&["switch", "--quiet", "-c", "main", "--track", "origin/main"]).await;
        repo.git(&["branch", "--quiet", "team/develop", "origin/team/develop"]).await;
        repo.git(&["branch", "--quiet", "--track", "fix", "origin/team/develop"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();

        let defaults: Vec<String> = checkout.branches().await.unwrap().into_iter().filter(|branch| branch.is_default).map(|branch| branch.name).collect();
        assert_eq!(defaults, ["team/develop", "origin/team/develop"]);
    }
}
