//! Reading objects and refs. Behind a trait, so one read can move off the git program without its callers changing.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::error::{GitError, GitResult, Problem};
use crate::oid::Oid;
use crate::process::end_kept;
use crate::program::Git;
use crate::run::KeptProcess;

/// Kept open per checkout once used.
const IDLE_READERS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Blob,
    Tree,
    Commit,
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectInfo {
    pub oid: Oid,
    pub kind: ObjectKind,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    /// In full, like `refs/heads/main`.
    pub name: String,
    pub oid: Oid,
    /// For an annotated tag, the commit it points at.
    pub peeled: Option<Oid>,
    pub upstream: Option<String>,
    /// What a symbolic ref like `refs/remotes/origin/HEAD` points at.
    pub symbolic: Option<String>,
    /// Seconds since 1970. For a tag without a commit it's 0.
    pub committed_at: i64,
    pub subject: String,
}

#[async_trait]
pub trait GitReads: Send + Sync {
    /// `spec` is anything git resolves to an object: an id, `HEAD:path`, `:path` for the staged version.
    async fn info(&self, spec: &[u8]) -> GitResult<Option<ObjectInfo>>;

    /// `Problem::TooLarge` when it's over `limit` bytes.
    async fn object(&self, spec: &[u8], limit: u64) -> GitResult<Option<(ObjectInfo, Vec<u8>)>>;

    async fn refs(&self) -> GitResult<Vec<Ref>>;
}

/// Reads through git itself, objects over `cat-file` processes that stay open.
pub struct GitProgramReads {
    git: Arc<Git>,
    dir: PathBuf,
    idle: Mutex<Vec<Reader>>,
    closed: AtomicBool,
}

struct Reader {
    child: KeptProcess,
    stdin: Box<dyn AsyncWrite + Send + Unpin>,
    stdout: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
}

impl Reader {
    async fn start(git: &Arc<Git>, dir: &std::path::Path) -> GitResult<Self> {
        let kept = git.command(dir).args(["cat-file", "--batch-command", "-z"]).background().keep().await?;
        Ok(Self { child: kept.process, stdin: kept.stdin, stdout: BufReader::with_capacity(128 * 1024, kept.stdout) })
    }

    async fn ask(&mut self, command: &str, spec: &[u8]) -> GitResult<Option<ObjectInfo>> {
        let mut line = Vec::with_capacity(command.len() + spec.len() + 2);
        line.extend_from_slice(command.as_bytes());
        line.push(b' ');
        line.extend_from_slice(spec);
        line.push(0);
        self.stdin.write_all(&line).await?;
        self.stdin.flush().await?;

        // A missing object is answered with the name it was asked by, which can hold line breaks.
        let lines = 1 + spec.iter().filter(|byte| **byte == b'\n').count();
        let mut reply = Vec::new();
        if self.stdout.read_until(b'\n', &mut reply).await? == 0 {
            return Err(GitError::general("git stopped while reading the repository"));
        }
        if let Some(info) = parse_info(&reply) {
            return Ok(Some(info));
        }
        for _ in 1..lines {
            self.stdout.read_until(b'\n', &mut reply).await?;
        }
        if reply.ends_with(b" missing\n") || reply.ends_with(b" ambiguous\n") {
            return Ok(None);
        }
        Err(GitError::general(format!("git gave an unexpected answer: {}", String::from_utf8_lossy(&reply).trim())))
    }
}

fn parse_info(line: &[u8]) -> Option<ObjectInfo> {
    let mut parts = line.strip_suffix(b"\n")?.split(|byte| *byte == b' ');
    let oid = Oid::parse(parts.next()?)?;
    let kind = match parts.next()? {
        b"blob" => ObjectKind::Blob,
        b"tree" => ObjectKind::Tree,
        b"commit" => ObjectKind::Commit,
        b"tag" => ObjectKind::Tag,
        _ => return None,
    };
    let size = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    parts.next().is_none().then_some(ObjectInfo { oid, kind, size })
}

impl GitProgramReads {
    pub fn new(git: Arc<Git>, dir: PathBuf) -> Self {
        Self { git, dir, idle: Mutex::new(Vec::new()), closed: AtomicBool::new(false) }
    }

    /// A reader only goes back once its answer was read to the end, so one dropped half way can't mix up the next answer.
    async fn take(&self) -> GitResult<Reader> {
        let idle = self.idle.lock().ok().and_then(|mut idle| idle.pop());
        match idle {
            Some(reader) => Ok(reader),
            None => Reader::start(&self.git, &self.dir).await,
        }
    }

    async fn give_back(&self, reader: Reader) {
        if self.closed.load(Ordering::Relaxed) {
            end_kept(reader.child, reader.stdin).await;
            return;
        }
        if let Ok(mut idle) = self.idle.lock()
            && idle.len() < IDLE_READERS
        {
            idle.push(reader);
        }
    }

    /// Ends the open processes and keeps none from then on. On Windows they'd keep the folder from being moved or deleted.
    pub(crate) async fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let readers = self.idle.lock().map(|mut idle| std::mem::take(&mut *idle)).unwrap_or_default();
        for reader in readers {
            end_kept(reader.child, reader.stdin).await;
        }
    }
}

#[async_trait]
impl GitReads for GitProgramReads {
    async fn info(&self, spec: &[u8]) -> GitResult<Option<ObjectInfo>> {
        let mut reader = self.take().await?;
        let info = reader.ask("info", spec).await?;
        self.give_back(reader).await;
        Ok(info)
    }

    async fn object(&self, spec: &[u8], limit: u64) -> GitResult<Option<(ObjectInfo, Vec<u8>)>> {
        let mut reader = self.take().await?;
        let Some(info) = reader.ask("contents", spec).await? else {
            self.give_back(reader).await;
            return Ok(None);
        };
        // The reader isn't given back, so the process ends instead of sending it all.
        if info.size > limit {
            return Err(GitError::new(Problem::TooLarge, "This file is too large to show"));
        }
        let mut bytes = vec![0; info.size as usize + 1];
        reader.stdout.read_exact(&mut bytes).await?;
        bytes.pop();
        self.give_back(reader).await;
        Ok(Some((info, bytes)))
    }

    async fn refs(&self) -> GitResult<Vec<Ref>> {
        const FORMAT: &str = "%(refname)%00%(objectname)%00%(*objectname)%00%(upstream)%00%(symref)%00%(committerdate:unix)%(*committerdate:unix)%00%(subject)";
        let output = self.git.command(&self.dir).args(["for-each-ref", "--format", FORMAT]).background().run().await?;
        Ok(output.stdout.split(|byte| *byte == b'\n').filter_map(parse_ref).collect())
    }
}

fn parse_ref(line: &[u8]) -> Option<Ref> {
    let text = |part: &[u8]| String::from_utf8_lossy(part).into_owned();
    let optional = |part: &[u8]| (!part.is_empty()).then(|| text(part));
    let mut parts = line.split(|byte| *byte == 0);
    Some(Ref {
        name: text(parts.next()?),
        oid: Oid::parse(parts.next()?)?,
        peeled: Oid::parse(parts.next()?),
        upstream: optional(parts.next()?),
        symbolic: optional(parts.next()?),
        committed_at: text(parts.next()?).parse().unwrap_or(0),
        subject: text(parts.next()?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    fn reads(repo: &TestRepo) -> GitProgramReads {
        GitProgramReads::new(repo.program(), repo.dir().to_path_buf())
    }

    #[tokio::test]
    async fn committed_and_staged_versions_are_read_byte_for_byte() {
        for format in ["sha1", "sha256"] {
            let repo = TestRepo::with_format(format).await;
            let binary: Vec<u8> = (0..=255).cycle().take(300_000).collect();
            std::fs::write(repo.dir().join("data.bin"), &binary).unwrap();
            repo.write("empty.txt", "");
            repo.commit_all("first").await;
            repo.write("empty.txt", "staged\n");
            repo.git(&["add", "empty.txt"]).await;

            let reads = reads(&repo);
            let (info, bytes) = reads.object(b"HEAD:data.bin", u64::MAX).await.unwrap().unwrap();
            assert_eq!((info.kind, info.size), (ObjectKind::Blob, 300_000));
            assert!(bytes == binary);
            assert_eq!(reads.object(b"HEAD:empty.txt", u64::MAX).await.unwrap().unwrap().1, b"");
            assert_eq!(reads.object(b":empty.txt", u64::MAX).await.unwrap().unwrap().1, b"staged\n");
            assert_eq!(reads.info(b"HEAD").await.unwrap().unwrap().kind, ObjectKind::Commit);
        }
    }

    #[tokio::test]
    async fn a_missing_object_doesnt_break_the_reads_after_it() {
        let repo = TestRepo::new().await;
        repo.write("a b.txt", "x");
        repo.commit_all("first").await;
        let reads = reads(&repo);
        for missing in [&b"HEAD:nope"[..], b"HEAD:with\nline\nbreaks", b"HEAD:a b", b"0000000000000000000000000000000000000000"] {
            assert_eq!(reads.info(missing).await.unwrap(), None);
            assert_eq!(reads.object(b"HEAD:a b.txt", 10).await.unwrap().unwrap().1, b"x");
        }
        let error = reads.object(b"HEAD:a b.txt", 0).await.unwrap_err();
        assert_eq!(error.problem, Problem::TooLarge);
    }

    #[tokio::test]
    async fn a_read_given_up_half_way_doesnt_leak_into_the_next_one() {
        let repo = TestRepo::new().await;
        repo.write("big.txt", &"x".repeat(20_000_000));
        repo.write("small.txt", "small");
        repo.commit_all("first").await;
        let reads = reads(&repo);
        for delay in [0, 1, 3, 8, 20] {
            let _ = tokio::time::timeout(std::time::Duration::from_millis(delay), reads.object(b"HEAD:big.txt", u64::MAX)).await;
            assert_eq!(reads.object(b"HEAD:small.txt", 100).await.unwrap().unwrap().1, b"small");
        }
    }

    #[tokio::test]
    async fn refs_carry_their_upstream_and_what_a_tag_points_at() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "x");
        repo.commit_all("Subject with \"quotes\"").await;
        repo.git(&["tag", "--annotate", "v1", "--message", "tag message"]).await;
        let copy = repo.folder().join("copy");
        repo.git(&["clone", "--quiet", &repo.dir().to_string_lossy(), &copy.to_string_lossy()]).await;

        let refs = GitProgramReads::new(repo.program(), copy).refs().await.unwrap();
        let find = |name: &str| refs.iter().find(|found| found.name == name).unwrap_or_else(|| panic!("{name} is missing"));
        let main = find("refs/heads/main");
        assert_eq!((main.upstream.as_deref(), main.subject.as_str()), (Some("refs/remotes/origin/main"), "Subject with \"quotes\""));
        assert!(main.committed_at > 0);
        assert_eq!(find("refs/remotes/origin/HEAD").symbolic.as_deref(), Some("refs/remotes/origin/main"));
        let tag = find("refs/tags/v1");
        assert_eq!(tag.peeled, Some(main.oid));
        assert_eq!(tag.committed_at, main.committed_at);
    }
}
