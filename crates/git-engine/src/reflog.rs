//! Where HEAD has been, from its reflog.

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::GitResult;
use crate::history::CommitSummary;

const SEPARATOR: char = '\u{1f}';

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflogEntry {
    /// The commit HEAD was on after this step.
    #[serde(flatten)]
    pub commit: CommitSummary,
    /// Seconds since 1970, when HEAD moved.
    pub moved_at: i64,
    /// What moved it, like `commit`, `checkout`, `reset` or `rebase (finish)`.
    pub action: String,
    /// The rest of git's note, like `moving from main to feature`.
    pub note: String,
}

/// `commit (amend): Fix it` is `commit (amend)` and `Fix it`. A note without a colon is all action.
fn split_note(text: &str) -> (String, String) {
    match text.split_once(": ") {
        Some((action, note)) => (action.trim().to_string(), note.trim().to_string()),
        None => (text.trim().to_string(), String::new()),
    }
}

/// `HEAD@{1733400000}` with `--date=unix`.
fn moved_at(selector: &str) -> Option<i64> {
    selector.rsplit_once('{')?.1.strip_suffix('}')?.parse().ok()
}

fn parse(record: &str) -> Option<ReflogEntry> {
    let mut parts = record.trim_start_matches('\n').splitn(8, SEPARATOR);
    let id = parts.next()?.trim().to_string();
    let parents = parts.next()?.split_whitespace().map(str::to_string).collect();
    let author = parts.next()?.to_string();
    let email = parts.next()?.to_string();
    let authored_at = parts.next()?.parse().ok()?;
    let moved_at = moved_at(parts.next()?)?;
    let (action, note) = split_note(parts.next()?);
    let subject = parts.next().unwrap_or_default().trim_end_matches('\n').to_string();
    Some(ReflogEntry { commit: CommitSummary { id, parents, author, email, authored_at, subject }, moved_at, action, note })
}

impl Checkout {
    /// Newest first. Empty when HEAD has no reflog, like in a fresh clone with `core.logAllRefUpdates` off.
    pub async fn reflog(&self, skip: u32, count: u32) -> GitResult<Vec<ReflogEntry>> {
        if !crate::fs::is_file(self.git_dir().join("logs").join("HEAD")) {
            return Ok(Vec::new());
        }
        let format = format!("--format=%H{SEPARATOR}%P{SEPARATOR}%an{SEPARATOR}%ae{SEPARATOR}%at{SEPARATOR}%gd{SEPARATOR}%gs{SEPARATOR}%s");
        let output = self
            .command()
            .args(["log", "-g", "-z", "--date=unix", "--no-show-signature", &format, &format!("--skip={skip}"), &format!("--max-count={count}"), "--end-of-options", "HEAD", "--"])
            .background()
            .text()
            .await?;
        Ok(output.split('\0').filter(|record| !record.trim().is_empty()).filter_map(parse).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    #[tokio::test]
    async fn every_move_of_head_is_listed_newest_first_with_what_moved_it() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.write("a.txt", "b\n");
        repo.commit_all("second: with a colon").await;
        repo.git(&["switch", "--quiet", "-c", "feature"]).await;
        repo.git(&["reset", "--quiet", "--hard", "HEAD~1"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let entries = checkout.reflog(0, 10).await.unwrap();
        let shown: Vec<(&str, &str, &str)> = entries.iter().map(|entry| (entry.action.as_str(), entry.note.as_str(), entry.commit.subject.as_str())).collect();
        assert_eq!(shown, [
            ("reset", "moving to HEAD~1", "first"),
            ("checkout", "moving from main to feature", "second: with a colon"),
            ("commit", "second: with a colon", "second: with a colon"),
            ("commit (initial)", "first", "first"),
        ]);
        assert!(entries.iter().all(|entry| entry.moved_at > 1_000_000_000));
        // The commit a reset left behind is still there to go back to.
        assert_eq!(checkout.reflog(1, 1).await.unwrap()[0].commit.subject, "second: with a colon");
    }

    #[tokio::test]
    async fn no_reflog_is_an_empty_list() {
        let repo = TestRepo::new().await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        assert!(checkout.reflog(0, 10).await.unwrap().is_empty());
    }
}
