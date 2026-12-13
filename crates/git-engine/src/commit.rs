//! Making commits.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::message::{CommitMessage, Person};
use crate::oid::Oid;
use crate::paths::{absolute, nul_list};
use crate::status::Kind;
use crate::undo::Step;

const FROM_STDIN: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitOptions {
    /// An amend without one keeps the last commit's.
    pub message: String,
    /// All of them, also in an amend.
    #[serde(default)]
    pub co_authors: Vec<Person>,
    #[serde(default)]
    pub amend: bool,
    #[serde(default)]
    pub sign_off: bool,
    #[serde(default)]
    pub skip_hooks: bool,
}

/// What goes into a commit, on top of the last one.
#[derive(Debug, Clone, Default)]
pub struct Picked {
    /// Taken as they are on disk, deleted ones included.
    pub whole: Vec<Vec<u8>>,
    /// Path, mode and the stored bytes to commit for it.
    pub parts: Vec<(Vec<u8>, u32, Vec<u8>)>,
}

impl Picked {
    pub fn is_empty(&self) -> bool {
        self.whole.is_empty() && self.parts.is_empty()
    }
}

/// An index file of Fran's own next to the real one, removed again whatever happens.
struct TempIndex(PathBuf);

impl TempIndex {
    fn new(git_dir: &Path) -> GitResult<Self> {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|error| GitError::general(error.to_string()))?;
        Ok(Self(git_dir.join(format!("index.fran-{}", hex::encode(random)))))
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        crate::fs::remove_soon(self.0.clone());
        crate::fs::remove_soon(self.0.with_extension(format!("{}.lock", self.0.extension().and_then(|end| end.to_str()).unwrap_or_default())));
    }
}

/// Whether a file still has the lines git writes around a conflict.
pub(crate) fn has_conflict_markers(file: &Path) -> bool {
    let Ok(bytes) = crate::fs::read(file) else {
        return false;
    };
    bytes.split(|byte| *byte == b'\n').any(|line| line.starts_with(b"<<<<<<<") || line.starts_with(b">>>>>>>"))
}

impl Checkout {
    /// Commits the last commit with `picked` on top, through an index of Fran's own, so a hook that fails leaves
    /// nothing behind. The real index then catches up for the committed paths only, and keeps what else is staged.
    pub async fn commit(self: &Arc<Self>, options: CommitOptions, picked: Picked) -> GitResult<(Oid, Step)> {
        self.commit_telling(options, picked, |_| {}).await
    }

    /// `printed` gets each line git and its hooks print while it commits.
    pub async fn commit_telling(self: &Arc<Self>, options: CommitOptions, picked: Picked, printed: impl FnMut(&str) + Send + 'static) -> GitResult<(Oid, Step)> {
        if options.message.trim().is_empty() && !options.amend {
            return Err(GitError::general("A commit needs a message"));
        }
        if picked.is_empty() && !options.amend {
            return Err(GitError::general("Check at least one file to commit"));
        }
        let trailers = options.co_authors.iter().map(Person::trailer).collect::<GitResult<Vec<String>>>()?;
        self.write(move |checkout| async move {
            let snapshot = checkout.snapshot();
            for path in picked.whole.iter().chain(picked.parts.iter().map(|(path, ..)| path)) {
                let conflicted = snapshot.find(path).is_some_and(|entry| matches!(entry.kind, Kind::Unmerged(_)));
                if conflicted && has_conflict_markers(&absolute(checkout.root(), path)) {
                    return Err(GitError::general(format!("{} still has conflict markers. Resolve it, or uncheck it.", String::from_utf8_lossy(path))));
                }
            }

            let head = checkout.head().await?;
            let before = checkout.commit_of("HEAD").await;
            let index = checkout.index_tree().await;
            let temp = TempIndex::new(checkout.git_dir())?;
            let has_commits = checkout.reads().info(b"HEAD").await?.is_some();
            let start = checkout.command().arg("read-tree").arg(if has_commits { "HEAD" } else { "--empty" });
            start.path_env("GIT_INDEX_FILE", &temp.0).run().await?;
            // A folded folder ends in `/`, which a literal pathspec doesn't match.
            let whole: Vec<&[u8]> = picked.whole.iter().map(|path| path.strip_suffix(b"/").unwrap_or(path)).collect();
            if !whole.is_empty() {
                let add = checkout.command().args(["add", "--all"]).args(FROM_STDIN).env("GIT_LITERAL_PATHSPECS", "1").path_env("GIT_INDEX_FILE", &temp.0);
                add.stdin(nul_list(whole.iter().copied())).run().await?;
            }
            if !picked.parts.is_empty() {
                let mut lines = Vec::new();
                for (path, mode, bytes) in &picked.parts {
                    let output = checkout.command().args(["hash-object", "-w", "--no-filters", "--stdin"]).stdin(bytes.clone()).text().await?;
                    let oid = Oid::parse(output.trim().as_bytes()).ok_or_else(|| GitError::general(format!("git hash-object printed something Fran can't read: {}", output.trim())))?;
                    lines.extend_from_slice(format!("{mode:06o} {oid}\t").as_bytes());
                    lines.extend_from_slice(path);
                    lines.push(0);
                }
                checkout.command().args(["update-index", "-z", "--index-info"]).path_env("GIT_INDEX_FILE", &temp.0).stdin(lines).run().await?;
            }

            let last = if options.message.trim().is_empty() { checkout.last_message().await? } else { None };
            let message = last.filter(|last| last.co_authors != options.co_authors).map_or(options.message, |last| last.text);
            let keeps_message = message.trim().is_empty();
            let mut command = checkout.command().arg("commit").arg(if keeps_message { "--no-edit" } else { "--file=-" }).path_env("GIT_INDEX_FILE", &temp.0);
            if options.amend {
                command = command.arg("--amend");
            }
            if options.sign_off {
                command = command.arg("--signoff");
            }
            if options.skip_hooks {
                command = command.arg("--no-verify");
            }
            if !keeps_message {
                command = trailers.iter().fold(command, |command, trailer| command.arg("--trailer").arg(trailer)).stdin(message.clone().into_bytes());
            }
            command.on_progress(printed).run().await?;

            // The commit is made. The real index only lags behind for the committed paths, and the list compares the
            // last commit with the disk either way, so a failure here isn't one of the commit's.
            let paths: Vec<&[u8]> = whole.into_iter().chain(picked.parts.iter().map(|(path, ..)| path.as_slice())).collect();
            let reset = checkout.command().args(["reset", "--quiet"]).args(FROM_STDIN).arg("HEAD").env("GIT_LITERAL_PATHSPECS", "1");
            let _ = reset.stdin(nul_list(paths.iter().copied())).run().await;
            let made = checkout.command().args(["rev-parse", "HEAD"]).text().await?;
            let oid = Oid::parse(made.trim().as_bytes()).ok_or_else(|| GitError::general("The new commit couldn't be read back"))?;
            let message = checkout.command().args(["log", "-1", "--format=%B", "HEAD"]).text().await.map(|text| text.trim_end().to_string()).unwrap_or(message);
            let paths = paths.into_iter().map(<[u8]>::to_vec).collect();
            let after = Some(oid.to_string());
            Ok((oid, Step::Commit { head, before, expected: after.clone(), after, index, paths, message, amend: options.amend, redoing: false }))
        })
        .await
    }

    /// The message of the last commit, for amending it.
    pub async fn last_message(&self) -> GitResult<Option<CommitMessage>> {
        if self.reads().info(b"HEAD").await?.is_none() {
            return Ok(None);
        }
        Ok(Some(CommitMessage::of(&self.command().args(["log", "-1", "--format=%B", "HEAD"]).background().text().await?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    fn message(text: &str) -> CommitOptions {
        CommitOptions { message: text.into(), ..Default::default() }
    }

    #[tokio::test]
    async fn co_authors_go_under_the_message_and_an_amend_keeps_changes_or_drops_them() {
        let repo = TestRepo::new().await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let person = |name: &str, email: &str| Person { name: name.into(), email: email.into() };
        let (ana, ben) = (person("Ana Alvarez", "ana@x.org"), person("Ben", "ben@x.org"));
        let commit = async |text: &str, people: &[&Person], amend: bool| {
            repo.write("a.txt", &format!("{text}{}{amend}\n", people.len()));
            checkout.refresh().await.unwrap();
            let options = CommitOptions { message: text.into(), co_authors: people.iter().map(|person| (*person).clone()).collect(), amend, ..Default::default() };
            checkout.commit(options, Picked { whole: vec![b"a.txt".to_vec()], parts: Vec::new() }).await?;
            GitResult::Ok(repo.git(&["log", "-1", "--format=%B"]).await.trim_end().to_string())
        };
        let trailers = "Co-authored-by: Ana Alvarez <ana@x.org>\nCo-authored-by: Ben <ben@x.org>";

        assert_eq!(commit("Alone", &[], false).await.unwrap(), "Alone");
        assert_eq!(commit("Pair", &[&ana, &ben], false).await.unwrap(), format!("Pair\n\n{trailers}"));
        assert_eq!(commit("Pair\n\nWhy.\n\nFixes: 12", &[&ana, &ben], false).await.unwrap(), format!("Pair\n\nWhy.\n\nFixes: 12\n{trailers}"));
        let last = checkout.last_message().await.unwrap().unwrap();
        assert_eq!((last.text.as_str(), last.co_authors.len()), ("Pair\n\nWhy.\n\nFixes: 12", 2));

        // Amended without typing a message: the same people, then one less.
        assert_eq!(commit("", &[&ana, &ben], true).await.unwrap(), format!("Pair\n\nWhy.\n\nFixes: 12\n{trailers}"));
        assert_eq!(commit("", &[&ben], true).await.unwrap(), "Pair\n\nWhy.\n\nFixes: 12\nCo-authored-by: Ben <ben@x.org>");

        for odd in [person("A\nB", "a@x.org"), person("A", "a@x.org>\nSigned-off-by: B <b@x.org"), person("", "a@x.org")] {
            assert!(commit("Odd", &[&odd], false).await.is_err());
        }
    }

    #[tokio::test]
    async fn the_first_commit_takes_new_files_and_leaves_nothing_behind() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.write("dir/new.txt", "new\n");
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        checkout.commit(message("first"), Picked { whole: vec![b"a.txt".to_vec(), b"dir/".to_vec()], parts: Vec::new() }).await.unwrap();
        assert!(checkout.snapshot().is_empty());
        assert_eq!(repo.git(&["show", "HEAD:dir/new.txt"]).await, "new\n");
    }

    #[tokio::test]
    async fn a_failing_hook_leaves_nothing_staged_behind() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.hook("pre-commit", "echo 'lint failed' >&2\nexit 1\n");
        repo.write("a.txt", "changed\n");
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let error = checkout.commit(message("everything"), Picked { whole: vec![b"a.txt".to_vec()], parts: Vec::new() }).await.unwrap_err();
        assert!(error.message.contains("lint failed"), "{}", error.message);
        let rows: Vec<(u8, u8)> = checkout.snapshot().entries().map(|entry| (entry.staged, entry.unstaged)).collect();
        assert_eq!(rows, [(b'.', b'M')]);
    }

    #[tokio::test]
    async fn what_a_hook_prints_shows_while_it_runs_and_all_of_it_is_in_the_error() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.hook("pre-commit", "echo 'Running lint'\nsleep 1\necho 'Running tests' >&2\nsleep 1\n[ ! -e fail ]\n");
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        let (send, mut printed) = tokio::sync::mpsc::unbounded_channel();
        let picked = || Picked { whole: vec![b"a.txt".to_vec()], parts: Vec::new() };
        let commit = checkout.commit_telling(message("first"), picked(), move |line| send.send(line.to_string()).unwrap());
        tokio::pin!(commit);
        let mut before_the_end = Vec::new();
        loop {
            tokio::select! {
                biased;
                done = &mut commit => break done.map(|_| ()).unwrap(),
                Some(line) = printed.recv() => before_the_end.push(line),
            }
        }
        assert_eq!(before_the_end, ["Running lint", "Running tests"]);

        repo.write("a.txt", "b\n");
        repo.write("fail", "");
        checkout.refresh().await.unwrap();
        let error = checkout.commit(message("second"), picked()).await.unwrap_err();
        assert_eq!(error.message, "Running lint\nRunning tests");
    }

    #[tokio::test]
    async fn an_author_profile_wins_over_the_repositorys_config_and_an_amend_keeps_the_author() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["config", "user.name", "Home Me"]).await;
        repo.git(&["config", "user.email", "me@home.example"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        assert!(checkout.has_own_author().await);
        checkout.commit_as(Some(("Work Me".into(), "me@work.example".into())));
        repo.write("a.txt", "b\n");
        checkout.refresh().await.unwrap();
        checkout.commit(message("at work"), Picked { whole: vec![b"a.txt".to_vec()], parts: Vec::new() }).await.unwrap();
        assert_eq!(repo.git(&["log", "-1", "--format=%an <%ae> %cn <%ce>"]).await.trim(), "Work Me <me@work.example> Work Me <me@work.example>");

        // Amending a commit someone else made keeps them as its author, like git does.
        checkout.commit_as(Some(("Other".into(), "other@example.com".into())));
        checkout.commit(CommitOptions { amend: true, ..Default::default() }, Picked::default()).await.unwrap();
        assert_eq!(repo.git(&["log", "-1", "--format=%an %cn"]).await.trim(), "Work Me Other");

        checkout.commit_as(None);
        repo.write("a.txt", "c\n");
        checkout.refresh().await.unwrap();
        checkout.commit(message("at home"), Picked { whole: vec![b"a.txt".to_vec()], parts: Vec::new() }).await.unwrap();
        assert_eq!(repo.git(&["log", "-1", "--format=%an"]).await.trim(), "Home Me");
    }
}
