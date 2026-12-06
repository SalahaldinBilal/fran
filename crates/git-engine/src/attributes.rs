//! What .gitattributes says about a path, from one `check-attr` process that stays open.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::error::{GitError, GitResult};
use crate::process::end_kept;
use crate::program::Git;
use crate::run::KeptProcess;

const NAMES: [&str; 7] = ["text", "crlf", "eol", "ident", "filter", "working-tree-encoding", "diff"];
const REMEMBERED: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Attribute {
    #[default]
    Unspecified,
    Set,
    Unset,
    Value(String),
}

impl Attribute {
    fn parse(text: &[u8]) -> Self {
        match text {
            b"unspecified" => Self::Unspecified,
            b"set" => Self::Set,
            b"unset" => Self::Unset,
            value => Self::Value(String::from_utf8_lossy(value).into_owned()),
        }
    }

    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathAttributes {
    pub text: Attribute,
    pub eol: Attribute,
    pub ident: Attribute,
    pub filter: Attribute,
    pub encoding: Attribute,
    pub diff: Attribute,
}

pub struct Attributes {
    git: Arc<Git>,
    dir: PathBuf,
    generation: AtomicU64,
    state: Mutex<State>,
    closed: AtomicBool,
}

#[derive(Default)]
struct State {
    generation: u64,
    process: Option<Process>,
    known: HashMap<Vec<u8>, PathAttributes>,
}

struct Process {
    child: KeptProcess,
    stdin: Box<dyn AsyncWrite + Send + Unpin>,
    stdout: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
}

impl Attributes {
    pub fn new(git: Arc<Git>, dir: PathBuf) -> Self {
        Self { git, dir, generation: AtomicU64::new(0), state: Mutex::default(), closed: AtomicBool::new(false) }
    }

    /// Ends the process and keeps none from then on.
    pub(crate) async fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let process = self.state.lock().await.process.take();
        if let Some(process) = process {
            end_kept(process.child, process.stdin).await;
        }
    }

    /// After an attributes file or the config changed. Whatever was worked out from them before is out of date.
    pub fn forget(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub async fn of(&self, path: &[u8]) -> GitResult<PathAttributes> {
        let mut state = self.state.lock().await;
        let generation = self.generation();
        if state.generation != generation || state.known.len() > REMEMBERED {
            *state = State { generation, ..State::default() };
        }
        if let Some(known) = state.known.get(path) {
            return Ok(known.clone());
        }
        // Taken out while asking, so a question given up half way ends the process instead of mixing up the next answer.
        let mut process = match state.process.take() {
            Some(process) => process,
            None => self.start().await?,
        };
        let found = process.ask(path).await?;
        if self.closed.load(Ordering::Relaxed) {
            end_kept(process.child, process.stdin).await;
        } else {
            state.process = Some(process);
        }
        state.known.insert(path.to_vec(), found.clone());
        Ok(found)
    }

    async fn start(&self) -> GitResult<Process> {
        let kept = self.git.command(&self.dir).args(["check-attr", "-z", "--stdin"]).args(NAMES).env("GIT_FLUSH", "1").background().keep().await?;
        Ok(Process { child: kept.process, stdin: kept.stdin, stdout: BufReader::new(kept.stdout) })
    }
}

impl Process {
    async fn ask(&mut self, path: &[u8]) -> GitResult<PathAttributes> {
        self.stdin.write_all(&[path, b"\0"].concat()).await?;
        self.stdin.flush().await?;
        let mut found = PathAttributes::default();
        let mut crlf = Attribute::Unspecified;
        for _ in NAMES {
            let (_path, name, value) = (self.field().await?, self.field().await?, self.field().await?);
            let value = Attribute::parse(&value);
            match &name[..] {
                b"text" => found.text = value,
                b"crlf" => crlf = value,
                b"eol" => found.eol = value,
                b"ident" => found.ident = value,
                b"filter" => found.filter = value,
                b"working-tree-encoding" => found.encoding = value,
                b"diff" => found.diff = value,
                _ => {}
            }
        }
        // The name `text` had before it was called that. `crlf=input` was `eol=lf`.
        if found.text == Attribute::Unspecified {
            if crlf.value() == Some("input") {
                found.eol = Attribute::Value("lf".into());
            } else {
                found.text = crlf;
            }
        }
        Ok(found)
    }

    async fn field(&mut self) -> GitResult<Vec<u8>> {
        let mut field = Vec::new();
        if self.stdout.read_until(0, &mut field).await? == 0 || field.pop() != Some(0) {
            return Err(GitError::general("git stopped while reading the attributes"));
        }
        Ok(field)
    }
}
