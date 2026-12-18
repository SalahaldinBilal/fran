//! Submodules: listing them with their state, the commits a submodule moved by, and setting them up, updating,
//! adding and removing them. Paths and addresses come from the repository, so a path that leaves the checkout, goes
//! through a link or starts with `-` is refused, and git's own `protocol.file.allow=user` keeps `file` and `ext` off.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::history::{CommitFile, CommitSummary};
use crate::oid::Oid;
use crate::paths::to_os;
use crate::remotes::{Asking, Progress, checked_url};
use crate::run::GitCommand;

const GITLINK: &str = "160000";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleState {
    /// Checked out at the commit the repository records.
    Clean,
    /// Checked out at another commit.
    Moved,
    /// Not cloned into its folder yet.
    NotSetUp,
    /// Both sides of a merge moved it.
    Conflict,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleInfo {
    /// From the repository's root, with `/`.
    pub path: String,
    pub name: Option<String>,
    pub url: Option<String>,
    /// The branch `.gitmodules` says it follows.
    pub branch: Option<String>,
    /// The commit the repository records for it.
    pub recorded: Option<String>,
    /// The commit its folder is on.
    pub checked_out: Option<String>,
    pub state: SubmoduleState,
}

/// What a submodule moved by between two commits, read from its own repository.
#[derive(Debug, Clone, Default)]
pub struct SubmoduleChanges {
    /// Newest first. The commits dropped when it went back.
    pub commits: Vec<CommitSummary>,
    pub back: bool,
    pub files: Vec<CommitFile>,
    /// Commits it should have but doesn't, so they have to be fetched first.
    pub missing: Vec<String>,
    /// The new commit is on one of its remote branches.
    pub on_remote: bool,
}

/// A path from the repository that stays inside it, without going through a link on disk.
pub fn safe_path(root: &Path, path: &str) -> GitResult<PathBuf> {
    let refused = || GitError::general(format!("\"{path}\" isn't a folder inside this repository"));
    if path.is_empty() || path.starts_with('-') {
        return Err(refused());
    }
    let mut at = root.to_path_buf();
    for component in Path::new(path).components() {
        let Component::Normal(part) = component else {
            return Err(refused());
        };
        at.push(part);
        if crate::fs::symlink_metadata(&at).is_ok_and(|found| found.is_symlink()) {
            return Err(refused());
        }
    }
    Ok(at)
}

/// `name.path`, `name.url` and `name.branch` from `.gitmodules`, by path.
fn parse_gitmodules(output: &[u8]) -> HashMap<String, (String, Option<String>, Option<String>)> {
    let mut by_name: HashMap<String, (Option<String>, Option<String>, Option<String>)> = HashMap::new();
    for entry in output.split(|byte| *byte == 0).filter(|entry| !entry.is_empty()) {
        let text = String::from_utf8_lossy(entry);
        let Some((key, value)) = text.split_once('\n') else { continue };
        let Some(rest) = key.strip_prefix("submodule.") else { continue };
        let Some((name, field)) = rest.rsplit_once('.') else { continue };
        let slot = by_name.entry(name.to_string()).or_default();
        match field {
            "path" => slot.0 = Some(value.to_string()),
            "url" => slot.1 = Some(value.to_string()),
            "branch" => slot.2 = Some(value.to_string()),
            _ => {}
        }
    }
    by_name.into_iter().filter_map(|(name, (path, url, branch))| Some((path?, (name, url, branch)))).collect()
}

fn checked_commit(text: &str) -> GitResult<String> {
    Oid::parse(text.as_bytes()).map(|oid| oid.to_string()).ok_or_else(|| GitError::general(format!("\"{text}\" isn't a commit id")))
}

impl Checkout {
    /// This repository's own submodules, not theirs. Paths sorted.
    pub async fn submodules(&self) -> GitResult<Vec<SubmoduleInfo>> {
        let staged = self.command().args(["ls-files", "--stage", "-z"]).background().run().await?;
        let mut recorded: Vec<(String, String, bool)> = Vec::new();
        for entry in staged.stdout.split(|byte| *byte == 0).filter(|entry| entry.starts_with(GITLINK.as_bytes())) {
            let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else { continue };
            let head: Vec<&[u8]> = entry[..tab].split(|byte| *byte == b' ').collect();
            let path = String::from_utf8_lossy(&entry[tab + 1..]).into_owned();
            let commit = String::from_utf8_lossy(head.get(1).copied().unwrap_or_default()).into_owned();
            let stage = head.get(2).is_some_and(|stage| *stage != b"0");
            match recorded.iter_mut().find(|(known, ..)| *known == path) {
                Some(found) => found.2 = true,
                None => recorded.push((path, commit, stage)),
            }
        }
        let modules = match crate::fs::metadata(self.root().join(".gitmodules")) {
            Ok(_) => {
                let output = self.command().args(["config", "--file", ".gitmodules", "--null", "--get-regexp", r"^submodule\."]).background().output().await?;
                parse_gitmodules(&output.stdout)
            }
            Err(_) => HashMap::new(),
        };
        let mut found = Vec::new();
        for (path, commit, conflict) in recorded {
            let (name, url, branch) = modules.get(&path).cloned().map_or((None, None, None), |(name, url, branch)| (Some(name), url, branch));
            let folder = safe_path(self.root(), &path).ok();
            let set_up = folder.as_ref().is_some_and(|folder| crate::fs::exists(folder.join(".git")));
            let checked_out = match (&folder, set_up) {
                (Some(folder), true) => self.git().command(folder).args(["rev-parse", "--verify", "--quiet", "HEAD"]).background().text().await.ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty()),
                _ => None,
            };
            let state = match (conflict, set_up, &checked_out) {
                (true, ..) => SubmoduleState::Conflict,
                (_, false, _) => SubmoduleState::NotSetUp,
                (_, true, Some(at)) if *at == commit => SubmoduleState::Clean,
                _ => SubmoduleState::Moved,
            };
            found.push(SubmoduleInfo { path, name, url: url.map(|url| crate::error::scrub(&url)), branch, recorded: Some(commit).filter(|commit| !commit.is_empty()), checked_out, state });
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(found)
    }

    /// The submodule's own folder as a checkout, refused when it isn't set up or its path isn't safe.
    pub async fn submodule_checkout(&self, path: &str) -> GitResult<Arc<Checkout>> {
        let folder = safe_path(self.root(), path)?;
        if !crate::fs::exists(folder.join(".git")) {
            return Err(GitError::general(format!("{path} isn't set up yet")));
        }
        Checkout::open(self.git().clone(), &folder).await
    }

    /// What the submodule at `path` moved by, from `old` to `new`, read from its own repository.
    pub async fn submodule_changes(&self, path: &str, old: &str, new: &str) -> GitResult<SubmoduleChanges> {
        let (old, new) = (checked_commit(old)?, checked_commit(new)?);
        let inner = self.submodule_checkout(path).await?;
        let missing: Vec<String> = {
            let mut missing = Vec::new();
            for commit in [&old, &new] {
                if inner.commit_of(commit).await.is_none() {
                    missing.push(commit.clone());
                }
            }
            missing
        };
        if !missing.is_empty() {
            return Ok(SubmoduleChanges { missing, ..SubmoduleChanges::default() });
        }
        let ahead = inner.commits_between(&old, &new).await?;
        let (commits, back) = if ahead.is_empty() { (inner.commits_between(&new, &old).await?, true) } else { (ahead, false) };
        let files = inner.files_between(&old, &new).await?.files;
        let remote = inner.command().args(["branch", "--remotes", "--contains", &new]).background().text().await.unwrap_or_default();
        Ok(SubmoduleChanges { commits, back, files, missing: Vec::new(), on_remote: !remote.trim().is_empty() })
    }

    fn submodule_paths(&self, paths: &[String]) -> GitResult<Vec<std::ffi::OsString>> {
        paths.iter().map(|path| safe_path(self.root(), path).map(|_| to_os(path.as_bytes()))).collect()
    }

    /// Sets up and checks out the recorded commit of these submodules, or all of them, and theirs too. Fetches what's
    /// missing, so it asks like a fetch.
    pub async fn update_submodules(self: &Arc<Self>, paths: Vec<String>, asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
        let paths = self.submodule_paths(&paths)?;
        let mut progress = progress;
        let command = asking.apply(self.command()).args(["submodule", "update", "--init", "--recursive", "--progress", "--"]).args(paths).limit(16 * 1024 * 1024).on_progress(move |line| {
            if let Some(step) = crate::remotes::parse_progress(line) {
                progress(step);
            }
        });
        let result = self.talk_to_remote(command, asking.cancel.clone()).await;
        drop(asking);
        result
    }

    /// Points `.gitmodules` and the config at the addresses the repository records, after one changed.
    pub async fn sync_submodules(self: &Arc<Self>) -> GitResult<()> {
        self.write(|checkout| async move {
            checkout.command().args(["submodule", "sync", "--recursive"]).run().await?;
            checkout.reload_config().await
        })
        .await
    }

    /// Clones `url` into `path` and records it. The new `.gitmodules` and the submodule are staged, like git does.
    pub async fn add_submodule(self: &Arc<Self>, url: String, path: String, asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
        let url = checked_url(&url)?.to_string();
        let folder = safe_path(self.root(), &path)?;
        if crate::fs::exists(&folder) && !crate::fs::read_dir(&folder)?.is_empty() {
            return Err(GitError::general(format!("{path} already has files in it")));
        }
        let mut progress = progress;
        let command: GitCommand = asking.apply(self.command()).args(["submodule", "add", "--progress", "--"]).arg(&url).arg(to_os(path.as_bytes())).limit(16 * 1024 * 1024).on_progress(move |line| {
            if let Some(step) = crate::remotes::parse_progress(line) {
                progress(step);
            }
        });
        let result = self.write(move |_| async move { command.run().await.map(|_| ()) }).await;
        drop(asking);
        result
    }

    /// Takes the submodule out of the repository and its folder off the disk. Staged, like `git rm`.
    pub async fn remove_submodule(self: &Arc<Self>, path: String) -> GitResult<()> {
        let paths = self.submodule_paths(std::slice::from_ref(&path))?;
        self.write(move |checkout| async move {
            checkout.command().args(["submodule", "deinit", "--force", "--"]).args(paths.clone()).run().await?;
            checkout.command().args(["rm", "--quiet", "--force", "--"]).args(paths).run().await?;
            checkout.reload_config().await
        })
        .await
    }

    pub async fn set_submodule_url(self: &Arc<Self>, path: String, url: String) -> GitResult<()> {
        let url = checked_url(&url)?.to_string();
        let paths = self.submodule_paths(std::slice::from_ref(&path))?;
        self.write(move |checkout| async move {
            checkout.command().args(["submodule", "set-url", "--"]).args(paths).arg(&url).run().await?;
            checkout.reload_config().await
        })
        .await
    }

    /// None follows the remote's default branch again.
    pub async fn set_submodule_branch(self: &Arc<Self>, path: String, branch: Option<String>) -> GitResult<()> {
        let paths = self.submodule_paths(std::slice::from_ref(&path))?;
        let branch = branch.map(|branch| branch.trim().to_string()).filter(|branch| !branch.is_empty());
        if branch.as_deref().is_some_and(|branch| branch.starts_with('-')) {
            return Err(GitError::general("That can't be a branch name"));
        }
        self.write(move |checkout| async move {
            let command = checkout.command().args(["submodule", "set-branch"]);
            let command = match &branch {
                Some(branch) => command.arg("--branch").arg(branch),
                None => command.arg("--default"),
            };
            command.arg("--").args(paths).run().await?;
            Ok(())
        })
        .await
    }

    /// Submodules whose commit in HEAD isn't on any of their remote branches, so a push of this branch would point at
    /// something nobody else can fetch.
    pub async fn unpushed_submodules(&self) -> GitResult<Vec<String>> {
        let mut unpushed = Vec::new();
        for submodule in self.submodules().await? {
            let Some(commit) = self.command().args(["rev-parse", "--verify", "--quiet"]).arg(format!("HEAD:{}", submodule.path)).background().text().await.ok().map(|text| text.trim().to_string()) else { continue };
            let Ok(inner) = self.submodule_checkout(&submodule.path).await else { continue };
            if inner.commit_of(&commit).await.is_none() {
                continue;
            }
            let remote = inner.command().args(["branch", "--remotes", "--contains", &commit]).background().text().await.unwrap_or_default();
            if remote.trim().is_empty() {
                unpushed.push(submodule.path);
            }
        }
        Ok(unpushed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remotes::PushOptions;
    use crate::testing::TestRepo;

    fn asking() -> Asking {
        Asking { session: None, interactive: true, cancel: None }
    }

    /// A library with two commits and its bare remote, and an app that has it as `vendor/lib` at the first one.
    async fn app_with_library() -> (TestRepo, PathBuf, Vec<String>) {
        let repo = TestRepo::new().await;
        let library = repo.folder().join("library");
        let remote = repo.folder().join("library.git");
        repo.command_in(repo.folder()).args(["init", "--quiet", "--bare", "--initial-branch=main"]).arg(&remote).run().await.unwrap();
        repo.command_in(repo.folder()).args(["clone", "--quiet"]).arg(&remote).arg(&library).run().await.unwrap();
        let in_library = |args: &[&str]| repo.command_in(&library).args(args.iter().copied()).text();
        for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgSign", "false")] {
            in_library(&["config", key, value]).await.unwrap();
        }
        let mut commits = Vec::new();
        for (file, text) in [("lib.txt", "one\n"), ("lib.txt", "two\n")] {
            std::fs::write(library.join(file), text).unwrap();
            in_library(&["add", "--all"]).await.unwrap();
            in_library(&["commit", "--quiet", "--message", &format!("lib {}", text.trim())]).await.unwrap();
            commits.push(in_library(&["rev-parse", "HEAD"]).await.unwrap().trim().to_string());
        }
        in_library(&["push", "--quiet", "origin", "main"]).await.unwrap();
        repo.write("app.txt", "app\n");
        repo.git(&["-c", "protocol.file.allow=always", "submodule", "add", "--quiet", &remote.to_string_lossy(), "vendor/lib"]).await;
        repo.command_in(&repo.dir().join("vendor/lib")).args(["checkout", "--quiet", &commits[0]]).run().await.unwrap();
        repo.commit_all("with the library").await;
        (repo, remote, commits)
    }

    #[test]
    fn paths_that_leave_the_repository_are_refused() {
        let root = std::env::temp_dir();
        for path in ["../outside", "-c", "/etc", "a/../../b", ""] {
            assert!(safe_path(&root, path).is_err(), "{path}");
        }
        assert!(safe_path(&root, "vendor/lib").is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_moved_submodule_lists_the_commits_between_and_its_files_and_going_back_lists_them_as_dropped() {
        let (repo, _, commits) = app_with_library().await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let listed = checkout.submodules().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].path.as_str(), listed[0].name.as_deref(), &listed[0].state), ("vendor/lib", Some("vendor/lib"), &SubmoduleState::Clean));
        assert_eq!(listed[0].recorded.as_deref(), Some(commits[0].as_str()));

        repo.command_in(&repo.dir().join("vendor/lib")).args(["checkout", "--quiet", &commits[1]]).run().await.unwrap();
        assert_eq!(checkout.submodules().await.unwrap()[0].state, SubmoduleState::Moved);
        let forward = checkout.submodule_changes("vendor/lib", &commits[0], &commits[1]).await.unwrap();
        assert_eq!(forward.commits.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(), ["lib two"]);
        assert!(!forward.back && forward.on_remote);
        assert_eq!(forward.files.iter().map(|file| String::from_utf8_lossy(&file.path).into_owned()).collect::<Vec<_>>(), ["lib.txt"]);
        let back = checkout.submodule_changes("vendor/lib", &commits[1], &commits[0]).await.unwrap();
        assert!(back.back);
        assert_eq!(back.commits.len(), 1);

        let unknown = "0123456789012345678901234567890123456789";
        assert_eq!(checkout.submodule_changes("vendor/lib", &commits[0], unknown).await.unwrap().missing, [unknown]);
        assert!(checkout.submodule_changes("../library", &commits[0], &commits[1]).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_submodule_follows_the_ignore_rule_in_gitmodules() {
        let (repo, _, commits) = app_with_library().await;
        std::fs::write(repo.dir().join("vendor/lib/lib.txt"), "edited\n").unwrap();
        std::fs::write(repo.dir().join("vendor/lib/new.txt"), "new\n").unwrap();
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        repo.git(&["config", "--file", ".gitmodules", "submodule.vendor/lib.ignore", "none"]).await;
        let snapshot = checkout.refresh().await.unwrap();
        let entry = snapshot.find(b"vendor/lib").expect("work inside shows with ignore = none");
        assert!(entry.submodule.modified && entry.submodule.untracked);

        repo.git(&["config", "--file", ".gitmodules", "submodule.vendor/lib.ignore", "dirty"]).await;
        assert!(checkout.refresh().await.unwrap().find(b"vendor/lib").is_none(), "work inside is left out with ignore = dirty");

        repo.command_in(&repo.dir().join("vendor/lib")).args(["checkout", "--quiet", "--force", &commits[1]]).run().await.unwrap();
        assert!(checkout.refresh().await.unwrap().find(b"vendor/lib").is_some_and(|entry| entry.submodule.moved), "a moved commit still shows");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn discarding_a_submodule_throws_away_the_work_inside_and_undo_brings_it_and_its_commit_back() {
        let (repo, _, commits) = app_with_library().await;
        let library = repo.dir().join("vendor/lib");
        repo.command_in(&library).args(["checkout", "--quiet", &commits[1]]).run().await.unwrap();
        std::fs::write(library.join("lib.txt"), "edited\n").unwrap();
        std::fs::write(library.join("new.txt"), "new\n").unwrap();
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let kept = Arc::new(crate::discarded::Discarded::new(repo.folder().join("kept")));
        let head = || async { repo.command_in(&library).args(["rev-parse", "HEAD"]).text().await.unwrap().trim().to_string() };
        let read = |name: &str| std::fs::read_to_string(library.join(name)).ok().map(|text| text.replace("\r\n", "\n"));

        let step = checkout.discard(vec![b"vendor/lib".to_vec()], true, Some(kept.clone())).await.unwrap().expect("a step to undo");
        assert_eq!((read("lib.txt").as_deref(), read("new.txt"), head().await), (Some("one\n"), None, commits[0].clone()), "clean, on its recorded commit");
        assert!(checkout.refresh().await.unwrap().find(b"vendor/lib").is_none());

        let (_, back) = checkout.undo(step, kept.clone()).await.unwrap();
        assert_eq!((read("lib.txt").as_deref(), read("new.txt").as_deref(), head().await), (Some("edited\n"), Some("new\n"), commits[1].clone()), "Undo puts back the work and the commit it was on");
        assert!(std::fs::exists(repo.dir().join("vendor/lib/.git")).unwrap(), "the submodule's folder stays");

        checkout.undo(back.expect("a step to redo"), kept).await.unwrap();
        assert_eq!((read("lib.txt").as_deref(), read("new.txt"), head().await), (Some("one\n"), None, commits[0].clone()), "Redo throws it away again");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_submodule_that_isnt_set_up_is_set_up_at_its_recorded_commit_and_a_removed_one_goes() {
        let (repo, _, commits) = app_with_library().await;
        // Git only clones a submodule from a local folder when the user's own config allows it, so this one is set up
        // again from what `.git/modules` keeps.
        repo.git(&["submodule", "deinit", "--quiet", "--force", "vendor/lib"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        assert_eq!(checkout.submodules().await.unwrap()[0].state, SubmoduleState::NotSetUp);
        assert!(checkout.submodule_checkout("vendor/lib").await.is_err());

        checkout.update_submodules(Vec::new(), asking(), |_| {}).await.unwrap();
        let listed = checkout.submodules().await.unwrap();
        assert_eq!((&listed[0].state, listed[0].checked_out.as_deref()), (&SubmoduleState::Clean, Some(commits[0].as_str())));

        checkout.remove_submodule("vendor/lib".into()).await.unwrap();
        assert!(checkout.submodules().await.unwrap().is_empty());
        assert!(!repo.dir().join("vendor/lib/lib.txt").exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_submodule_commit_only_made_here_is_found_and_pushed_with_the_branch() {
        let (repo, remote, _) = app_with_library().await;
        let app_remote = repo.folder().join("app.git");
        repo.command_in(repo.folder()).args(["init", "--quiet", "--bare", "--initial-branch=main"]).arg(&app_remote).run().await.unwrap();
        repo.git(&["remote", "add", "origin", &app_remote.to_string_lossy()]).await;
        let inner = repo.dir().join("vendor/lib");
        repo.command_in(&inner).args(["switch", "--quiet", "main"]).run().await.unwrap();
        for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgSign", "false")] {
            repo.command_in(&inner).args(["config", key, value]).run().await.unwrap();
        }
        std::fs::write(inner.join("lib.txt"), "made here\n").unwrap();
        repo.command_in(&inner).args(["commit", "--quiet", "-am", "lib here"]).run().await.unwrap();
        repo.commit_all("point at the new library commit").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        assert_eq!(checkout.unpushed_submodules().await.unwrap(), ["vendor/lib"]);

        checkout.push(PushOptions { remote: Some("origin".into()), with_submodules: true, ..Default::default() }, asking(), |_| {}).await.unwrap();
        let on_library_remote = repo.command_in(repo.folder()).arg("--git-dir").arg(&remote).args(["log", "-1", "--format=%s", "main"]).text().await.unwrap();
        assert_eq!(on_library_remote.trim(), "lib here");
        assert!(checkout.unpushed_submodules().await.unwrap().is_empty());
    }
}
