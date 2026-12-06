//! Git processes kept open to run files through filters and text converters, so a file costs no new git and a filter
//! process (like LFS) starts once. What they store goes to a folder of their own, never into the repository.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::Semaphore;

use super::sides::Scratch;
use crate::checkout::Checkout;
use crate::config::Config;
use crate::error::{GitError, GitResult};
use crate::process::end_kept;
use crate::run::{GitCommand, KeptProcess};

/// The folder of stored objects starts over past this.
const MOST_WRITTEN: u64 = 256 * 1024 * 1024;
/// Both sides of a file convert at once, and a filter process like LFS runs once per set.
const SETS: usize = 2;

pub struct Converters {
    idle: std::sync::Mutex<Vec<Open>>,
    turns: Semaphore,
    closed: AtomicBool,
}

impl Default for Converters {
    fn default() -> Self {
        Self { idle: std::sync::Mutex::new(Vec::new()), turns: Semaphore::new(SETS), closed: AtomicBool::new(false) }
    }
}

struct Open {
    scratch: Scratch,
    /// Git reads the attributes and config once, so the processes start over when either changed.
    attributes: u64,
    config: Arc<Config>,
    hasher: Option<Pipe>,
    reader: Option<Pipe>,
    converter: Option<Pipe>,
    /// A random name no object has.
    end: Vec<u8>,
    written: u64,
}

struct Pipe {
    child: KeptProcess,
    stdin: Box<dyn AsyncWrite + Send + Unpin>,
    stdout: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
}

impl Pipe {
    async fn start(command: GitCommand) -> GitResult<Self> {
        let kept = command.keep().await?;
        Ok(Self { child: kept.process, stdin: kept.stdin, stdout: BufReader::with_capacity(128 * 1024, kept.stdout) })
    }

    async fn ask(&mut self, line: &[u8]) -> GitResult<Vec<u8>> {
        let mut asked = line.to_vec();
        asked.push(b'\n');
        self.stdin.write_all(&asked).await?;
        self.stdin.flush().await?;
        let mut reply = Vec::new();
        if self.stdout.read_until(b'\n', &mut reply).await? == 0 {
            return Err(GitError::general("git stopped while converting a file"));
        }
        reply.pop();
        Ok(reply)
    }

    /// The answer of `cat-file --batch`.
    async fn object(&mut self, line: &[u8]) -> GitResult<Vec<u8>> {
        let header = self.ask(line).await?;
        let size = header.rsplit(|byte| *byte == b' ').next().and_then(|size| std::str::from_utf8(size).ok()?.parse::<usize>().ok());
        let Some(size) = size.filter(|_| !header.ends_with(b" missing")) else {
            return Err(GitError::general(format!("git gave an unexpected answer: {}", String::from_utf8_lossy(&header))));
        };
        let mut bytes = vec![0; size + 1];
        self.stdout.read_exact(&mut bytes).await?;
        bytes.pop();
        Ok(bytes)
    }

    /// The answer of `cat-file --batch --textconv`, whose size is that of the object before it was converted. A name
    /// that's asked for right after it ends it, since git answers that with the name and `missing`.
    async fn converted(&mut self, line: &[u8], end: &[u8]) -> GitResult<Vec<u8>> {
        let mut asked = line.to_vec();
        asked.push(b'\n');
        asked.extend_from_slice(end);
        asked.push(b'\n');
        self.stdin.write_all(&asked).await?;
        self.stdin.flush().await?;
        let mut header = Vec::new();
        if self.stdout.read_until(b'\n', &mut header).await? == 0 || header.ends_with(b" missing\n") {
            return Err(GitError::general(format!("git gave an unexpected answer: {}", String::from_utf8_lossy(&header))));
        }
        let mut last = end.to_vec();
        last.extend_from_slice(b" missing\n");
        let mut bytes = Vec::new();
        loop {
            let start = bytes.len();
            if self.stdout.read_until(b'\n', &mut bytes).await? == 0 {
                return Err(GitError::general("git stopped while converting a file"));
            }
            if bytes[start..] == last[..] {
                bytes.truncate(start);
                // Git puts a line break after the contents.
                bytes.pop();
                return Ok(bytes);
            }
        }
    }
}

async fn end_set(set: Open) {
    for pipe in [set.hasher, set.reader, set.converter].into_iter().flatten() {
        end_kept(pipe.child, pipe.stdin).await;
    }
}

/// A path git reads from a line as it is.
fn fits_a_line(path: &[u8]) -> bool {
    !path.contains(&b'\n') && path.first() != Some(&b'"')
}

impl Open {
    fn command(&self, checkout: &Checkout) -> GitCommand {
        let objects = checkout.common_dir().join("objects");
        checkout.command().path_env("GIT_OBJECT_DIRECTORY", &self.scratch.0).path_env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &objects).env("GIT_FLUSH", "1").background()
    }

    async fn hash(&mut self, checkout: &Checkout, path: &[u8]) -> GitResult<Vec<u8>> {
        if self.hasher.is_none() {
            self.hasher = Some(Pipe::start(self.command(checkout).args(["hash-object", "-w", "--stdin-paths"])).await?);
        }
        let hasher = self.hasher.as_mut().expect("just started");
        hasher.ask(path).await
    }

    async fn read(&mut self, checkout: &Checkout, oid: &[u8]) -> GitResult<Vec<u8>> {
        if self.reader.is_none() {
            self.reader = Some(Pipe::start(self.command(checkout).args(["cat-file", "--batch"])).await?);
        }
        let reader = self.reader.as_mut().expect("just started");
        reader.object(oid).await
    }

    async fn convert(&mut self, checkout: &Checkout, oid: &[u8], path: &[u8]) -> GitResult<Vec<u8>> {
        if self.converter.is_none() {
            self.converter = Some(Pipe::start(self.command(checkout).args(["cat-file", "--batch", "--textconv"])).await?);
        }
        let converter = self.converter.as_mut().expect("just started");
        let mut line = oid.to_vec();
        line.push(b' ');
        line.extend_from_slice(path);
        converter.converted(&line, &self.end).await
    }
}

impl Converters {
    /// None when the path can't go through the open processes, so the caller does it the slow way.
    async fn with<T>(&self, checkout: &Checkout, path: &[u8], size: u64, work: impl AsyncFnOnce(&mut Open) -> GitResult<T>) -> Option<T> {
        if !fits_a_line(path) {
            return None;
        }
        let _turn = self.turns.acquire().await.ok()?;
        let (attributes, config) = (checkout.attributes().generation(), checkout.config());
        let current = |open: &Open| open.attributes == attributes && Arc::ptr_eq(&open.config, &config) && open.written < MOST_WRITTEN;
        let kept = self.idle.lock().ok().and_then(|mut idle| {
            idle.retain(|open| current(open));
            idle.pop()
        });
        let mut open = match kept {
            Some(open) => open,
            None => {
                let scratch = Scratch::new(checkout).await.ok()?;
                let mut random = [0u8; 16];
                getrandom::fill(&mut random).ok()?;
                let end = format!("fran-end-{}", hex::encode(random)).into_bytes();
                Open { scratch, attributes, config: config.clone(), hasher: None, reader: None, converter: None, end, written: 0 }
            }
        };
        open.written += size;
        // After an error half an answer may be left in a pipe, so that set isn't used again.
        let done = work(&mut open).await.ok()?;
        if self.closed.load(Ordering::Relaxed) {
            end_set(open).await;
        } else if let Ok(mut idle) = self.idle.lock() {
            idle.push(open);
        }
        Some(done)
    }

    /// Ends the open processes and keeps none from then on.
    pub(crate) async fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let sets = self.idle.lock().map(|mut idle| std::mem::take(&mut *idle)).unwrap_or_default();
        for set in sets {
            end_set(set).await;
        }
    }

    /// A file on disk as git would store it, through its filters.
    pub async fn stored(&self, checkout: &Checkout, path: &[u8], size: u64) -> Option<Vec<u8>> {
        self.with(checkout, path, size, async |open| {
            let oid = open.hash(checkout, path).await?;
            open.read(checkout, &oid).await
        })
        .await
    }

    /// What textconv makes of a stored object, or of a file on disk when `oid` is None.
    pub async fn text(&self, checkout: &Checkout, path: &[u8], oid: Option<&[u8]>, size: u64) -> Option<Vec<u8>> {
        self.with(checkout, path, size, async |open| {
            let oid = match oid {
                Some(oid) => oid.to_vec(),
                None => open.hash(checkout, path).await?,
            };
            open.convert(checkout, &oid, path).await
        })
        .await
    }
}
