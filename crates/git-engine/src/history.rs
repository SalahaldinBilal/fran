//! Reading commits.

use serde::Serialize;

use crate::checkout::Checkout;
use crate::diff::sides::{Comparison, Side};
use crate::error::{GitError, GitResult};
use crate::oid::Oid;
use crate::fuzzy::{ID_SCORE, Prepared, prepare, word_score};
use crate::message::{CommitMessage, Person, co_authors};
use crate::status::{letters_in_order, query_words};

const SEPARATOR: char = '\u{1f}';
const PEOPLE_SEPARATOR: char = '\u{1e}';

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitSummary {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub co_authors: Vec<Person>,
    /// Seconds since 1970.
    pub authored_at: i64,
    pub subject: String,
}

/// A file a commit changed, compared with its first parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFile {
    pub path: Vec<u8>,
    pub original: Option<Vec<u8>>,
    /// Git's letter: `A`, `M`, `D`, `R`, `C`, `T`.
    pub status: u8,
    pub old: Side,
    pub new: Side,
}

impl CommitFile {
    pub fn comparison(&self) -> Comparison {
        Comparison { path: self.path.clone(), old: self.old, new: self.new }
    }
}

impl AsRef<CommitSummary> for CommitSummary {
    fn as_ref(&self) -> &CommitSummary {
        self
    }
}

/// What `git log` prints for `parse_summary`, with `more` fields of its own. The subject is last, since it can hold
/// any character but a line break, which the co-authors come after.
pub(crate) fn summary_format(more: &[&str]) -> String {
    let separator = SEPARATOR.to_string();
    let fields = [&["%H", "%P", "%an", "%ae", "%at"], more, &["%s"]].concat().join(&separator);
    format!("--format={fields}%n%(trailers:key=Co-authored-by,valueonly,unfold,separator=%x{:02x})", PEOPLE_SEPARATOR as u32)
}

/// The commit, and the fields asked for on top.
pub(crate) fn parse_summary<const MORE: usize>(record: &str) -> Option<(CommitSummary, [&str; MORE])> {
    let mut parts = record.trim_start_matches('\n').splitn(6 + MORE, SEPARATOR);
    let id = parts.next()?.trim().to_string();
    let parents = parts.next()?.split_whitespace().map(str::to_string).collect();
    let author = parts.next()?.to_string();
    let email = parts.next()?.to_string();
    let authored_at = parts.next()?.parse().ok()?;
    let mut more = [""; MORE];
    for field in &mut more {
        *field = parts.next()?;
    }
    let (subject, people) = parts.next()?.split_once('\n')?;
    let co_authors = co_authors(people.split(PEOPLE_SEPARATOR), &email);
    Some((CommitSummary { id, parents, author, email, co_authors, authored_at, subject: subject.to_string() }, more))
}

fn parse_log(output: &str) -> Vec<CommitSummary> {
    output.split('\0').filter_map(parse_summary::<0>).map(|(commit, _)| commit).collect()
}

fn commit_id(text: &str) -> GitResult<String> {
    Oid::parse(text.as_bytes()).map(|oid| oid.to_string()).ok_or_else(|| GitError::general(format!("\"{text}\" isn't a commit id")))
}

impl Checkout {
    /// Newest first. `from` is a branch or commit, HEAD when None. Empty before the first commit.
    pub async fn log(&self, from: Option<&str>, skip: u32, count: u32) -> GitResult<Vec<CommitSummary>> {
        self.read_log(from.unwrap_or("HEAD"), &[format!("--skip={skip}"), format!("--max-count={count}")]).await
    }

    /// Every commit reachable from `from`, newest first, for searching. About 175 bytes a commit.
    pub async fn log_all(&self, from: &str) -> GitResult<Vec<CommitSummary>> {
        self.read_log(from, &[]).await
    }

    async fn read_log(&self, from: &str, limits: &[String]) -> GitResult<Vec<CommitSummary>> {
        if from.starts_with('-') {
            return Err(GitError::general(format!("\"{from}\" isn't a branch or commit")));
        }
        if self.reads().info(from.as_bytes()).await?.is_none() {
            return Ok(Vec::new());
        }
        let output = self.command().args(["log", "-z", &summary_format(&[])]).args(limits).args(["--end-of-options", from, "--"]).background().text().await?;
        Ok(parse_log(&output))
    }

    /// Commits `to` has and `from` hasn't, newest first. Both are commit ids.
    pub async fn commits_between(&self, from: &str, to: &str) -> GitResult<Vec<CommitSummary>> {
        let (from, to) = (commit_id(from)?, commit_id(to)?);
        let output = self.command().args(["log", "-z", &summary_format(&[]), &format!("{from}..{to}"), "--"]).background().text().await?;
        Ok(parse_log(&output))
    }

    /// What changed from one commit to another, renames looked for within git's limit, and whether it skipped them.
    pub async fn files_between(&self, from: &str, to: &str) -> GitResult<CommitFiles> {
        let (from, to) = (commit_id(from)?, commit_id(to)?);
        let command = self.command().args(["diff-tree", "-r", "-z", "--raw", "--no-ext-diff", "--no-textconv", "-M"]).arg(format!("-l{RENAME_LIMIT}")).arg(from).arg(to);
        let files = parse_raw(&command.background().run().await?.stdout)?;
        let renames_skipped = over_rename_limit(&files, RENAME_LIMIT);
        Ok(CommitFiles { files, renames_skipped })
    }

    /// The commit a branch, tag, id or other name points at, None when there's no such commit.
    pub async fn resolve_commit(&self, name: &str) -> GitResult<Option<String>> {
        let name = name.trim();
        if name.is_empty() || name.starts_with('-') {
            return Ok(None);
        }
        Ok(self.reads().info(format!("{name}^{{commit}}").as_bytes()).await?.map(|info| info.oid.to_string()))
    }

    /// Where two commits' histories split, None when they share nothing.
    pub async fn merge_base(&self, a: &str, b: &str) -> GitResult<Option<String>> {
        let (a, b) = (commit_id(a)?, commit_id(b)?);
        let output = self.command().args(["merge-base", "--end-of-options", &a, &b]).background().output().await?;
        match output.status.code() {
            Some(0) => Ok(Some(commit_id(String::from_utf8_lossy(&output.stdout).trim())?)),
            Some(1) => Ok(None),
            _ => Err(output.error()),
        }
    }

    /// The commit's message after its subject, empty when there's none.
    pub async fn commit_body(&self, commit: &str) -> GitResult<CommitMessage> {
        let oid = Oid::parse(commit.as_bytes()).ok_or_else(|| GitError::general(format!("\"{commit}\" isn't a commit id")))?;
        let body = self.command().args(["log", "-1", "--format=%b", "--end-of-options"]).arg(oid.to_string()).arg("--").background().text().await?;
        Ok(CommitMessage::of_body(&body))
    }

    /// The commit's signature and the text it signs, None for an unsigned commit.
    pub async fn commit_signature(&self, commit: &str) -> GitResult<Option<CommitSignature>> {
        let oid = Oid::parse(commit.as_bytes()).ok_or_else(|| GitError::general(format!("\"{commit}\" isn't a commit id")))?;
        let object = self.reads().object(oid.to_string().as_bytes(), SIGNED_COMMIT_LIMIT).await?;
        Ok(object.and_then(|(_, bytes)| split_signature(&bytes)))
    }

    /// What a commit changed against its first parent, or against nothing for the first commit.
    /// Finding renames compares every added file with every deleted one, so on a large commit it takes far longer.
    pub async fn commit_files(&self, commit: &str, renames: Renames) -> GitResult<CommitFiles> {
        let oid = Oid::parse(commit.as_bytes()).ok_or_else(|| GitError::general(format!("\"{commit}\" isn't a commit id")))?;
        let parent = format!("{oid}^");
        let has_parent = self.reads().info(parent.as_bytes()).await?.is_some();
        let mut command = self.command().args(["diff-tree", "-r", "-z", "--raw", "--no-commit-id", "--no-ext-diff", "--no-textconv"]);
        command = match renames {
            Renames::No => command.arg("--no-renames"),
            Renames::UpTo(limit) => command.arg("-M").arg(format!("-l{limit}")),
            Renames::All => command.arg("-M").arg("-l0"),
        };
        command = if has_parent { command.arg(&parent).arg(oid.to_string()) } else { command.arg("--root").arg(oid.to_string()) };
        let files = parse_raw(&command.background().run().await?.stdout)?;
        let renames_skipped = matches!(renames, Renames::UpTo(limit) if over_rename_limit(&files, limit));
        Ok(CommitFiles { files, renames_skipped })
    }
}

/// How hard to look for files a commit moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Renames {
    No,
    /// Only files moved unchanged when more files than this were both added and deleted, like git's `diff.renameLimit`.
    UpTo(u32),
    All,
}

/// Git's own default for `diff.renameLimit`.
pub const RENAME_LIMIT: u32 = 1000;

#[derive(Debug, Clone, Default)]
pub struct CommitFiles {
    pub files: Vec<CommitFile>,
    /// Too many files were added and deleted, so only the ones moved unchanged were found.
    pub renames_skipped: bool,
}

/// Git compares added and deleted files only while one side is within the limit and both together within its square.
/// The files left added and deleted are the ones it would have compared, since those it matches first drop out.
fn over_rename_limit(files: &[CommitFile], limit: u32) -> bool {
    let added = files.iter().filter(|file| file.status == b'A').count() as u64;
    let deleted = files.iter().filter(|file| file.status == b'D').count() as u64;
    let limit = u64::from(limit);
    added > 0 && deleted > 0 && !((added <= limit || deleted <= limit) && added * deleted <= limit * limit)
}

/// Positions in `commits` of the ones a search finds, in both orders it can show.
#[derive(Debug, Default)]
pub struct CommitMatches {
    /// In the order of `commits`, newest first.
    pub newest: Vec<u32>,
    /// Best match first, the newer of two that score the same first.
    pub best: Vec<u32>,
}

/// Each word has to be found in the subject, or the name or email of the author or a co-author, or start the commit id.
/// A word scores by the field it matches best in, and a commit by the average of its words.
pub fn matching_commits<C: AsRef<CommitSummary> + Sync>(commits: &[C], text: &str) -> CommitMatches {
    let words = query_words(text);
    let lowered: Vec<String> = text.split_whitespace().map(str::to_ascii_lowercase).collect();
    let score = |commit: &C| -> Option<f64> {
        let commit = commit.as_ref();
        let mut fields = vec![commit.subject.as_str(), commit.author.as_str(), commit.email.as_str()];
        fields.extend(commit.co_authors.iter().flat_map(|person| [person.name.as_str(), person.email.as_str()]));
        let mut prepared: Vec<Option<Prepared>> = fields.iter().map(|_| None).collect();
        let mut total = 0.0;
        for (word, typed) in words.iter().zip(&lowered) {
            let mut best = commit.id.starts_with(typed.as_str()).then_some(ID_SCORE);
            for (field, slot) in fields.iter().zip(prepared.iter_mut()) {
                // The cheap check first, since most commits don't match.
                if !letters_in_order(word, field) {
                    continue;
                }
                let target = slot.get_or_insert_with(|| prepare(field));
                if let Some(found) = word_score(word, target) {
                    best = Some(best.map_or(found, |current: f64| current.max(found)));
                }
            }
            total += best?;
        }
        Some(total / words.len().max(1) as f64)
    };
    // A short word can match nearly every commit, and scoring 100,000 of them on one thread takes about 250 ms.
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get()).min(8);
    let size = commits.len().div_ceil(threads).max(1);
    let scored: Vec<(u32, f64)> = std::thread::scope(|scope| {
        let parts: Vec<_> = commits
            .chunks(size)
            .enumerate()
            .map(|(part, chunk)| {
                let score = &score;
                scope.spawn(move || {
                    let start = part * size;
                    chunk.iter().enumerate().filter_map(|(offset, commit)| score(commit).map(|found| ((start + offset) as u32, found))).collect::<Vec<_>>()
                })
            })
            .collect();
        parts.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
    });
    let newest = scored.iter().map(|(position, _)| *position).collect();
    let mut ranked = scored;
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    CommitMatches { newest, best: ranked.into_iter().map(|(position, _)| position).collect() }
}

/// `:mode mode oid oid status\0path\0`, with a second path after renames and copies.
fn parse_raw(output: &[u8]) -> GitResult<Vec<CommitFile>> {
    let unreadable = || GitError::general("git diff-tree printed something Fran can't read");
    let mut tokens = output.split(|byte| *byte == 0).filter(|token| !token.is_empty());
    let mut files = Vec::new();
    while let Some(head) = tokens.next() {
        let head = std::str::from_utf8(head.strip_prefix(b":").ok_or_else(unreadable)?).map_err(|_| unreadable())?;
        let fields: Vec<&str> = head.split(' ').collect();
        let [old_mode, new_mode, old_oid, new_oid, status] = fields[..] else {
            return Err(unreadable());
        };
        let mode = |text: &str| u32::from_str_radix(text, 8).map_err(|_| unreadable());
        let side = |mode: u32, oid: &str| -> GitResult<Side> { if mode == 0 { Ok(Side::Nothing) } else { Ok(Side::Object { oid: Oid::parse(oid.as_bytes()).ok_or_else(unreadable)?, mode }) } };
        let letter = *status.as_bytes().first().ok_or_else(unreadable)?;
        let first = tokens.next().ok_or_else(unreadable)?.to_vec();
        let (path, original) = if matches!(letter, b'R' | b'C') { (tokens.next().ok_or_else(unreadable)?.to_vec(), Some(first)) } else { (first, None) };
        files.push(CommitFile { path, original, status: letter, old: side(mode(old_mode)?, old_oid)?, new: side(mode(new_mode)?, new_oid)? });
    }
    Ok(files)
}

/// A commit with a very long message isn't read for its signature past this.
const SIGNED_COMMIT_LIMIT: u64 = 16 * 1024 * 1024;

pub struct CommitSignature {
    /// As stored, like `-----BEGIN SSH SIGNATURE-----`.
    pub armored: String,
    /// The commit without its signature header, which is what was signed.
    pub payload: Vec<u8>,
}

/// Takes `gpgsig` out of a commit object, or `gpgsig-sha256` when there's no `gpgsig`, the way git does to check it.
pub fn split_signature(object: &[u8]) -> Option<CommitSignature> {
    let header_end = object.windows(2).position(|pair| pair == b"\n\n").map(|at| at + 1).unwrap_or(object.len());
    let (headers, body) = object.split_at(header_end);
    let lines: Vec<&[u8]> = headers.split_inclusive(|byte| *byte == b'\n').collect();
    let name = [&b"gpgsig "[..], b"gpgsig-sha256 "].into_iter().find(|name| lines.iter().any(|line| line.starts_with(name)))?;
    let mut payload = Vec::with_capacity(object.len());
    let mut armored = Vec::new();
    let (mut inside, mut first) = (false, true);
    for line in lines {
        if let Some(value) = line.strip_prefix(name) {
            inside = true;
            if first {
                armored.extend_from_slice(value);
            }
            continue;
        }
        if inside && let Some(more) = line.strip_prefix(b" ") {
            if first {
                armored.extend_from_slice(more);
            }
            continue;
        }
        if inside {
            first = false;
        }
        inside = false;
        payload.extend_from_slice(line);
    }
    payload.extend_from_slice(body);
    Some(CommitSignature { armored: String::from_utf8_lossy(&armored).into_owned(), payload })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    #[tokio::test]
    async fn the_whole_branch_is_searched_by_subject_author_email_and_the_start_of_the_id() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("Fix login redirect").await;
        repo.write("a.txt", "b\n");
        repo.git(&["-c", "user.name=Zoë Müller", "-c", "user.email=zoe@example.org", "commit", "--quiet", "-am", "Add dark theme"]).await;
        repo.write("a.txt", "c\n");
        repo.commit_all("Update readme").await;
        repo.write("a.txt", "d\n");
        repo.commit_all("Prefix the output").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let all = checkout.log_all("HEAD").await.unwrap();
        let subjects = |found: Vec<u32>| found.into_iter().map(|at| all[at as usize].subject.as_str()).collect::<Vec<_>>();
        let newest = |text: &str| subjects(matching_commits(&all, text).newest);
        let best = |text: &str| subjects(matching_commits(&all, text).best);
        assert_eq!(newest("ADD"), ["Add dark theme"]);
        assert_eq!(newest("upd rdm"), ["Update readme"]);
        // Words in any order, each in a field of its own, accents and case aside.
        assert_eq!(newest("muller theme"), ["Add dark theme"]);
        assert_eq!(newest("zoe@ dark"), ["Add dark theme"]);
        assert_eq!(newest(&all[3].id[..6].to_uppercase()), ["Fix login redirect"]);
        // A word isn't put together from the end of the subject and the start of the name.
        assert!(newest("themezoe").is_empty());

        // A word that starts the subject beats one buried in a newer commit's.
        assert_eq!(newest("fix"), ["Prefix the output", "Fix login redirect"]);
        assert_eq!(best("fix"), ["Fix login redirect", "Prefix the output"]);
    }

    #[tokio::test]
    async fn history_pages_and_the_files_of_each_commit_including_the_first() {
        let repo = TestRepo::new().await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        assert!(checkout.log(None, 0, 10).await.unwrap().is_empty());

        repo.write("a.txt", "a\nsome lines\nso a rename\nis recognised\n");
        repo.commit_all("first").await;
        repo.git(&["mv", "a.txt", "b.txt"]).await;
        repo.write("new  name.txt", "x\n");
        repo.commit_all("second, with a subject\u{1f}that has odd characters").await;

        let all = checkout.log(None, 0, 10).await.unwrap();
        assert_eq!(all.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(), ["second, with a subject\u{1f}that has odd characters", "first"]);
        let older = checkout.log(None, 1, 10).await.unwrap();
        assert_eq!(older.len(), 1);
        assert!(older[0].parents.is_empty());

        let shown = |files: CommitFiles| files.files.iter().map(|file| (file.status, file.path.clone(), file.original.clone())).collect::<Vec<_>>();
        let files = checkout.commit_files(&all[0].id, Renames::UpTo(RENAME_LIMIT)).await.unwrap();
        assert_eq!(shown(files), [(b'R', b"b.txt".to_vec(), Some(b"a.txt".to_vec())), (b'A', b"new  name.txt".to_vec(), None)]);
        // Without looking for renames, the same move is a delete and an add, even with renames on in the config.
        repo.git(&["config", "diff.renames", "true"]).await;
        let quick = checkout.commit_files(&all[0].id, Renames::No).await.unwrap();
        assert_eq!(shown(quick), [(b'D', b"a.txt".to_vec(), None), (b'A', b"b.txt".to_vec(), None), (b'A', b"new  name.txt".to_vec(), None)]);
        let first = checkout.commit_files(&older[0].id, Renames::All).await.unwrap();
        assert_eq!(first.files.len(), 1);
        assert_eq!(first.files[0].old, Side::Nothing);
    }

    #[tokio::test]
    async fn two_branches_compare_by_what_each_has_and_the_files_since_they_split() {
        let repo = TestRepo::new().await;
        repo.write("shared.txt", "one\n");
        repo.commit_all("shared").await;
        repo.git(&["tag", "v1"]).await;
        repo.git(&["switch", "--quiet", "-c", "feature"]).await;
        repo.write("feature.txt", "f\n");
        repo.commit_all("on feature").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("shared.txt", "two\n");
        repo.commit_all("on main").await;
        repo.git(&["switch", "--quiet", "--orphan", "lonely"]).await;
        repo.write("other.txt", "x\n");
        repo.commit_all("unrelated").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let main = checkout.resolve_commit("main").await.unwrap().unwrap();
        let feature = checkout.resolve_commit("feature").await.unwrap().unwrap();
        let tag = checkout.resolve_commit("v1").await.unwrap().unwrap();
        assert!(checkout.resolve_commit("no-such-branch").await.unwrap().is_none());
        assert!(checkout.resolve_commit("--all").await.unwrap().is_none());
        assert_eq!(checkout.resolve_commit(&main[..8]).await.unwrap().as_deref(), Some(main.as_str()));

        let split = checkout.merge_base(&main, &feature).await.unwrap().unwrap();
        assert_eq!(split, tag);
        let subjects = |commits: Vec<CommitSummary>| commits.into_iter().map(|commit| commit.subject).collect::<Vec<_>>();
        assert_eq!(subjects(checkout.commits_between(&main, &feature).await.unwrap()), ["on feature"]);
        assert_eq!(subjects(checkout.commits_between(&feature, &main).await.unwrap()), ["on main"]);
        // Since they split, feature only added its file. Compared directly, main's edit shows too.
        let paths = |files: CommitFiles| files.files.into_iter().map(|file| String::from_utf8(file.path).unwrap()).collect::<Vec<_>>();
        assert_eq!(paths(checkout.files_between(&split, &feature).await.unwrap()), ["feature.txt"]);
        assert_eq!(paths(checkout.files_between(&main, &feature).await.unwrap()), ["feature.txt", "shared.txt"]);

        let lonely = checkout.resolve_commit("lonely").await.unwrap().unwrap();
        assert!(checkout.merge_base(&main, &lonely).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn the_body_comes_without_the_subject() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("Subject only").await;
        repo.write("a.txt", "b\n");
        repo.commit_all("Fix the parser\n\nIt choked on tabs.\n\n- one\n- two\n").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let all = checkout.log(None, 0, 10).await.unwrap();
        assert_eq!(checkout.commit_body(&all[0].id).await.unwrap().text, "It choked on tabs.\n\n- one\n- two");
        assert_eq!(checkout.commit_body(&all[1].id).await.unwrap(), CommitMessage::default());
    }

    #[tokio::test]
    async fn co_authors_are_read_in_every_list_and_found_by_the_search() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        // With a separator of Fran's own in the subject, a value folded over two lines, someone named twice and one without an email.
        let message = "Pair on\u{1f}it\n\nWhy.\n\nCo-authored-by: Ana\n  Alvarez <ana@x.org>\nCo-Authored-By: Zoë <zoe@x.org>\nCo-authored-by: Ana A <ANA@x.org>\nCo-authored-by: Nobody\n";
        repo.git(&["add", "--all"]).await;
        repo.git(&["-c", "user.name=Cy", "-c", "user.email=cy@x.org", "commit", "--quiet", "-m", message]).await;
        repo.write("a.txt", "b\n");
        repo.git(&["-c", "user.name=Cy", "-c", "user.email=cy@x.org", "commit", "--quiet", "-am", "Alone\n\nCo-authored-by: Cy <Cy@x.org>"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let people = |commit: &CommitSummary| commit.co_authors.iter().map(|person| format!("{} <{}>", person.name, person.email)).collect::<Vec<_>>();

        let log = checkout.log_all("HEAD").await.unwrap();
        assert_eq!(people(&log[1]), ["Ana Alvarez <ana@x.org>", "Zoë <zoe@x.org>"]);
        assert_eq!(log[1].subject, "Pair on\u{1f}it");
        assert!(people(&log[0]).is_empty(), "the author isn't a co-author too");
        let history = checkout.read_history(crate::log::HistoryQuery::default()).await.unwrap().all().await.unwrap();
        assert_eq!(history.iter().map(|row| people(&row.commit)).collect::<Vec<_>>(), log.iter().map(people).collect::<Vec<_>>());
        assert_eq!(people(&checkout.reflog(1, 1).await.unwrap()[0].commit).len(), 2);

        assert_eq!(matching_commits(&log, "alvarez").newest, [1]);
        assert_eq!(matching_commits(&log, "zoe@ pair").newest, [1]);
        assert_eq!(checkout.commit_body(&log[1].id).await.unwrap().text, "Why.\n\nCo-authored-by: Nobody");
    }

    #[tokio::test]
    async fn past_the_limit_only_files_moved_unchanged_are_found_and_it_says_so() {
        let repo = TestRepo::new().await;
        let text = |name: &str| format!("{name}\nline two of a file\nline three of a file\nline four of a file\nline five\n");
        for name in ["one", "two", "three", "same"] {
            repo.write(&format!("old/{name}.txt"), &text(name));
        }
        repo.commit_all("first").await;
        // Other names, since git pairs files with the same name in other folders before it looks at the limit.
        for (name, renamed) in [("one", "uno"), ("two", "dos"), ("three", "tres")] {
            repo.remove(&format!("old/{name}.txt"));
            repo.write(&format!("new/{renamed}.txt"), &format!("{}changed\n", text(name)));
        }
        repo.git(&["mv", "old/same.txt", "new/same.txt"]).await;
        repo.commit_all("move").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let head = checkout.log(None, 0, 1).await.unwrap()[0].id.clone();
        let renamed = |files: &CommitFiles| files.files.iter().filter(|file| file.status == b'R').count();

        let limited = checkout.commit_files(&head, Renames::UpTo(2)).await.unwrap();
        assert!(limited.renames_skipped);
        assert_eq!(renamed(&limited), 1);
        let within = checkout.commit_files(&head, Renames::UpTo(3)).await.unwrap();
        assert!(!within.renames_skipped);
        assert_eq!(renamed(&within), 4);
        let all = checkout.commit_files(&head, Renames::All).await.unwrap();
        assert!(!all.renames_skipped);
        assert_eq!(renamed(&all), 4);
    }
}
