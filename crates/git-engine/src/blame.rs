//! Which commit each line of a file came from, read with `git blame --incremental` as git finds them.

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::oid::Oid;

/// Lines `start` to `start + count`, counted from 0, came from `commits[commit]`, where they started at `source`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BlameRun {
    pub start: u32,
    pub count: u32,
    pub commit: u32,
    pub source: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameCommit {
    /// All zeros for lines not committed yet.
    pub id: String,
    pub author: String,
    pub email: String,
    pub authored_at: i64,
    pub subject: String,
    /// The commit before this one that had the file, and its path there, for blaming further back.
    pub previous: Option<(String, String)>,
    /// The file's path in this commit, which a rename since makes another one.
    pub path: String,
}

/// Turns git's incremental output into runs, a whole entry at a time.
#[derive(Default)]
struct BlameReader {
    pending: Vec<u8>,
    commits: Vec<BlameCommit>,
    /// Where each commit is in `commits`, by id.
    known: std::collections::HashMap<String, u32>,
    /// The entry being read: its commit and lines.
    current: Option<(u32, BlameRun)>,
    /// Commits whose first entry was read to its end, which is where all of a commit's details come.
    finished: usize,
    sent: usize,
}

impl BlameReader {
    /// Runs read to their end, and the commits they name that weren't sent yet, which go at the end of the list in
    /// this order.
    fn push(&mut self, bytes: &[u8]) -> (Vec<BlameRun>, Vec<BlameCommit>) {
        self.pending.extend_from_slice(bytes);
        let mut runs = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
            if let Some(run) = self.line(&line) {
                runs.push(run);
                self.finished = self.commits.len();
            }
        }
        let commits = self.commits[self.sent..self.finished].to_vec();
        self.sent = self.finished;
        (runs, commits)
    }

    fn line(&mut self, line: &str) -> Option<BlameRun> {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if self.current.is_none() {
            // `<id> <line before> <line now> <count>`
            let mut fields = value.split(' ');
            let (source, start, count) = (fields.next()?.parse::<u32>().ok()?, fields.next()?.parse::<u32>().ok()?, fields.next()?.parse::<u32>().ok()?);
            Oid::parse(key.as_bytes())?;
            let index = *self.known.entry(key.to_string()).or_insert_with(|| {
                self.commits.push(BlameCommit { id: key.to_string(), ..BlameCommit::default() });
                (self.commits.len() - 1) as u32
            });
            self.current = Some((index, BlameRun { start: start.saturating_sub(1), count, commit: index, source: source.saturating_sub(1) }));
            return None;
        }
        let (index, run) = self.current?;
        let commit = &mut self.commits[index as usize];
        match key {
            "author" => commit.author = value.to_string(),
            "author-mail" => commit.email = value.trim_start_matches('<').trim_end_matches('>').to_string(),
            "author-time" => commit.authored_at = value.parse().unwrap_or_default(),
            "summary" => commit.subject = value.to_string(),
            "previous" => commit.previous = value.split_once(' ').map(|(id, path)| (id.to_string(), path.to_string())),
            // Every entry ends with the file's name.
            "filename" => {
                if commit.path.is_empty() {
                    commit.path = value.to_string();
                }
                self.current = None;
                return Some(run);
            }
            _ => {}
        }
        None
    }
}

impl Checkout {
    /// Blames `path` as it is in `commit`, or as it is on disk. `found` gets runs as git finds them, with the commits
    /// they name that it hasn't had yet, in order.
    pub async fn blame(&self, path: &str, commit: Option<&str>, mut found: impl FnMut(Vec<BlameRun>, Vec<BlameCommit>) + Send + 'static) -> GitResult<()> {
        let path = path.trim_matches('/');
        if path.is_empty() {
            return Err(GitError::general("No file to blame"));
        }
        let mut command = self.command().args(["blame", "--incremental"]).env("GIT_LITERAL_PATHSPECS", "1").background();
        if let Some(commit) = commit {
            let oid = Oid::parse(commit.as_bytes()).ok_or_else(|| GitError::general(format!("\"{commit}\" isn't a commit id")))?;
            command = command.arg(oid.to_string());
        }
        let mut reader = BlameReader::default();
        command
            .args(["--", path])
            .on_output(move |bytes| {
                let (runs, commits) = reader.push(bytes);
                if !runs.is_empty() || !commits.is_empty() {
                    found(runs, commits);
                }
            })
            .run()
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;
    use std::sync::{Arc, Mutex};

    async fn blamed(checkout: &Checkout, path: &str, commit: Option<&str>) -> Vec<(String, String)> {
        let kept: Arc<Mutex<(Vec<BlameRun>, Vec<BlameCommit>)>> = Arc::default();
        let filling = kept.clone();
        checkout
            .blame(path, commit, move |runs, commits| {
                let mut kept = filling.lock().unwrap();
                kept.0.extend(runs);
                kept.1.extend(commits);
            })
            .await
            .unwrap();
        let (runs, commits) = kept.lock().unwrap().clone();
        let lines = runs.iter().map(|run| run.start + run.count).max().unwrap_or(0) as usize;
        let mut by_line = vec![(String::new(), String::new()); lines];
        for run in runs {
            for line in run.start..run.start + run.count {
                let commit = &commits[run.commit as usize];
                by_line[line as usize] = (commit.subject.clone(), commit.author.clone());
            }
        }
        by_line
    }

    #[tokio::test]
    async fn each_line_names_the_commit_that_last_changed_it_and_lines_on_disk_too() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.commit_all("Start").await;
        repo.write("a.txt", "one\nTWO\nthree\n");
        repo.git(&["-c", "user.name=Zoë", "commit", "--quiet", "-am", "Shout two"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let subjects = |lines: Vec<(String, String)>| lines.into_iter().map(|(subject, _)| subject).collect::<Vec<_>>();
        assert_eq!(blamed(&checkout, "a.txt", None).await[1], ("Shout two".to_string(), "Zoë".to_string()));
        assert_eq!(subjects(blamed(&checkout, "a.txt", None).await), ["Start", "Shout two", "Start"]);
        let first = checkout.log(None, 1, 1).await.unwrap()[0].id.clone();
        assert_eq!(subjects(blamed(&checkout, "a.txt", Some(&first)).await), ["Start", "Start", "Start"]);

        // An edit on disk belongs to no commit yet.
        repo.write("a.txt", "one\nTWO\nthree\nfour\n");
        let lines = blamed(&checkout, "a.txt", None).await;
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[3].1, "Not Committed Yet");
    }

    #[tokio::test]
    async fn output_cut_anywhere_still_gives_each_commit_whole_with_where_its_lines_were() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.commit_all("Start").await;
        repo.write("a.txt", "zero\none\ntwo\nTHREE\n");
        repo.commit_all("Add zero and shout three").await;
        let output = repo.command().args(["blame", "--incremental", "--", "a.txt"]).run().await.unwrap().stdout;

        // A byte at a time, the worst a pipe can do.
        let mut reader = BlameReader::default();
        let (mut runs, mut commits) = (Vec::new(), Vec::new());
        for byte in &output {
            let (more_runs, more_commits) = reader.push(std::slice::from_ref(byte));
            runs.extend(more_runs);
            commits.extend(more_commits);
        }
        assert!(commits.iter().all(|commit: &BlameCommit| !commit.subject.is_empty() && commit.path == "a.txt" && commit.authored_at > 0), "{commits:?}");
        let start = commits.iter().position(|commit| commit.subject == "Start").unwrap() as u32;
        // "one" and "two" are lines 2 and 3 now, and were 1 and 2 in Start.
        let kept = runs.iter().find(|run| run.commit == start).unwrap();
        assert_eq!((kept.start, kept.count, kept.source), (1, 2, 0));
    }

    #[tokio::test]
    async fn a_commit_knows_the_one_before_it_through_a_rename() {
        let repo = TestRepo::new().await;
        repo.write("old.txt", "one\ntwo\nthree\nfour\n");
        repo.commit_all("Start").await;
        repo.git(&["mv", "old.txt", "new.txt"]).await;
        repo.write("new.txt", "one\ntwo\nthree\nFOUR\n");
        repo.commit_all("Rename and change").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let kept: Arc<Mutex<Vec<BlameCommit>>> = Arc::default();
        let filling = kept.clone();
        checkout.blame("new.txt", None, move |_, commits| filling.lock().unwrap().extend(commits)).await.unwrap();
        let commits = kept.lock().unwrap().clone();
        let changed = commits.iter().find(|commit| commit.subject == "Rename and change").unwrap();
        let start = commits.iter().find(|commit| commit.subject == "Start").unwrap();
        assert_eq!(changed.previous, Some((start.id.clone(), "old.txt".to_string())));
        assert!(checkout.blame("missing.txt", None, |_, _| {}).await.is_err());
    }
}
