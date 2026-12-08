//! Remotes and the commands that talk to them: fetch, pull and push.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult, Problem};
use crate::helper::HelperSession;
use crate::oid::Oid;
use crate::program::Git;
use crate::run::{Cancel, GitCommand};
use crate::undo::Step;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    pub name: String,
    pub url: String,
}

/// One step of what git is doing, like "Receiving objects" at 45%.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub phase: String,
    pub percent: u8,
}

/// From a line like `remote: Counting objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s`.
pub fn parse_progress(line: &str) -> Option<Progress> {
    let line = line.strip_prefix("remote:").unwrap_or(line).trim();
    let (phase, rest) = line.split_once(':')?;
    let percent = rest.trim_start().split_once('%')?.0.trim().parse::<u8>().ok()?;
    Some(Progress { phase: phase.trim().to_string(), percent: percent.min(100) })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushOptions {
    /// Only for a branch that doesn't follow one yet. The default remote otherwise.
    pub remote: Option<String>,
    /// With a lease, so commits pushed by someone else since the last fetch are never replaced.
    #[serde(default)]
    pub force: bool,
    /// Pushes the submodule commits this branch points at first, where their remotes lack them.
    #[serde(default)]
    pub with_submodules: bool,
    /// Tags sent with the branch, by name. Filled in by the app from what the remote lacks.
    #[serde(skip_deserializing)]
    pub tags: Vec<String>,
    /// Tags taken off the remote with the branch, by name. Filled in by the app from what was deleted here.
    #[serde(skip_deserializing)]
    pub delete_tags: Vec<String>,
}

/// A tag name git could take as anything other than one tag in a refspec.
fn refspec_tag(name: &str) -> Option<&str> {
    (!name.is_empty() && !name.starts_with(['-', '+']) && !name.contains([':', '^', '~', '?', '*', '[', '\\']) && !name.chars().any(|character| character.is_whitespace() || character.is_control())).then_some(name)
}

/// How git's questions are answered while it talks to a remote, and how it's stopped.
pub struct Asking {
    pub session: Option<HelperSession>,
    /// False for work nobody started by hand, which must never pop up a window.
    pub interactive: bool,
    pub cancel: Option<Cancel>,
}

impl Asking {
    pub(crate) fn apply(&self, command: GitCommand) -> GitCommand {
        let command = match &self.session {
            Some(session) => command.helper(session),
            None => command,
        };
        if self.interactive { command } else { command.env("GCM_INTERACTIVE", "never").config("credential.interactive", "false") }
    }
}

pub(crate) fn remote_name(name: &str) -> GitResult<&str> {
    if name.is_empty() || name.starts_with('-') {
        return Err(GitError::general(format!("\"{name}\" can't be a remote's name")));
    }
    Ok(name)
}

/// Refuses what git would read as an option, and `<transport>::<address>` forms like `ext::`, which run programs.
pub fn checked_url(url: &str) -> GitResult<&str> {
    let url = url.trim();
    let transport = url.split_once("::").map(|(name, _)| name).filter(|name| !name.is_empty() && name.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '+' | '.')));
    if url.is_empty() || url.starts_with('-') || url.chars().any(char::is_control) || transport.is_some() {
        return Err(GitError::general(format!("\"{url}\" isn't an address Fran clones from")));
    }
    Ok(url)
}

/// The folder name a clone of this address gets, like git picks it: `https://host/team/app.git` gives `app`.
pub fn folder_for(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches(['/', '\\']);
    let last = url.rsplit(['/', '\\', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty() && name != "." && name != "..").then(|| name.to_string())
}

/// Clones into `into`, which must be missing or empty. A clone that fails or is stopped leaves no folder behind.
pub async fn clone_into(git: &Arc<Git>, url: &str, into: &Path, asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
    let url = checked_url(url)?;
    let parent = into.parent().filter(|parent| crate::fs::is_dir(parent)).ok_or_else(|| GitError::general(format!("{} isn't in a folder that exists", into.display())))?;
    let existed = crate::fs::exists(into);
    if existed && !crate::fs::read_dir(into)?.is_empty() {
        return Err(GitError::general(format!("{} already has files in it. Pick an empty or new folder.", into.display())));
    }
    let mut progress = progress;
    let command = asking.apply(git.command(parent).args(["clone", "--progress", "--end-of-options", url]).path_arg(into)).limit(16 * 1024 * 1024).on_progress(move |line| {
        if let Some(step) = parse_progress(line) {
            progress(step);
        }
    });
    let result = command.run_unless(asking.cancel.as_ref()).await.map(|_| ());
    drop(asking);
    if result.is_err() {
        remove_quietly(into, existed).await;
    }
    result
}

/// A stopped git on Windows may hold files for a moment after it's gone.
async fn remove_quietly(folder: &Path, keep_folder: bool) {
    for _ in 0..10 {
        if crate::fs::remove_dir_all(folder).is_ok() || !crate::fs::exists(folder) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    if keep_folder {
        let _ = crate::fs::create_dir(folder);
    }
}

/// A fetch or push stopped while it updated refs leaves their lock files, and git refuses the next one until they're
/// gone. Only locks made since the stopped run began are taken, so a git running in a terminal keeps its own.
async fn remove_locks_since(common_dir: &Path, started: SystemTime) {
    // Some file systems keep times to the second or two.
    let since = started.checked_sub(std::time::Duration::from_secs(2)).unwrap_or(started);
    let mut found = Vec::new();
    let mut folders = vec![common_dir.join("refs")];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = crate::fs::read_dir(&folder) else { continue };
        for entry in entries {
            let path = entry.path();
            if entry.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "lock") {
                found.push(path);
            }
        }
    }
    found.extend(["packed-refs.lock", "shallow.lock"].map(|name| common_dir.join(name)).into_iter().filter(|path| crate::fs::exists(path)));
    for lock in found {
        if crate::fs::metadata(&lock).and_then(|metadata| metadata.modified()).is_ok_and(|modified| modified >= since) {
            // A stopped git on Windows may hold it for a moment after it's gone.
            for _ in 0..10 {
                if crate::fs::remove_file(&lock).is_ok() || !crate::fs::exists(&lock) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

/// The lines of `FETCH_HEAD` the fetch marked for merging, and their commits. None when it marked none.
fn for_merge(fetch_head: &str) -> Option<(String, Vec<String>)> {
    let lines: Vec<&str> = fetch_head.lines().filter(|line| line.split('\t').nth(1) == Some("")).collect();
    let heads: Vec<String> = lines.iter().filter_map(|line| line.split('\t').next()).filter(|oid| Oid::parse(oid.as_bytes()).is_some()).map(str::to_string).collect();
    (!heads.is_empty()).then(|| (lines.iter().map(|line| format!("{line}\n")).collect(), heads))
}

/// A rebase prints no progress into a pipe, so its step files are read while it runs: `msgnum` of `end`.
async fn run_rebase(command: GitCommand, git_dir: PathBuf, mut report: impl FnMut(Progress) + Send) -> GitResult<()> {
    let run = command.run();
    tokio::pin!(run);
    let mut ticks = tokio::time::interval(std::time::Duration::from_millis(150));
    let read = |name: &str| crate::fs::read_to_string(git_dir.join("rebase-merge").join(name)).ok().and_then(|text| text.trim().parse::<u32>().ok());
    let mut last = None;
    loop {
        tokio::select! {
            result = &mut run => return result.map(|_| ()),
            _ = ticks.tick() => {
                if let (Some(done), Some(total)) = (read("msgnum"), read("end")) && total > 0 {
                    let percent = (done.saturating_sub(1) * 100 / total).min(100) as u8;
                    if last != Some(percent) {
                        last = Some(percent);
                        report(Progress { phase: "Rebasing".to_string(), percent });
                    }
                }
            }
        }
    }
}

/// What to integrate a pulled branch with, from `branch.<name>.rebase`, else `pull.rebase`, like `git pull` reads them.
fn rebase_mode(checkout: &Checkout, branch: &str) -> Option<&'static str> {
    let config = checkout.config();
    let value = config.text(&format!("branch.{branch}.rebase")).or_else(|| config.text("pull.rebase")).map(str::to_ascii_lowercase);
    match value.as_deref() {
        Some("true" | "yes" | "on" | "1" | "interactive" | "i") => Some("plain"),
        Some("merges" | "m") => Some("merges"),
        _ => None,
    }
}

impl Checkout {
    pub fn remotes(&self) -> Vec<Remote> {
        let config = self.config();
        let mut remotes: Vec<Remote> = config
            .names()
            .filter_map(|name| name.strip_prefix("remote.")?.strip_suffix(".url"))
            .filter_map(|name| Some(Remote { name: name.to_string(), url: crate::error::scrub(config.text(&format!("remote.{name}.url"))?) }))
            .collect();
        remotes.sort_by(|a, b| (a.name != "origin", &a.name).cmp(&(b.name != "origin", &b.name)));
        remotes
    }

    /// What the current branch follows, as remote and branch ref, from the config.
    fn upstream_of_current(&self) -> Option<(String, String)> {
        let name = self.snapshot().branch.name.clone()?;
        let config = self.config();
        let remote = config.text(&format!("branch.{name}.remote"))?.to_string();
        let merge = config.text(&format!("branch.{name}.merge"))?.to_string();
        Some((remote, merge))
    }

    /// The remote the current branch follows, else `origin`, else the first one.
    pub fn default_remote(&self) -> Option<String> {
        let remotes = self.remotes();
        let followed = self.upstream_of_current().map(|(remote, _)| remote).filter(|remote| remotes.iter().any(|known| &known.name == remote));
        followed.or_else(|| remotes.first().map(|remote| remote.name.clone()))
    }

    /// The commits on HEAD that what the current branch follows doesn't have, or no remote branch has when it follows
    /// nothing, like GitHub Desktop. Newest first, at most `limit`.
    pub async fn unpushed(&self, limit: usize) -> GitResult<Vec<String>> {
        let range: &[&str] = if self.upstream_of_current().is_some() {
            &["@{upstream}..HEAD"]
        } else if self.snapshot().branch.name.is_some() && !self.remotes().is_empty() {
            &["HEAD", "--not", "--remotes"]
        } else {
            return Ok(Vec::new());
        };
        let text = self.command().arg("rev-list").arg(format!("--max-count={limit}")).args(range).arg("--").background().text().await?;
        Ok(text.lines().map(str::to_string).collect())
    }

    /// When a fetch last wrote `FETCH_HEAD`.
    pub fn last_fetched(&self) -> Option<SystemTime> {
        let modified = |dir: &std::path::Path| crate::fs::metadata(dir.join("FETCH_HEAD")).and_then(|meta| meta.modified()).ok();
        modified(self.git_dir()).max(modified(self.common_dir()))
    }

    /// In a task of its own like a write, but without the write turn, since it never touches the index or the files.
    /// So it can be stopped half way.
    pub(crate) async fn talk_to_remote(self: &Arc<Self>, command: GitCommand, cancel: Option<Cancel>) -> GitResult<()> {
        let checkout = self.clone();
        let task = tokio::spawn(async move {
            let common = checkout.common_dir().to_path_buf();
            let started = crate::fs::off_thread(move || crate::fs::now_at(&common)).await.unwrap_or_else(|_| SystemTime::now());
            let result = command.run_unless(cancel.as_ref()).await;
            if result.as_ref().is_err_and(|error| error.problem == Problem::Cancelled) {
                remove_locks_since(checkout.common_dir(), started).await;
            }
            // A push can set what the branch follows.
            let _ = checkout.reload_config().await;
            let refreshed = checkout.refresh().await;
            result.and(refreshed.map(|_| ()))
        });
        task.await.map_err(|_| GitError::general("Talking to the remote stopped unexpectedly"))?
    }

    pub(crate) fn network(&self, verb: &str, asking: &Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitCommand {
        let mut progress = progress;
        asking.apply(self.command().args([verb, "--progress"])).limit(16 * 1024 * 1024).on_progress(move |line| {
            if let Some(step) = parse_progress(line) {
                progress(step);
            }
        })
    }

    pub async fn fetch(self: &Arc<Self>, remote: &str, asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
        let result = self.fetch_with(remote, &asking, progress).await;
        drop(asking);
        result
    }

    async fn fetch_with(self: &Arc<Self>, remote: &str, asking: &Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
        let command = self.network("fetch", asking, progress).args(["--prune", "--end-of-options", remote_name(remote)?]);
        let command = if asking.interactive { command } else { command.background() };
        self.talk_to_remote(command, asking.cancel.clone()).await
    }

    /// Objects of these refs or commit ids, like a change request's head, without writing `FETCH_HEAD` or any ref of
    /// this repository, so a pull's merge never sees them and other tools show nothing new.
    pub async fn fetch_refs(self: &Arc<Self>, remote: &str, refs: &[String], asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
        for name in refs {
            let id = name.len() >= 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
            let plain = name.starts_with("refs/") && !name.contains(':') && !name.contains("..") && !name.bytes().any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control());
            if !id && !plain {
                return Err(GitError::general(format!("\"{name}\" isn't a ref or commit Fran fetches")));
            }
        }
        let command = self.network("fetch", &asking, progress).args(["--no-write-fetch-head", "--no-tags", "--end-of-options", remote_name(remote)?]).args(refs);
        let command = if asking.interactive { command } else { command.background() };
        let result = self.talk_to_remote(command, asking.cancel.clone()).await;
        drop(asking);
        result
    }

    /// A fetch, which can be stopped, then a merge or rebase, which can't since it writes the index. Merges unless the
    /// config says to rebase, since git refuses to pick for a branch that went its own way.
    /// Returns how to take the pull back, None when it brought nothing.
    pub async fn pull(self: &Arc<Self>, asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<Option<Step>> {
        let (Some(branch), Some((remote, _))) = (self.snapshot().branch.name.clone(), self.upstream_of_current()) else {
            return Err(GitError::general("This branch doesn't follow a remote branch yet. Push it first."));
        };
        let progress = Arc::new(std::sync::Mutex::new(progress));
        let fetching = progress.clone();
        self.fetch_with(&remote, &asking, move |step| {
            if let Ok(mut report) = fetching.lock() {
                report(step);
            }
        })
        .await?;
        drop(asking);
        // Kept now, since another fetch, like one in a terminal, would rewrite `FETCH_HEAD` before the merge runs.
        let fetched = for_merge(&crate::fs::read_to_string(self.git_dir().join("FETCH_HEAD")).unwrap_or_default());
        let rebase = rebase_mode(self, &branch);
        let report = move |step: Progress| {
            if let Ok(mut report) = progress.lock() {
                report(step);
            }
        };
        report(Progress { phase: if rebase.is_some() { "Rebasing" } else { "Merging" }.to_string(), percent: 0 });
        let fast_forward = self.config().text("pull.ff").map(str::to_ascii_lowercase);
        self.write(move |checkout| async move {
            let reference = format!("refs/heads/{branch}");
            let before = checkout.commit_of(&reference).await;
            checkout.integrate(rebase, fast_forward, fetched, report).await?;
            let after = checkout.commit_of(&reference).await;
            Ok(match (before, after) {
                (Some(before), Some(after)) if before != after => Some(Step::Pull { branch, before, after }),
                _ => None,
            })
        })
        .await
    }

    async fn integrate(&self, rebase: Option<&'static str>, fast_forward: Option<String>, fetched: Option<(String, Vec<String>)>, report: impl Fn(Progress) + Send + 'static) -> GitResult<()> {
        if let Some(mode) = rebase {
            let command = self.command().arg("rebase");
            let command = if mode == "merges" { command.arg("--rebase-merges") } else { command };
            return run_rebase(command.args(["--end-of-options", "@{upstream}"]), self.git_dir().to_path_buf(), report).await;
        }
        // Git's own steps, like "Updating files: 45%", follow "Merging" on the button.
        let command = self.command().args(["merge", "--no-edit", "--progress"]).on_progress(move |line| {
            if let Some(step) = parse_progress(line) {
                report(step);
            }
        });
        let command = match fast_forward.as_deref() {
            Some("only") => command.arg("--ff-only"),
            Some("false" | "no" | "off" | "0") => command.arg("--no-ff"),
            _ => command,
        };
        let command = match fetched {
            // The same message `git pull` writes, from the same lines.
            Some((lines, heads)) => {
                let message = self.command().arg("fmt-merge-msg").stdin(lines.into_bytes()).text().await?;
                command.arg("-m").arg(message.trim()).arg("--end-of-options").args(heads)
            }
            None => command.args(["--end-of-options", "@{upstream}"]),
        };
        command.run().await?;
        Ok(())
    }

    /// Pushes the current branch to what it follows, or makes it follow the same name on `options.remote`.
    pub async fn push(self: &Arc<Self>, options: PushOptions, asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
        let Some(branch) = self.snapshot().branch.name.clone() else {
            return Err(GitError::general("Switch to a branch to push it"));
        };
        let mut command = self.network("push", &asking, progress);
        if options.force {
            command = command.args(["--force-with-lease", "--force-if-includes"]);
        }
        if options.with_submodules {
            command = command.arg("--recurse-submodules=on-demand");
        }
        let command = match self.upstream_of_current() {
            Some((remote, merge)) => command.args(["--end-of-options", remote_name(&remote)?]).arg(format!("refs/heads/{branch}:{merge}")),
            None => {
                let remote = options.remote.or_else(|| self.default_remote()).ok_or_else(|| GitError::general("This repository has no remote to push to"))?;
                command.args(["--set-upstream", "--end-of-options", remote_name(&remote)?]).arg(format!("refs/heads/{branch}:refs/heads/{branch}"))
            }
        };
        let sent = options.tags.iter().filter_map(|name| refspec_tag(name)).map(|name| format!("refs/tags/{name}:refs/tags/{name}"));
        let deleted = options.delete_tags.iter().filter_map(|name| refspec_tag(name)).map(|name| format!(":refs/tags/{name}"));
        let command = command.args(sent).args(deleted);
        let result = self.talk_to_remote(command, asking.cancel.clone()).await;
        drop(asking);
        result
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::Problem;
    use crate::testing::TestRepo;

    fn asking() -> Asking {
        Asking { session: None, interactive: true, cancel: None }
    }

    /// A bare remote next to the repository, with `main` pushed to it, and the checkout.
    async fn with_remote() -> (TestRepo, Arc<Checkout>) {
        let repo = TestRepo::new().await;
        let remote = repo.folder().join("remote.git");
        repo.command_in(repo.folder()).args(["init", "--quiet", "--bare", "--initial-branch=main"]).arg(&remote).run().await.unwrap();
        repo.git(&["remote", "add", "origin", &remote.to_string_lossy()]).await;
        repo.write("a.txt", "one\n");
        repo.commit_all("first").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        (repo, checkout)
    }

    /// Someone else's clone that pushes a commit.
    async fn push_from_elsewhere(repo: &TestRepo, file: &str) {
        let other = repo.folder().join("other");
        if !other.exists() {
            repo.command_in(repo.folder()).args(["clone", "--quiet"]).arg(repo.folder().join("remote.git")).arg(&other).run().await.unwrap();
            for (name, value) in [("user.name", "Other"), ("user.email", "other@example.com")] {
                repo.command_in(&other).args(["config", name, value]).run().await.unwrap();
            }
        }
        repo.command_in(&other).args(["pull", "--quiet", "--no-rebase"]).run().await.unwrap();
        std::fs::write(other.join(file), "theirs\n").unwrap();
        repo.command_in(&other).args(["add", "--all"]).run().await.unwrap();
        repo.command_in(&other).args(["commit", "--quiet", "--message", "theirs"]).run().await.unwrap();
        repo.command_in(&other).args(["push", "--quiet"]).run().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_branch_is_published_and_then_followed() {
        let (repo, checkout) = with_remote().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let steps = seen.clone();
        checkout.push(PushOptions::default(), asking(), move |step| steps.lock().unwrap().push(step)).await.unwrap();
        assert!(seen.lock().unwrap().iter().any(|step| step.percent == 100), "{:?}", seen.lock().unwrap());
        let branch = checkout.snapshot().branch.clone();
        assert_eq!((branch.upstream.as_deref(), branch.ahead_behind), (Some("origin/main"), Some((0, 0))));

        repo.write("a.txt", "two\n");
        repo.commit_all("second").await;
        checkout.refresh().await.unwrap();
        assert_eq!(checkout.snapshot().branch.ahead_behind, Some((1, 0)));
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        assert_eq!(checkout.snapshot().branch.ahead_behind, Some((0, 0)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn after_forking_the_branch_pushes_to_the_fork_and_the_original_is_left_alone() {
        let (repo, checkout) = with_remote().await;
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        let fork = repo.folder().join("fork.git");
        repo.command_in(repo.folder()).args(["clone", "--quiet", "--bare"]).arg(repo.folder().join("remote.git")).arg(&fork).run().await.unwrap();

        // What forking does to the remotes: the original becomes upstream, the fork origin.
        checkout.rename_remote("origin", "upstream").await.unwrap();
        checkout.add_remote("origin", &fork.to_string_lossy()).await.unwrap();
        checkout.follow_remote("main", "origin").await.unwrap();
        repo.write("b.txt", "mine\n");
        repo.commit_all("mine").await;
        checkout.refresh().await.unwrap();
        assert_eq!(checkout.default_remote().as_deref(), Some("origin"));
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();

        let tip = |folder: &std::path::Path| {
            let folder = folder.to_path_buf();
            let repo = &repo;
            async move { repo.command_in(&folder).args(["log", "-1", "--format=%s", "main"]).text().await.unwrap().trim().to_string() }
        };
        assert_eq!(tip(&fork).await, "mine");
        assert_eq!(tip(&repo.folder().join("remote.git")).await, "first");
        assert!(checkout.follow_remote("-x", "origin").await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_requests_head_comes_without_touching_fetch_head_or_refs_and_its_branch_is_followed() {
        let (repo, checkout) = with_remote().await;
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        checkout.fetch("origin", asking(), |_| {}).await.unwrap();
        // Someone's change, on a branch and under the ref a forge keeps a pull request's head in.
        let other = repo.folder().join("other");
        repo.command_in(repo.folder()).args(["clone", "--quiet"]).arg(repo.folder().join("remote.git")).arg(&other).run().await.unwrap();
        for (name, value) in [("user.name", "Other"), ("user.email", "other@example.com")] {
            repo.command_in(&other).args(["config", name, value]).run().await.unwrap();
        }
        repo.command_in(&other).args(["switch", "--quiet", "--create", "feature"]).run().await.unwrap();
        std::fs::write(other.join("b.txt"), "theirs\n").unwrap();
        repo.command_in(&other).args(["add", "--all"]).run().await.unwrap();
        repo.command_in(&other).args(["commit", "--quiet", "--message", "theirs"]).run().await.unwrap();
        repo.command_in(&other).args(["push", "--quiet", "origin", "feature", "feature:refs/pull/7/head"]).run().await.unwrap();
        let head = repo.command_in(&other).args(["rev-parse", "HEAD"]).text().await.unwrap().trim().to_string();

        let refs = || repo.git(&["for-each-ref", "--format=%(refname) %(objectname)"]);
        let fetch_head = || std::fs::read_to_string(repo.dir().join(".git/FETCH_HEAD")).unwrap_or_default();
        let (refs_before, fetch_head_before) = (refs().await, fetch_head());
        checkout.fetch_refs("origin", &["refs/pull/7/head".to_string()], asking(), |_| {}).await.unwrap();
        assert_eq!(repo.git(&["cat-file", "-t", &head]).await.trim(), "commit", "the head's commit is here");
        assert_eq!(refs().await, refs_before, "no ref was written for it");
        assert_eq!(fetch_head(), fetch_head_before, "a pull's FETCH_HEAD stays as it was");

        checkout.fetch_refs("origin", &["refs/heads/feature".to_string()], asking(), |_| {}).await.unwrap();
        checkout.make_tracking_branch("feature".into(), "origin/feature".into()).await.unwrap();
        assert_eq!(checkout.upstream_of("feature"), Some(("origin".to_string(), "feature".to_string())));
        assert_eq!(repo.git(&["rev-parse", "feature"]).await.trim(), head);
        assert_eq!(checkout.snapshot().branch.name.as_deref(), Some("main"), "making the branch doesn't switch to it");

        for refused in ["refs/pull/7/head:refs/heads/mine", "--upload-pack=touch x", "main"] {
            assert!(checkout.fetch_refs("origin", &[refused.to_string()], asking(), |_| {}).await.is_err(), "{refused}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_branch_that_went_its_own_way_is_merged_on_pull() {
        let (repo, checkout) = with_remote().await;
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        push_from_elsewhere(&repo, "b.txt").await;
        repo.write("c.txt", "mine\n");
        repo.commit_all("mine").await;

        checkout.fetch("origin", asking(), |_| {}).await.unwrap();
        assert_eq!(checkout.snapshot().branch.ahead_behind, Some((1, 1)));
        assert!(checkout.last_fetched().is_some());
        let pulled = checkout.pull(asking(), |_| {}).await.unwrap().unwrap();
        assert!(repo.dir().join("b.txt").exists() && repo.dir().join("c.txt").exists());
        assert_eq!(checkout.snapshot().branch.ahead_behind, Some((2, 0)));
        // The same message `git pull` writes, naming the branch and where it came from.
        let message = repo.git(&["log", "-1", "--format=%s"]).await;
        assert!(message.starts_with("Merge branch 'main' of "), "{message}");

        // Undone, the branch is where it was and what was fetched stays fetched.
        let kept = Arc::new(crate::discarded::Discarded::new(repo.folder().join("kept")));
        let (_, redo) = checkout.undo(pulled, kept.clone()).await.unwrap();
        assert!(!repo.dir().join("b.txt").exists() && repo.dir().join("c.txt").exists());
        assert_eq!(checkout.snapshot().branch.ahead_behind, Some((1, 1)));
        checkout.undo(redo.unwrap(), kept).await.unwrap();
        assert!(repo.dir().join("b.txt").exists());
        assert_eq!(checkout.snapshot().branch.ahead_behind, Some((2, 0)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pull_rebases_when_the_config_says_so_and_keeps_history_straight() {
        let (repo, checkout) = with_remote().await;
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        push_from_elsewhere(&repo, "b.txt").await;
        repo.write("c.txt", "mine\n");
        repo.commit_all("mine").await;
        repo.git(&["config", "pull.rebase", "true"]).await;
        checkout.refresh().await.unwrap();

        let phases = Arc::new(Mutex::new(Vec::new()));
        let seen = phases.clone();
        checkout.pull(asking(), move |step| seen.lock().unwrap().push(step.phase)).await.unwrap();
        assert_eq!(phases.lock().unwrap().last().map(String::as_str), Some("Rebasing"));
        assert_eq!(repo.git(&["log", "--format=%s"]).await.lines().collect::<Vec<_>>(), ["mine", "theirs", "first"]);
        assert_eq!(checkout.snapshot().branch.ahead_behind, Some((1, 0)));
    }

    fn locks_in(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                locks_in(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "lock") {
                found.push(path);
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn writes_dropped_at_any_moment_leave_no_lock_and_a_whole_repository() {
        use crate::commit::{CommitOptions, Picked};
        let (repo, checkout) = with_remote().await;
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        repo.git(&["config", "pull.rebase", "true"]).await;
        repo.git(&["branch", "side"]).await;
        for round in 0..12u64 {
            let moment = std::time::Duration::from_millis(round * 15);
            let file = format!("mine-{round}.txt");
            repo.write(&file, "mine
");
            checkout.refresh().await.unwrap();
            let options = CommitOptions { message: format!("mine {round}"), amend: false, sign_off: false, skip_hooks: false };
            let picked = Picked { whole: vec![file.into_bytes()], parts: Vec::new() };
            let _ = tokio::time::timeout(moment, checkout.commit(options, picked)).await;
            let _ = tokio::time::timeout(moment, checkout.switch_branch("side".into(), false)).await;
            let _ = tokio::time::timeout(moment, checkout.switch_branch("main".into(), false)).await;
            push_from_elsewhere(&repo, &format!("theirs-{round}.txt")).await;
            let _ = tokio::time::timeout(moment, checkout.pull(asking(), |_| {})).await;

            // What was started goes on in its own task, so it's waited for.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            drop(checkout.write_turn().await);
            let mut locks = Vec::new();
            locks_in(&repo.dir().join(".git"), &mut locks);
            assert!(locks.is_empty(), "round {round} left {locks:?}");
            assert!(!repo.dir().join(".git/rebase-merge").exists() && !repo.dir().join(".git/rebase-apply").exists(), "round {round} left a rebase going");
            repo.git(&["fsck", "--no-progress"]).await;
            repo.git(&["switch", "--quiet", "main"]).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_clone_is_made_and_one_that_is_stopped_leaves_no_folder() {
        let (repo, checkout) = with_remote().await;
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        let into = repo.folder().join("copy");
        clone_into(&repo.program(), &repo.folder().join("remote.git").to_string_lossy(), &into, asking(), |_| {}).await.unwrap();
        assert_eq!(std::fs::read_to_string(into.join("a.txt")).unwrap().trim(), "one");
        let again = clone_into(&repo.program(), &repo.folder().join("remote.git").to_string_lossy(), &into, asking(), |_| {}).await.unwrap_err();
        assert!(again.message.contains("already has files"), "{}", again.message);

        // A server that takes the connection and never answers, so the clone waits until it's stopped.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let held = tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                open.push(socket);
            }
        });
        let cancel = Cancel::default();
        let stopping = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            stopping.cancel();
        });
        let stuck = repo.folder().join("stuck");
        let waiting = Asking { session: None, interactive: true, cancel: Some(cancel) };
        let stopped = clone_into(&repo.program(), &format!("http://{address}/team/app.git"), &stuck, waiting, |_| {}).await.unwrap_err();
        held.abort();
        assert_eq!(stopped.problem, Problem::Cancelled, "{}", stopped.message);
        assert!(!stuck.exists());
    }

    #[tokio::test]
    async fn locks_left_by_a_stopped_fetch_are_removed_but_older_ones_are_not() {
        let (repo, checkout) = with_remote().await;
        let refs = checkout.common_dir().join("refs").join("remotes").join("origin");
        std::fs::create_dir_all(&refs).unwrap();
        // One a git in a terminal has held for a while.
        let older = checkout.common_dir().join("refs").join("heads").join("main.lock");
        std::fs::write(&older, "x").unwrap();
        let hour_ago = SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&older).unwrap().set_modified(hour_ago).unwrap();

        let started = SystemTime::now();
        let left = [refs.join("main.lock"), checkout.common_dir().join("packed-refs.lock")];
        for lock in &left {
            std::fs::write(lock, "x").unwrap();
        }
        remove_locks_since(checkout.common_dir(), started).await;
        assert!(left.iter().all(|lock| !lock.exists()));
        assert!(older.exists());
        drop(repo);
    }

    #[test]
    fn clone_addresses_that_run_programs_are_refused_and_folder_names_come_from_the_address() {
        for refused in ["ext::sh -c touch% /tmp/pwned", "fd::17", "-uploadpack=touch", ""] {
            assert!(checked_url(refused).is_err(), "{refused}");
        }
        for allowed in ["https://github.com/team/app.git", "git@github.com:team/app.git", "ssh://git@[::1]:22/team/app", r"C:\code\app"] {
            assert!(checked_url(allowed).is_ok(), "{allowed}");
        }
        assert_eq!(folder_for("https://github.com/team/app.git/").as_deref(), Some("app"));
        assert_eq!(folder_for("git@github.com:team/app.git").as_deref(), Some("app"));
        assert_eq!(folder_for("git@host:app").as_deref(), Some("app"));
        assert_eq!(folder_for(r"C:\code\app").as_deref(), Some("app"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_amended_commit_needs_a_forced_push_which_never_replaces_unseen_commits() {
        let (repo, checkout) = with_remote().await;
        let force = || PushOptions { force: true, ..Default::default() };
        let remote_log = || async { repo.command_in(&repo.folder().join("remote.git")).args(["log", "--format=%s", "main"]).text().await.unwrap() };
        checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap();
        repo.git(&["commit", "--quiet", "--amend", "--message", "first, reworded"]).await;
        checkout.refresh().await.unwrap();

        let refused = checkout.push(PushOptions::default(), asking(), |_| {}).await.unwrap_err();
        assert_eq!(refused.problem, Problem::Rejected, "{}", refused.message);
        checkout.push(force(), asking(), |_| {}).await.unwrap();
        assert_eq!(remote_log().await.trim(), "first, reworded");

        // Someone else pushes, and a fetch nobody looked at brings it in. A forced push must not throw it away.
        push_from_elsewhere(&repo, "b.txt").await;
        repo.git(&["commit", "--quiet", "--amend", "--message", "first, again"]).await;
        let unseen = checkout.push(force(), asking(), |_| {}).await.unwrap_err();
        assert_eq!(unseen.problem, Problem::Rejected, "{}", unseen.message);
        checkout.fetch("origin", Asking { session: None, interactive: false, cancel: None }, |_| {}).await.unwrap();
        let fetched = checkout.push(force(), asking(), |_| {}).await.unwrap_err();
        assert_eq!(fetched.problem, Problem::Rejected, "{}", fetched.message);
        assert_eq!(remote_log().await.lines().next(), Some("theirs"));
    }
}
