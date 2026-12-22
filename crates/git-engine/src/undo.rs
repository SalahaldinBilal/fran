//! What Fran did to a repository, kept so it can be taken back. Every step says where refs and HEAD were before and
//! after, and taking it back is refused when they moved since, so nothing done meanwhile is thrown away. Taking a step
//! back returns its opposite, which takes it forward again, so Redo is the same code as Undo.

use std::collections::BTreeSet;
use std::hash::Hasher;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::discarded::Discarded;
use crate::error::{GitError, GitResult};
use crate::message::CommitMessage;
use crate::paths::{absolute, is_within, nul_list};
use crate::status::{Kind, Snapshot};
use crate::tags::Tag;

const FROM_STDIN: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Head {
    Branch { name: String },
    Detached { commit: String },
}

/// What a file on disk held, to tell whether it changed since. None where there was nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    bytes: u64,
    hash: u64,
}

/// A branch as it was, to make it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    pub name: String,
    pub at: String,
    /// The remote and the ref it follows there.
    pub upstream: Option<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Step {
    /// Moving HEAD's ref from `before` to `after`, None where there was no commit yet. Undone, it goes back to
    /// `before`, and the index entries of `paths` go back to `index`.
    #[serde(rename_all = "camelCase")]
    Commit {
        head: Head,
        before: Option<String>,
        after: Option<String>,
        /// The real index as a tree before, None when it had conflicts.
        index: Option<String>,
        /// What the index holds for `paths` after, so something staged since isn't thrown away.
        expected: Option<String>,
        paths: Vec<Vec<u8>>,
        message: String,
        amend: bool,
        /// Taking this step makes the commit again.
        redoing: bool,
    },
    /// A branch switch or a commit checked out. `created` is a branch it made, and `remake` one to make again first.
    #[serde(rename_all = "camelCase")]
    Switch { from: Head, to: Head, created: Option<Branch>, remake: Option<Branch> },
    #[serde(rename_all = "camelCase")]
    RenameBranch { from: String, to: String },
    #[serde(rename_all = "camelCase")]
    DeleteBranch { branch: Branch },
    /// A deleted branch made again, so taking it deletes it once more.
    #[serde(rename_all = "camelCase")]
    MakeBranch { branch: Branch },
    #[serde(rename_all = "camelCase")]
    Pull { branch: String, before: String, after: String },
    /// Without `files` only the branch moves back, for a reset that kept the changes.
    #[serde(rename_all = "camelCase")]
    Moved { label: String, head: Head, before: String, after: String, files: bool },
    #[serde(rename_all = "camelCase")]
    MakeTag { tag: Tag },
    #[serde(rename_all = "camelCase")]
    DeleteTag { tag: Tag },
    /// `message` is the line it was listed with, like `On main: try the parser`.
    #[serde(rename_all = "camelCase")]
    DropStash { id: String, message: String },
    /// A dropped stash put back, so taking this drops it again.
    #[serde(rename_all = "camelCase")]
    StoreStash { id: String, message: String },
    #[serde(rename_all = "camelCase")]
    Discard {
        /// The copy in `Discarded`, None when nothing was on disk.
        kept: Option<String>,
        /// The index as a tree before, when staged changes were thrown away too.
        index: Option<String>,
        /// The index as a tree right after, so something staged since isn't thrown away.
        staged: Option<String>,
        /// What each path held right after, so a later edit isn't overwritten.
        files: Vec<(Vec<u8>, Option<Fingerprint>)>,
        lines: bool,
        /// Discarded work put back from its copy, so taking this step puts back what that replaced.
        #[serde(default)]
        restored: bool,
        /// Submodules discarded, with where each one's HEAD was. `files` holds the work inside them.
        #[serde(default)]
        submodules: Vec<(Vec<u8>, Head)>,
        /// Conflicted paths with their versions in the index, each as `mode id stage`. `index` can't hold those.
        #[serde(default)]
        conflicts: Vec<(Vec<u8>, Vec<String>)>,
    },
}

/// What taking a step gives the window.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Undone {
    /// The message of an undone commit, for the commit box.
    pub message: Option<CommitMessage>,
    /// The message of a commit made again, to take out of the commit box when it's still there.
    pub committed: Option<CommitMessage>,
}

fn shown(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn stash_name(line: &str) -> String {
    let (branch, message, by_desktop) = crate::stash::parse_subject(line);
    match (by_desktop, branch) {
        (true, Some(branch)) => format!("changes on {branch}"),
        _ => message,
    }
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

fn files_named(paths: &[Vec<u8>]) -> String {
    match paths {
        [one] => shown(one),
        many => format!("{} files", many.len()),
    }
}

impl Step {
    /// What it was, for "Undo ...".
    pub fn label(&self) -> String {
        match self {
            Self::Commit { message, amend, .. } => {
                let subject = message.lines().next().unwrap_or_default().trim();
                if *amend { format!("amending \"{subject}\"") } else { format!("commit \"{subject}\"") }
            }
            Self::Switch { created: Some(branch), .. } => format!("creating {}", branch.name),
            Self::Switch { to: Head::Branch { name }, .. } => format!("switching to {name}"),
            Self::Switch { to: Head::Detached { commit }, .. } => format!("checking out {}", short(commit)),
            Self::RenameBranch { from, to } => format!("renaming {from} to {to}"),
            Self::DeleteBranch { branch } => format!("deleting {}", branch.name),
            Self::MakeBranch { branch } => format!("making {} again", branch.name),
            Self::Pull { branch, .. } => format!("pull into {branch}"),
            Self::Moved { label, .. } => label.clone(),
            Self::MakeTag { tag } => format!("creating tag {}", tag.name),
            Self::DeleteTag { tag } => format!("deleting tag {}", tag.name),
            Self::DropStash { message, .. } => format!("dropping stash \"{}\"", stash_name(message)),
            Self::StoreStash { message, .. } => format!("bringing back stash \"{}\"", stash_name(message)),
            Self::Discard { files, restored: true, .. } => format!("restoring {}", files_named(&files.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>())),
            Self::Discard { files, lines: true, .. } => format!("discarding lines in {}", files.first().map(|(path, _)| shown(path)).unwrap_or_default()),
            Self::Discard { files, submodules, .. } => format!("discarding {}", files_named(&outside_submodules(files.iter().map(|(path, _)| path.clone()), submodules))),
        }
    }
}

pub fn fingerprint(file: &Path) -> Option<Fingerprint> {
    let found = crate::fs::symlink_metadata(file).ok()?;
    let mut hasher = Fnv::default();
    let mut bytes = 0;
    if found.is_dir() {
        let mut names: Vec<_> = crate::fs::read_dir(file).ok()?.into_iter().map(|item| item.file_name()).collect();
        names.sort();
        for name in names {
            hasher.write(name.to_string_lossy().as_bytes());
            let inner = fingerprint(&file.join(&name)).unwrap_or(Fingerprint { bytes: 0, hash: 0 });
            hasher.write_u64(inner.hash);
            bytes += inner.bytes;
        }
    } else if found.is_symlink() {
        hasher.write(crate::fs::read_link(file).ok()?.as_bytes());
    } else {
        let content = crate::fs::read(file).ok()?;
        bytes = content.len() as u64;
        hasher.write(&content);
    }
    Some(Fingerprint { bytes, hash: hasher.finish() })
}

/// FNV-1a, which stays the same across Rust versions, so a journal from an older Fran still matches.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

fn moved(what: &str) -> GitError {
    GitError::general(format!("{what} changed since, so this would throw that away"))
}

/// The paths not inside a submodule, and the submodules' folders.
fn outside_submodules(paths: impl Iterator<Item = Vec<u8>>, submodules: &[(Vec<u8>, Head)]) -> Vec<Vec<u8>> {
    let inside = |path: &[u8]| submodules.iter().any(|(folder, _)| path.len() > folder.len() && path.starts_with(folder) && path[folder.len()] == b'/');
    paths.filter(|path| !inside(path)).chain(submodules.iter().map(|(folder, _)| folder.clone())).collect()
}

pub(crate) fn conflicts_among(snapshot: &Snapshot, paths: &[Vec<u8>]) -> Vec<(Vec<u8>, Vec<String>)> {
    let versions = |path: &Vec<u8>| match snapshot.find(path)?.kind {
        Kind::Unmerged(sides) => Some(sides.iter().zip(1..).filter(|(side, _)| side.mode != 0).map(|(side, stage)| format!("{:06o} {} {stage}", side.mode, side.oid)).collect()),
        _ => None,
    };
    paths.iter().filter_map(|path| Some((path.clone(), versions(path)?))).collect()
}

fn without_slash(path: &[u8]) -> &[u8] {
    path.strip_suffix(b"/").unwrap_or(path)
}

/// The paths among `paths` that are in `changed`, a folder counting for what's below it.
fn among(paths: &[Vec<u8>], changed: &[Vec<u8>]) -> Vec<String> {
    let paths: BTreeSet<&[u8]> = paths.iter().map(|path| without_slash(path)).collect();
    paths.into_iter().filter(|path| changed.iter().any(|changed| is_within(changed, path))).map(shown).collect()
}

fn staged_since(paths: Vec<String>) -> GitResult<()> {
    let named = match paths.as_slice() {
        [] => return Ok(()),
        [one] => one.clone(),
        many => format!("{} of these files", many.len()),
    };
    Err(GitError::general(format!("{named} was staged again since, so this would throw that away")))
}

impl Checkout {
    pub(crate) async fn head(&self) -> GitResult<Head> {
        if let Ok(name) = self.command().args(["symbolic-ref", "--quiet", "HEAD"]).text().await {
            let name = name.trim();
            return Ok(Head::Branch { name: name.strip_prefix("refs/heads/").unwrap_or(name).to_string() });
        }
        let commit = self.command().args(["rev-parse", "--verify", "HEAD"]).text().await?;
        Ok(Head::Detached { commit: commit.trim().to_string() })
    }

    /// With `discarding`, changes to files that differ between the two commits are thrown away.
    pub(crate) async fn switch_to(&self, head: &Head, discarding: bool) -> GitResult<()> {
        let command = self.command().args(["switch", "--quiet"]).args(discarding.then_some("--discard-changes"));
        let command = match head {
            Head::Branch { name } => command.arg("--no-guess").arg(name),
            Head::Detached { commit } => command.args(["--detach", "--end-of-options"]).arg(commit),
        };
        command.run().await?;
        Ok(())
    }

    /// Where each submodule's HEAD is. One that can't be read is left out.
    pub(crate) async fn submodule_heads(&self, folders: &[Vec<u8>]) -> Vec<(Vec<u8>, Head)> {
        let mut heads = Vec::new();
        for folder in folders {
            let Ok(inside) = self.submodule_checkout(&shown(folder)).await else { continue };
            if let Ok(head) = inside.head().await {
                heads.push((folder.clone(), head));
            }
            inside.close().await;
        }
        heads
    }

    /// Checks out the commit the index records for a submodule, like `submodule update`. One whose commit isn't there
    /// stays as it is, for the window to update.
    pub(crate) async fn check_out_recorded(&self, folder: &[u8]) {
        let Ok(recorded) = self.command().args(["rev-parse", "--verify", "--quiet"]).arg(format!(":{}", shown(folder))).text().await else { return };
        let Ok(inside) = self.submodule_checkout(&shown(folder)).await else { return };
        let target = Head::Detached { commit: recorded.trim().to_string() };
        let on = match inside.head().await {
            Ok(Head::Detached { commit }) => commit == recorded.trim(),
            Ok(Head::Branch { .. }) => inside.commit_of("HEAD").await.as_deref() == Some(recorded.trim()),
            Err(_) => false,
        };
        if !on {
            let _ = inside.switch_to(&target, false).await;
        }
        inside.close().await;
    }

    /// Only `files` may be changed inside, since they were just copied and are put back after.
    async fn put_submodule_heads(&self, heads: &[(Vec<u8>, Head)], files: &[Vec<u8>]) -> GitResult<()> {
        for (folder, head) in heads {
            let inside = self.submodule_checkout(&shown(folder)).await?;
            let switched = async {
                let changed = inside.refresh().await?;
                if let Some(other) = changed.entries().map(|entry| [folder.as_slice(), b"/", entry.path].concat()).find(|path| !files.contains(path)) {
                    return Err(moved(&shown(&other)));
                }
                if inside.head().await.ok().as_ref() == Some(head) { Ok(()) } else { inside.switch_to(head, true).await }
            };
            let switched = switched.await;
            inside.close().await;
            switched?;
        }
        Ok(())
    }

    /// The commit a ref or `HEAD` points at, None when it doesn't exist.
    pub(crate) async fn commit_of(&self, name: &str) -> Option<String> {
        let found = self.command().args(["rev-parse", "--verify", "--quiet", "--end-of-options"]).arg(format!("{name}^{{commit}}")).text().await.ok()?;
        Some(found.trim().to_string()).filter(|commit| !commit.is_empty())
    }

    /// The index as a tree, None while it has conflicts.
    pub(crate) async fn index_tree(&self) -> Option<String> {
        self.command().arg("write-tree").text().await.ok().map(|tree| tree.trim().to_string())
    }

    pub(crate) fn fingerprints(&self, paths: &[Vec<u8>]) -> Vec<(Vec<u8>, Option<Fingerprint>)> {
        paths.iter().map(|path| (path.clone(), fingerprint(&absolute(self.root(), without_slash(path))))).collect()
    }

    /// The paths whose index entries differ from `tree`.
    async fn index_differs(&self, tree: &str) -> GitResult<Vec<Vec<u8>>> {
        let output = self.command().args(["diff-index", "--cached", "--name-only", "-z", "--end-of-options", tree]).run().await?;
        Ok(output.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()).map(<[u8]>::to_vec).collect())
    }

    /// Puts the index entries of these paths back to how they are in `tree`.
    async fn reset_paths(&self, tree: &str, paths: &[Vec<u8>]) -> GitResult<()> {
        let paths: Vec<&[u8]> = paths.iter().map(|path| without_slash(path)).collect();
        if paths.is_empty() {
            return Ok(());
        }
        let command = self.command().args(["reset", "--quiet"]).args(FROM_STDIN).arg(tree).env("GIT_LITERAL_PATHSPECS", "1");
        command.stdin(nul_list(paths)).run().await?;
        Ok(())
    }

    async fn put_conflicts(&self, conflicts: &[(Vec<u8>, Vec<String>)]) -> GitResult<()> {
        for (path, _) in conflicts {
            self.set_index(path, None).await?;
        }
        let lines = conflicts.iter().flat_map(|(path, versions)| versions.iter().flat_map(move |version| [version.as_bytes(), b"\t", path, b"\0"].concat()));
        self.command().args(["update-index", "-z", "--index-info"]).stdin(lines.collect::<Vec<u8>>()).run().await?;
        Ok(())
    }

    async fn make_branch(&self, branch: &Branch) -> GitResult<()> {
        // An empty old value makes git refuse when there's a branch with that name again.
        self.command().args(["update-ref", "-m", "Fran: undo"]).arg(format!("refs/heads/{}", branch.name)).arg(&branch.at).arg("").run().await?;
        if let Some((remote, merge)) = &branch.upstream {
            self.command().arg("config").arg(format!("branch.{}.remote", branch.name)).arg(remote).run().await?;
            self.command().arg("config").arg(format!("branch.{}.merge", branch.name)).arg(merge).run().await?;
            self.reload_config().await?;
        }
        Ok(())
    }

    /// Refused when the branch got commits since, which deleting it would lose.
    async fn delete_unmoved(&self, branch: &Branch) -> GitResult<()> {
        if self.commit_of(&format!("refs/heads/{}", branch.name)).await.as_deref() != Some(branch.at.as_str()) {
            return Err(moved(&branch.name));
        }
        self.command().args(["branch", "-D", "--end-of-options"]).arg(&branch.name).run().await?;
        self.reload_config().await
    }

    /// A branch with where it follows, to make it again after deleting it.
    pub(crate) async fn branch_as_it_is(&self, name: &str) -> GitResult<Branch> {
        let at = self.commit_of(&format!("refs/heads/{name}")).await.ok_or_else(|| GitError::general(format!("There's no branch called {name}")))?;
        self.reload_config().await?;
        let config = self.config();
        let upstream = config.text(&format!("branch.{name}.remote")).zip(config.text(&format!("branch.{name}.merge"))).map(|(remote, merge)| (remote.to_string(), merge.to_string()));
        Ok(Branch { name: name.to_string(), at, upstream })
    }

    /// A line for the confirm before undoing, when undoing doesn't take everything back.
    pub async fn undo_warning(&self, step: &Step) -> Option<String> {
        let Step::Commit { after: Some(after), head: Head::Branch { name }, redoing: false, .. } = step else {
            return None;
        };
        let upstream = self.config().text(&format!("branch.{name}.merge")).map(|merge| merge.strip_prefix("refs/heads/").unwrap_or(merge).to_string())?;
        let remote = self.config().text(&format!("branch.{name}.remote"))?.to_string();
        let tracking = format!("{remote}/{upstream}");
        let pushed = self.command().args(["merge-base", "--is-ancestor", "--end-of-options", after]).arg(format!("refs/remotes/{tracking}")).run().await.is_ok();
        pushed.then(|| format!("{tracking} already has this commit, and keeps it. Undoing it here only takes it off {name}."))
    }

    /// Takes a step back, and returns the step that takes it forward again. None when that can't be kept, like a copy
    /// of discarded work over the size limit. `discarded` holds the copies a discard made.
    pub async fn undo(self: &Arc<Self>, step: Step, discarded: Arc<Discarded>) -> GitResult<(Undone, Option<Step>)> {
        self.write(move |checkout| async move { checkout.undo_now(step, &discarded).await }).await
    }

    async fn undo_now(&self, step: Step, discarded: &Discarded) -> GitResult<(Undone, Option<Step>)> {
        match step {
            Step::Commit { head, before, after, index, expected, paths, message, amend, redoing } => {
                let on_head = match (&head, self.head().await) {
                    (Head::Branch { .. }, Ok(now)) => now == head,
                    // HEAD moves with a commit made there, so only that it's still detached counts.
                    (Head::Detached { .. }, Ok(now)) => matches!(now, Head::Detached { .. }),
                    // No commit yet: HEAD names a branch that doesn't exist.
                    (_, Err(_)) => after.is_none(),
                };
                if !on_head || self.commit_of("HEAD").await != after {
                    return Err(moved("The branch"));
                }
                if let Some(expected) = &expected {
                    staged_since(among(&paths, &self.index_differs(expected).await?))?;
                }
                let now = self.index_tree().await;
                let (target, no_deref) = match &head {
                    Head::Branch { name } => (format!("refs/heads/{name}"), false),
                    Head::Detached { .. } => ("HEAD".to_string(), true),
                };
                let command = self.command().args(["update-ref", "-m", "Fran: undo"]);
                let command = if no_deref { command.arg("--no-deref") } else { command };
                match (&before, &after) {
                    (Some(before), Some(after)) => command.arg(&target).arg(before).arg(after).run().await?,
                    (None, Some(after)) => command.arg("-d").arg(&target).arg(after).run().await?,
                    (Some(before), None) => command.arg(&target).arg(before).arg("").run().await?,
                    (None, None) => return Err(GitError::general("There's no commit to take back")),
                };
                match (&index, &before) {
                    (Some(tree), _) => self.reset_paths(tree, &paths).await?,
                    (None, Some(before)) => self.reset_paths(before, &paths).await?,
                    (None, None) => {}
                }
                let head = match self.head().await {
                    Ok(Head::Detached { commit }) => Head::Detached { commit },
                    _ => head,
                };
                let written = Some(CommitMessage::of(&message));
                let undone = if redoing { Undone { message: None, committed: written } } else { Undone { message: written, committed: None } };
                let back = Step::Commit { head, expected: index.clone().or(before.clone()), before: after, after: before, index: now, paths, message, amend, redoing: !redoing };
                Ok((undone, Some(back)))
            }
            Step::Switch { from, to, created, remake } => {
                let _switching = self.switching();
                if self.head().await? != to {
                    return Err(moved("HEAD"));
                }
                if let Some(branch) = &created
                    && self.commit_of(&format!("refs/heads/{}", branch.name)).await.as_deref() != Some(branch.at.as_str())
                {
                    return Err(moved(&branch.name));
                }
                if let Some(branch) = &remake {
                    self.make_branch(branch).await?;
                }
                self.switch_to(&from, false).await?;
                if let Some(branch) = &created {
                    self.delete_unmoved(branch).await?;
                }
                Ok((Undone::default(), Some(Step::Switch { from: to, to: from, created: remake, remake: created })))
            }
            Step::RenameBranch { from, to } => {
                if self.commit_of(&format!("refs/heads/{from}")).await.is_some() {
                    return Err(GitError::general(format!("There's a branch called {from} again")));
                }
                if self.commit_of(&format!("refs/heads/{to}")).await.is_none() {
                    return Err(GitError::general(format!("{to} isn't there anymore")));
                }
                self.command().args(["branch", "--move", "--end-of-options"]).arg(&to).arg(&from).run().await?;
                Ok((Undone::default(), Some(Step::RenameBranch { from: to, to: from })))
            }
            Step::DeleteBranch { branch } => {
                self.make_branch(&branch).await?;
                Ok((Undone::default(), Some(Step::MakeBranch { branch })))
            }
            Step::MakeBranch { branch } => {
                self.delete_unmoved(&branch).await?;
                Ok((Undone::default(), Some(Step::DeleteBranch { branch })))
            }
            Step::Pull { branch, before, after } => {
                let on_branch = self.head().await? == Head::Branch { name: branch.clone() };
                if !on_branch || self.commit_of(&format!("refs/heads/{branch}")).await.as_deref() != Some(after.as_str()) {
                    return Err(moved(&branch));
                }
                // `--keep` refuses instead of losing local changes to files the pull changed.
                self.command().args(["reset", "--quiet", "--keep", "--end-of-options"]).arg(&before).run().await?;
                Ok((Undone::default(), Some(Step::Pull { branch, before: after, after: before })))
            }
            Step::Moved { label, head, before, after, files } => {
                if let Some(going) = crate::operation::read(self.git_dir(), None) {
                    return Err(GitError::general(format!("Finish or abort the {} first", crate::merging::named(going.kind))));
                }
                let (on_head, at) = match &head {
                    Head::Branch { name } => (self.head().await? == head, self.commit_of(&format!("refs/heads/{name}")).await),
                    Head::Detached { .. } => (matches!(self.head().await?, Head::Detached { .. }), self.commit_of("HEAD").await),
                };
                if !on_head || at.as_deref() != Some(after.as_str()) {
                    return Err(moved("The branch"));
                }
                // `--keep` refuses instead of losing local changes to files it would change.
                let how = if files { "--keep" } else { "--soft" };
                self.command().args(["reset", "--quiet", how, "--end-of-options"]).arg(&before).run().await?;
                let head = match head {
                    Head::Detached { .. } => Head::Detached { commit: before.clone() },
                    head => head,
                };
                Ok((Undone::default(), Some(Step::Moved { label, head, before: after, after: before, files })))
            }
            Step::MakeTag { tag } => {
                self.delete_unmoved_tag(&tag).await?;
                Ok((Undone::default(), Some(Step::DeleteTag { tag })))
            }
            Step::DeleteTag { tag } => {
                self.make_tag(&tag).await?;
                Ok((Undone::default(), Some(Step::MakeTag { tag })))
            }
            Step::DropStash { id, message } => {
                // Git keeps a dropped stash's commit until it cleans up, which takes weeks for one nothing points at.
                if self.commit_of(&id).await.is_none() {
                    return Err(GitError::general("Git has thrown this stash away already"));
                }
                self.store_stash(&id, &message).await?;
                Ok((Undone::default(), Some(Step::StoreStash { id, message })))
            }
            Step::StoreStash { id, .. } => {
                let message = self.drop_stash_again(&id).await?;
                Ok((Undone::default(), Some(Step::DropStash { id, message })))
            }
            Step::Discard { kept, index, staged, files, lines, restored, submodules, conflicts } => {
                let changed: Vec<String> = files.iter().filter(|(path, then)| fingerprint(&absolute(self.root(), without_slash(path))) != *then).map(|(path, _)| shown(path)).collect();
                if !changed.is_empty() {
                    let named = match changed.as_slice() {
                        [one] => one.clone(),
                        many => format!("{} of these files", many.len()),
                    };
                    return Err(GitError::general(format!("{named} changed since, so this would throw that away")));
                }
                let paths: Vec<Vec<u8>> = files.into_iter().map(|(path, _)| path).collect();
                // A submodule's own files aren't in this repository's index.
                let indexed = outside_submodules(paths.iter().cloned(), &submodules);
                if let Some(staged) = &staged {
                    staged_since(among(&indexed, &self.index_differs(staged).await?))?;
                }
                // What's there now is kept too, so the step can be taken again. Without room for it, there's no redo.
                let kept_now = discarded.keep_for_redo(self.root(), paths.clone()).await.ok();
                let index_now = if index.is_some() { self.index_tree().await } else { None };
                let heads_now = self.submodule_heads(&submodules.iter().map(|(folder, _)| folder.clone()).collect::<Vec<_>>()).await;
                self.put_submodule_heads(&submodules, &paths).await?;
                discarded.restore(kept, self.root(), paths.clone()).await?;
                let conflicts_now = if lines || restored { Vec::new() } else { conflicts_among(&self.snapshot(), &indexed) };
                match &index {
                    Some(tree) => self.reset_paths(tree, &indexed).await?,
                    None => self.reset_paths("HEAD", &conflicts_now.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>()).await?,
                }
                if !conflicts.is_empty() {
                    self.put_conflicts(&conflicts).await?;
                }
                let staged_now = if index_now.is_some() { self.index_tree().await } else { None };
                let files = self.fingerprints(&paths);
                let back = kept_now.map(|kept| Step::Discard { kept, index: index_now, staged: staged_now, files, lines, restored, submodules: heads_now, conflicts: conflicts_now });
                Ok((Undone::default(), back))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit::{CommitOptions, Picked};
    use crate::testing::TestRepo;

    async fn open(repo: &TestRepo) -> Arc<Checkout> {
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        checkout
    }

    fn letters(checkout: &Checkout) -> Vec<String> {
        let row = |entry: crate::status::Entry<'_>| format!("{}{} {}", entry.staged as char, entry.unstaged as char, String::from_utf8_lossy(entry.path));
        checkout.snapshot().entries().map(row).collect()
    }

    fn whole(paths: &[&str]) -> Picked {
        Picked { whole: paths.iter().map(|path| path.as_bytes().to_vec()).collect(), parts: Vec::new() }
    }

    fn message(text: &str) -> CommitOptions {
        CommitOptions { message: text.into(), ..Default::default() }
    }

    fn kept(repo: &TestRepo) -> Arc<Discarded> {
        Arc::new(Discarded::new(repo.folder().join("kept")))
    }

    #[tokio::test]
    async fn a_commit_undone_brings_back_what_was_staged_in_a_terminal_and_redone_is_the_same_commit() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("b.txt", "b\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "changed\n");
        repo.write("b.txt", "staged in a terminal\n");
        repo.git(&["add", "b.txt"]).await;
        repo.write("b.txt", "staged in a terminal, then edited\n");
        let checkout = open(&repo).await;
        let before = letters(&checkout);

        let (commit, step) = checkout.commit(message("Fix the thing\n\nWith a body"), whole(&["a.txt", "b.txt"])).await.unwrap();
        assert!(checkout.snapshot().is_empty());
        assert_eq!(step.label(), "commit \"Fix the thing\"");
        let (undone, redo) = checkout.undo(step, kept(&repo)).await.unwrap();

        assert_eq!(undone.message.unwrap().text, "Fix the thing\n\nWith a body");
        assert_eq!(repo.git(&["log", "--format=%s"]).await.trim(), "first");
        assert_eq!(letters(&checkout), before);
        assert_eq!(repo.git(&["show", ":b.txt"]).await, "staged in a terminal\n");

        let (redone, undo_again) = checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(redone.committed.unwrap().text, "Fix the thing\n\nWith a body");
        assert_eq!(repo.git(&["rev-parse", "HEAD"]).await.trim(), commit.to_string());
        assert!(checkout.snapshot().is_empty());
        checkout.undo(undo_again.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(letters(&checkout), before);
    }

    #[tokio::test]
    async fn the_first_commit_can_be_undone_and_redone_and_a_commit_made_after_it_stops_an_undo() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        let checkout = open(&repo).await;
        let (_, first) = checkout.commit(message("first"), whole(&["a.txt"])).await.unwrap();
        let (_, redo) = checkout.undo(first, kept(&repo)).await.unwrap();
        assert!(checkout.commit_of("HEAD").await.is_none());
        assert_eq!(letters(&checkout), [".? a.txt"]);
        checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(repo.git(&["log", "--format=%s"]).await, "first\n");

        repo.write("b.txt", "b\n");
        let (_, second) = checkout.commit(message("second"), whole(&["b.txt"])).await.unwrap();
        repo.write("c.txt", "c\n");
        repo.commit_all("made in a terminal").await;
        let error = checkout.undo(second, kept(&repo)).await.unwrap_err();
        assert!(error.message.contains("changed since"), "{}", error.message);
        assert_eq!(repo.git(&["log", "--format=%s"]).await, "made in a terminal\nsecond\nfirst\n");
    }

    #[tokio::test]
    async fn a_commit_whose_files_were_staged_again_since_isnt_undone() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "b\n");
        let checkout = open(&repo).await;
        let (_, step) = checkout.commit(message("second"), whole(&["a.txt"])).await.unwrap();
        repo.write("a.txt", "c\n");
        repo.git(&["add", "a.txt"]).await;
        let error = checkout.undo(step, kept(&repo)).await.unwrap_err();
        assert!(error.message.contains("a.txt was staged again since"), "{}", error.message);
        assert_eq!(repo.git(&["show", ":a.txt"]).await, "c\n");
    }

    #[tokio::test]
    async fn a_commit_on_a_detached_head_is_undone() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--detach"]).await;
        repo.write("a.txt", "b\n");
        let checkout = open(&repo).await;
        let (_, step) = checkout.commit(message("detached"), whole(&["a.txt"])).await.unwrap();
        checkout.undo(step, kept(&repo)).await.unwrap();
        assert_eq!(repo.git(&["log", "--format=%s"]).await, "first\n");
        assert_eq!(letters(&checkout), [".M a.txt"]);
    }

    #[tokio::test]
    async fn undoing_an_amend_brings_back_the_commit_it_replaced() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "b\n");
        repo.commit_all("second").await;
        let second = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        repo.write("a.txt", "c\n");
        let checkout = open(&repo).await;
        let options = CommitOptions { message: "second, amended".into(), amend: true, ..Default::default() };
        let (_, step) = checkout.commit(options, whole(&["a.txt"])).await.unwrap();
        checkout.undo(step, kept(&repo)).await.unwrap();
        assert_eq!(repo.git(&["rev-parse", "HEAD"]).await.trim(), second);
        assert_eq!(letters(&checkout), [".M a.txt"]);
    }

    #[tokio::test]
    async fn undoing_a_pushed_commit_says_the_remote_keeps_it() {
        let repo = TestRepo::new().await;
        let remote = repo.folder().join("remote.git");
        repo.command_in(repo.folder()).args(["init", "--quiet", "--bare", "--initial-branch=main"]).arg(&remote).run().await.unwrap();
        repo.git(&["remote", "add", "origin", &remote.to_string_lossy()]).await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["push", "--quiet", "--set-upstream", "origin", "main"]).await;
        repo.write("a.txt", "b\n");
        let checkout = open(&repo).await;
        let (_, step) = checkout.commit(message("second"), whole(&["a.txt"])).await.unwrap();
        assert_eq!(checkout.undo_warning(&step).await, None);
        repo.git(&["push", "--quiet"]).await;
        checkout.reload_config().await.unwrap();
        let warning = checkout.undo_warning(&step).await.unwrap();
        assert!(warning.starts_with("origin/main already has this commit"), "{warning}");
    }

    #[tokio::test]
    async fn branches_come_back_after_a_delete_rename_switch_or_create_and_go_again_on_redo() {
        let origin = TestRepo::new().await;
        origin.write("a.txt", "a\n");
        origin.commit_all("first").await;
        let repo = TestRepo::new().await;
        repo.git(&["remote", "add", "origin", &origin.dir().to_string_lossy()]).await;
        repo.git(&["fetch", "--quiet", "origin"]).await;
        repo.git(&["switch", "--quiet", "--track", "origin/main"]).await;
        repo.git(&["branch", "--quiet", "--track", "feature", "origin/main"]).await;
        let checkout = open(&repo).await;
        let main = Head::Branch { name: "main".into() };

        let deleted = checkout.delete_branch("feature".into(), false).await.unwrap();
        assert_eq!(deleted.label(), "deleting feature");
        let (_, redo) = checkout.undo(deleted, kept(&repo)).await.unwrap();
        assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "feature@{upstream}"]).await.trim(), "origin/main");
        let (_, undo_again) = checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert!(checkout.commit_of("refs/heads/feature").await.is_none());
        checkout.undo(undo_again.unwrap(), kept(&repo)).await.unwrap();

        let renamed = checkout.rename_branch("feature".into(), "renamed".into()).await.unwrap();
        let (_, redo) = checkout.undo(renamed, kept(&repo)).await.unwrap();
        assert!(checkout.commit_of("refs/heads/feature").await.is_some());
        checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert!(checkout.commit_of("refs/heads/renamed").await.is_some());

        let created = checkout.create_branch("new".into(), None).await.unwrap();
        let (_, redo) = checkout.undo(created, kept(&repo)).await.unwrap();
        assert_eq!(checkout.head().await.unwrap(), main);
        assert!(checkout.commit_of("refs/heads/new").await.is_none());
        checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(checkout.head().await.unwrap(), Head::Branch { name: "new".into() });

        let switched = checkout.switch_branch("main".into(), false).await.unwrap();
        assert_eq!(switched.label(), "switching to main");
        let (_, redo) = checkout.undo(switched, kept(&repo)).await.unwrap();
        assert_eq!(checkout.head().await.unwrap(), Head::Branch { name: "new".into() });
        checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(checkout.head().await.unwrap(), main);

        // A branch made by switching to a remote one goes again, unless it got commits, and comes back following it.
        origin.git(&["branch", "other"]).await;
        repo.git(&["fetch", "--quiet", "origin"]).await;
        let tracking = checkout.switch_branch("origin/other".into(), true).await.unwrap();
        let (_, redo) = checkout.undo(tracking, kept(&repo)).await.unwrap();
        assert!(checkout.commit_of("refs/heads/other").await.is_none());
        let (_, undo_again) = checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "other@{upstream}"]).await.trim(), "origin/other");
        repo.write("x.txt", "x\n");
        repo.commit_all("on other").await;
        assert!(checkout.undo(undo_again.unwrap(), kept(&repo)).await.is_err());
        assert!(checkout.commit_of("refs/heads/other").await.is_some());
    }

    #[tokio::test]
    async fn discarded_files_come_back_with_what_was_staged_and_go_again_on_redo() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("gone.txt", "gone\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "staged\n");
        repo.git(&["add", "a.txt"]).await;
        repo.write("a.txt", "staged and more\n");
        repo.remove("gone.txt");
        repo.write("new/file.txt", "new\n");
        let checkout = open(&repo).await;
        let before = letters(&checkout);

        let paths = vec![b"a.txt".to_vec(), b"gone.txt".to_vec(), b"new/file.txt".to_vec()];
        let step = checkout.discard(paths, true, Some(kept(&repo))).await.unwrap().unwrap();
        assert!(checkout.snapshot().is_empty());
        let (_, redo) = checkout.undo(step, kept(&repo)).await.unwrap();
        assert_eq!(letters(&checkout), before);
        assert_eq!(repo.git(&["show", ":a.txt"]).await, "staged\n");
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "staged and more\n");

        let (_, undo_again) = checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert!(checkout.snapshot().is_empty());
        checkout.undo(undo_again.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(letters(&checkout), before);
    }

    #[tokio::test]
    async fn conflicted_files_are_discarded_whichever_side_deleted_them_and_undo_brings_the_conflicts_back() {
        let repo = TestRepo::new().await;
        for path in ["both.txt", "we deleted.txt", "they deleted.txt"] {
            repo.write(path, "base\n");
        }
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "other"]).await;
        repo.write("both.txt", "theirs\n");
        repo.write("we deleted.txt", "theirs\n");
        repo.remove("they deleted.txt");
        repo.write("both added.txt", "theirs\n");
        repo.commit_all("theirs").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("both.txt", "ours\n");
        repo.remove("we deleted.txt");
        repo.write("they deleted.txt", "ours\n");
        repo.write("both added.txt", "ours\n");
        repo.commit_all("ours").await;
        assert!(repo.command().args(["merge", "--quiet", "other"]).run().await.is_err());
        let checkout = open(&repo).await;
        let before = letters(&checkout);
        assert_eq!(before, ["AA both added.txt", "UU both.txt", "UD they deleted.txt", "DU we deleted.txt"]);
        let on_disk = |path: &str| std::fs::read_to_string(repo.dir().join(path)).ok();
        let marked = on_disk("both.txt");

        let paths = ["both.txt", "we deleted.txt", "they deleted.txt", "both added.txt"].map(|path| path.as_bytes().to_vec()).to_vec();
        let step = checkout.discard(paths, true, Some(kept(&repo))).await.unwrap().unwrap();
        assert!(letters(&checkout).is_empty());
        for path in ["both.txt", "they deleted.txt", "both added.txt"] {
            assert_eq!(on_disk(path).as_deref(), Some("ours\n"), "{path}");
        }
        assert_eq!(on_disk("we deleted.txt"), None);

        let (_, redo) = checkout.undo(step, kept(&repo)).await.unwrap();
        assert_eq!(letters(&checkout), before);
        assert_eq!(on_disk("both.txt"), marked);
        let (_, undo_again) = checkout.undo(redo.unwrap(), kept(&repo)).await.unwrap();
        assert!(letters(&checkout).is_empty());
        checkout.undo(undo_again.unwrap(), kept(&repo)).await.unwrap();
        assert_eq!(letters(&checkout), before);
    }

    #[tokio::test]
    async fn a_discard_isnt_undone_over_an_edit_or_something_staged_since() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("b.txt", "b\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "changed\n");
        repo.write("b.txt", "changed\n");
        let checkout = open(&repo).await;

        let step = checkout.discard(vec![b"a.txt".to_vec()], true, Some(kept(&repo))).await.unwrap().unwrap();
        repo.write("a.txt", "edited after the discard\n");
        let error = checkout.undo(step, kept(&repo)).await.unwrap_err();
        assert!(error.message.contains("a.txt changed since"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "edited after the discard\n");

        let step = checkout.discard(vec![b"b.txt".to_vec()], true, Some(kept(&repo))).await.unwrap().unwrap();
        repo.write("b.txt", "staged after the discard\n");
        repo.git(&["add", "b.txt"]).await;
        repo.write("b.txt", "b\n");
        let error = checkout.undo(step, kept(&repo)).await.unwrap_err();
        assert!(error.message.contains("b.txt was staged again since"), "{}", error.message);
        assert_eq!(repo.git(&["show", ":b.txt"]).await, "staged after the discard\n");
    }

    #[tokio::test]
    async fn restored_work_replaces_what_is_there_and_undo_puts_that_back() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("gone.txt", "gone\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "my work\n");
        repo.remove("gone.txt");
        repo.write("new.txt", "new work\n");
        let checkout = open(&repo).await;
        let discarded = kept(&repo);

        let step = checkout.discard(vec![b"a.txt".to_vec(), b"gone.txt".to_vec(), b"new.txt".to_vec()], true, Some(discarded.clone())).await.unwrap().unwrap();
        // Undone and done again, which makes copies only for Redo.
        let (_, redo) = checkout.undo(step, discarded.clone()).await.unwrap();
        checkout.undo(redo.unwrap(), discarded.clone()).await.unwrap();
        let listed = discarded.list().await.unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        let copied: Vec<(&str, bool)> = listed[0].files.iter().map(|file| (file.path.as_str(), file.copied)).collect();
        assert_eq!(copied, [("a.txt", true), ("gone.txt", false), ("new.txt", true)]);

        repo.write("a.txt", "edited after the discard\n");
        let step = checkout.restore_discarded(listed[0].name.clone(), discarded.clone(), true).await.unwrap().unwrap();
        assert_eq!(step.label(), "restoring 3 files");
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "my work\n");
        assert_eq!(std::fs::read_to_string(repo.dir().join("new.txt")).unwrap(), "new work\n");
        assert!(!repo.dir().join("gone.txt").exists());
        assert_eq!(discarded.list().await.unwrap().len(), 2, "what the restore replaced is listed too");

        let (_, redo) = checkout.undo(step, discarded.clone()).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "edited after the discard\n");
        assert_eq!(std::fs::read_to_string(repo.dir().join("gone.txt")).unwrap(), "gone\n");
        assert!(!repo.dir().join("new.txt").exists());
        assert_eq!(redo.unwrap().label(), "restoring 3 files");
    }
}
