use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep_until};

use crate::error::{GitError, GitResult, Problem};
use crate::helper::{HelperSession, Signing};
use crate::host::Host;
use crate::process::{self, Group};
use crate::program::Git;
use crate::remote::{RemoteHost, RemoteProcess};

const DEFAULT_LIMIT: usize = 256 * 1024 * 1024;
const STDERR_KEPT: usize = 1024 * 1024;
const READ_CHUNK: usize = 64 * 1024;
/// Background programs git leaves behind can hold its pipes open after it's done.
const PIPES_AFTER_EXIT: Duration = Duration::from_millis(500);

type OnProgress = Box<dyn FnMut(&str) + Send>;
type OnOutput = Box<dyn FnMut(&[u8]) + Send>;

/// Stops runs that may be cut short: talking to a remote and cloning, never a write to the index. Clones share it.
#[derive(Clone)]
pub struct Cancel(Arc<tokio::sync::watch::Sender<bool>>);

impl Default for Cancel {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::watch::channel(false).0))
    }
}

impl Cancel {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    async fn wait(&self) {
        let mut seen = self.0.subscribe();
        let _ = seen.wait_for(|cancelled| *cancelled).await;
    }

    pub(crate) fn stopped() -> GitError {
        GitError::new(Problem::Cancelled, "Stopped")
    }
}

/// One run of git. Dropping the future that runs it stops git and everything it started.
pub struct GitCommand {
    git: Arc<Git>,
    dir: PathBuf,
    config: Vec<(OsString, OsString)>,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    stdin: Option<Vec<u8>>,
    limit: usize,
    progress: Option<OnProgress>,
    streamed: Option<OnOutput>,
    /// The helper session's, when one is attached.
    token: Option<String>,
    signing: Option<Signing>,
}

#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Output {
    pub fn error(&self) -> GitError {
        GitError::from_stderr(&self.stderr, self.status.code())
    }
}

impl GitCommand {
    pub(crate) fn new(git: Arc<Git>, dir: PathBuf) -> Self {
        Self { git, dir, config: Vec::new(), args: Vec::new(), env: Vec::new(), stdin: None, limit: DEFAULT_LIMIT, progress: None, streamed: None, token: None, signing: None }
    }

    pub(crate) fn with_token(mut self, token: &str) -> Self {
        self.token = Some(token.to_string());
        self
    }

    /// Commits and signed tags this run makes are signed.
    pub fn signed_by(mut self, signing: Signing) -> Self {
        self.signing = Some(signing);
        self
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    pub fn args<S: AsRef<OsStr>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.args.extend(args.into_iter().map(|arg| arg.as_ref().to_os_string()));
        self
    }

    /// Passed as `-c name=value`, for this run only.
    pub fn config(mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.config.push((name.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    pub fn env(mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.env.push((name.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    pub fn host(&self) -> &Host {
        self.git.host()
    }

    /// A path on this computer, as the git that runs sees it (inside WSL, its own path).
    pub fn inside(&self, path: &Path) -> OsString {
        self.git.host().inside(path)
    }

    pub fn path_arg(self, path: &Path) -> Self {
        let inside = self.inside(path);
        self.arg(inside)
    }

    pub fn path_env(self, name: impl AsRef<OsStr>, path: &Path) -> Self {
        let inside = self.inside(path);
        self.env(name, inside)
    }

    pub fn stdin(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = Some(bytes);
        self
    }

    /// Stops git with `Problem::TooLarge` once it has printed more than this.
    pub fn limit(mut self, bytes: usize) -> Self {
        self.limit = bytes;
        self
    }

    /// For reads nobody asked for right now. They must never make a git in a terminal wait for a lock.
    pub fn background(self) -> Self {
        self.env("GIT_OPTIONAL_LOCKS", "0")
    }

    /// Each line git prints on stderr, a progress line once per update. Needs `--progress` on the command.
    pub fn on_progress(mut self, progress: impl FnMut(&str) + Send + 'static) -> Self {
        self.progress = Some(Box::new(progress));
        self
    }

    /// Stdout goes here as git prints it, in pieces cut anywhere, and isn't kept or limited.
    pub fn on_output(mut self, output: impl FnMut(&[u8]) + Send + 'static) -> Self {
        self.streamed = Some(Box::new(output));
        self
    }

    /// Questions git has while it runs go to this session.
    pub fn helper(self, session: &HelperSession) -> Self {
        session.attach(self)
    }

    /// Fran's program as git starts it there. On an SSH host that's the helper script Fran keeps there.
    pub(crate) fn helper_program(&self, local: &Path) -> OsString {
        match self.git.host() {
            Host::Ssh(host) => crate::helper::remote_script(&host.0).into(),
            _ => self.inside(local),
        }
    }

    fn git_args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["--no-pager".into(), "-c".into(), "color.ui=false".into()];
        for (name, value) in &self.config {
            let mut pair = name.clone();
            pair.push("=");
            pair.push(value);
            args.push("-c".into());
            args.push(pair);
        }
        args.extend(self.args.iter().cloned());
        args
    }

    fn remote_line(&self) -> Vec<u8> {
        let dir = self.inside(&self.dir).to_string_lossy().into_owned();
        let (unset, mut env) = self.git.env_parts();
        env.extend(self.env.iter().cloned());
        crate::remote::command_line(&dir, &unset, &env, &self.git.path().to_string_lossy(), &self.git_args())
    }

    fn into_command_with(self, prepare: fn(&mut Command)) -> Command {
        let mut command = match self.git.host() {
            Host::Wsl { distro } => {
                let mut command = Command::new("wsl.exe");
                prepare(&mut command);
                command.args(["-d", distro, "--cd"]).arg(self.inside(&self.dir)).args(["--exec"]).arg(self.git.path());
                command
            }
            _ => {
                let mut command = Command::new(self.git.path());
                prepare(&mut command);
                command.current_dir(&self.dir);
                command
            }
        };
        self.git.apply_env(&mut command);
        command.args(self.git_args()).envs(self.env.iter().map(|(name, value)| (name, value)));
        if matches!(self.git.host(), Host::Wsl { .. }) {
            command.env("WSLENV", wslenv(self.git.passed_env().chain(self.env.iter().map(|(name, _)| name.as_os_str()))));
        }
        command
    }

    /// Git kept open on its input, for answers one after another. Its errors aren't read.
    pub(crate) async fn keep(self) -> GitResult<Kept> {
        if let Host::Ssh(host) = self.git.host() {
            let (process, streams) = RemoteProcess::start(host.0.clone(), self.remote_line()).await?;
            tokio::spawn(drain(streams.stderr));
            return Ok(Kept { process: KeptProcess::Remote(process, streams.exit), stdin: streams.stdin, stdout: streams.stdout });
        }
        let mut child = self.into_command_with(process::prepare).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn()?;
        let stdin = Box::new(child.stdin.take().expect("stdin is piped"));
        let stdout = Box::new(child.stdout.take().expect("stdout is piped"));
        Ok(Kept { process: KeptProcess::Local(child), stdin, stdout })
    }

    /// Fails when git does.
    pub async fn run(self) -> GitResult<Output> {
        let output = self.output().await?;
        if output.status.success() { Ok(output) } else { Err(output.error()) }
    }

    /// Like `run`, but stops git and everything it started once `cancel` fires.
    pub async fn run_unless(self, cancel: Option<&Cancel>) -> GitResult<Output> {
        let Some(cancel) = cancel else {
            return self.run().await;
        };
        if cancel.is_cancelled() {
            return Err(Cancel::stopped());
        }
        tokio::select! {
            result = self.run() => result,
            () = cancel.wait() => Err(Cancel::stopped()),
        }
    }

    pub async fn text(self) -> GitResult<String> {
        Ok(String::from_utf8_lossy(&self.run().await?.stdout).into_owned())
    }

    /// Any exit code, for commands whose code is an answer.
    pub async fn output(mut self) -> GitResult<Output> {
        // The run's own session may be attached after the signing, so it's joined only now.
        let mut kept = None;
        if let Some(signing) = self.signing.take() {
            let token = self.token.take();
            let (command, session) = signing.attach(self, token.as_deref())?;
            self = command;
            if self.token.is_none() {
                self.token = token;
            }
            kept = session;
        }
        if let Host::Ssh(host) = self.git.host() {
            let remote = host.0.clone();
            let result = self.output_there(remote).await;
            drop(kept);
            return result;
        }
        let stdin = self.stdin.take();
        let limit = self.limit;
        let progress = self.progress.take();
        let streamed = self.streamed.take();
        let dir = self.dir.clone();
        let mut command = self.into_command_with(process::prepare_for_group);
        command.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| if dir.is_dir() { error.into() } else { GitError::general(format!("{} isn't there anymore", dir.display())) })?;
        let mut group = Group::of(&child)?;

        let writer = stdin.map(|bytes| {
            let mut pipe = child.stdin.take().expect("stdin is piped");
            // A git that stops reading early says why on stderr, so a write error here isn't the interesting one.
            tokio::spawn(async move {
                let _ = pipe.write_all(&bytes).await;
            })
        });
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let result = collect(stdout, stderr, child.wait(), limit, progress, streamed).await;
        if let Some(writer) = writer {
            writer.abort();
        }
        if result.is_ok() {
            group.finished();
        }
        drop(kept);
        result
    }

    /// On an SSH host. Questions go through the helper script there, which finds the token in a file only this user
    /// can read, since a variable would show in the process list.
    async fn output_there(mut self, remote: Arc<dyn RemoteHost>) -> GitResult<Output> {
        let token_file = match self.token.take() {
            Some(token) => Some(crate::helper::RemoteToken::write(&remote, &token).await?),
            None => None,
        };
        if let Some(file) = &token_file {
            self = self.env(git_helper::TOKEN_FILE_ENV, file.path());
        }
        let stdin = self.stdin.take();
        let (limit, progress, streamed) = (self.limit, self.progress.take(), self.streamed.take());
        let (mut process, streams) = RemoteProcess::start(remote, self.remote_line()).await?;
        let mut pipe = streams.stdin;
        let writer = tokio::spawn(async move {
            if let Some(bytes) = stdin {
                let _ = pipe.write_all(&bytes).await;
            }
            let _ = pipe.shutdown().await;
            // Some channels only close their input when the writer goes.
            drop(pipe);
        });
        let exit = streams.exit;
        let wait = async move { Ok(crate::remote::exit_status(exit.await.ok().flatten())) };
        let result = collect(streams.stdout, streams.stderr, wait, limit, progress, streamed).await;
        writer.abort();
        if result.is_ok() {
            process.finished();
        }
        drop(token_file);
        result
    }
}

/// A git process kept open.
pub(crate) struct Kept {
    pub process: KeptProcess,
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
}

pub(crate) enum KeptProcess {
    Local(Child),
    Remote(RemoteProcess, tokio::sync::oneshot::Receiver<Option<u32>>),
}

async fn drain(mut stream: Box<dyn AsyncRead + Send + Unpin>) {
    let mut sink = tokio::io::sink();
    let _ = tokio::io::copy(&mut stream, &mut sink).await;
}

/// `wsl.exe` only passes the variables `WSLENV` names, and passes them back to Windows programs git starts there, like
/// `fran-git`. Values go as they are, so paths in them are already the distribution's.
fn wslenv<'a>(names: impl Iterator<Item = &'a OsStr>) -> OsString {
    let mut value = std::env::var_os("WSLENV").unwrap_or_default();
    for name in names {
        if !value.is_empty() {
            value.push(":");
        }
        value.push(name);
    }
    value
}

async fn collect<O, E, W>(mut stdout: O, mut stderr: E, wait: W, limit: usize, progress: Option<OnProgress>, mut streamed: Option<OnOutput>) -> GitResult<Output>
where
    O: AsyncRead + Unpin,
    E: AsyncRead + Unpin,
    W: Future<Output = std::io::Result<ExitStatus>>,
{
    tokio::pin!(wait);
    let mut out = Vec::new();
    let mut errors = Lines { text: Vec::new(), line: Vec::new(), progress };
    let mut error_chunk = Vec::with_capacity(4096);
    let (mut out_open, mut errors_open) = (true, true);
    let mut exited: Option<(ExitStatus, Instant)> = None;

    while out_open || errors_open || exited.is_none() {
        let give_up = exited.map(|(_, at)| at + PIPES_AFTER_EXIT);
        out.reserve(READ_CHUNK);
        tokio::select! {
            read = stdout.read_buf(&mut out), if out_open => {
                out_open = read? > 0;
                if let Some(streamed) = &mut streamed {
                    streamed(&out);
                    out.clear();
                } else if out.len() > limit {
                    return Err(GitError::new(Problem::TooLarge, "git printed more than Fran reads"));
                }
            }
            read = stderr.read_buf(&mut error_chunk), if errors_open => {
                errors_open = read? > 0;
                errors.push(&error_chunk);
                error_chunk.clear();
            }
            status = &mut wait, if exited.is_none() => exited = Some((status?, Instant::now())),
            _ = sleep_until(give_up.unwrap_or_else(Instant::now)), if give_up.is_some() => break,
        }
    }
    let (status, _) = exited.expect("the loop ends after git does");
    Ok(Output { status, stdout: out, stderr: errors.finish() })
}

/// Splits stderr at line breaks and at the carriage returns progress is drawn with.
struct Lines {
    text: Vec<u8>,
    line: Vec<u8>,
    progress: Option<OnProgress>,
}

impl Lines {
    fn push(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.line.push(*byte);
            if matches!(byte, b'\n' | b'\r') {
                self.end_line();
            }
        }
    }

    fn end_line(&mut self) {
        // Only the last state of a progress line belongs in the error text.
        if self.line.last() != Some(&b'\r') && self.text.len() < STDERR_KEPT {
            self.text.extend_from_slice(&self.line);
        }
        if let Some(progress) = &mut self.progress {
            let line = String::from_utf8_lossy(&self.line);
            if !line.trim().is_empty() {
                progress(line.trim());
            }
        }
        self.line.clear();
    }

    fn finish(mut self) -> String {
        if !self.line.is_empty() {
            self.end_line();
        }
        String::from_utf8_lossy(&self.text).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;
    use std::sync::Mutex;

    #[tokio::test]
    async fn a_large_stdin_and_a_large_stdout_at_once_dont_block_each_other() {
        let repo = TestRepo::new().await;
        let names: Vec<u8> = (0..60_000).flat_map(|number| format!("some/long/enough/path/to/fill/pipes/file-{number}\n").into_bytes()).collect();
        let output = repo.command().args(["check-ignore", "--stdin", "--verbose", "--non-matching"]).stdin(names).output().await.unwrap();
        assert_eq!(output.stdout.iter().filter(|byte| **byte == b'\n').count(), 60_000);
    }

    #[tokio::test]
    async fn output_over_the_limit_stops_git_instead_of_filling_memory() {
        let repo = TestRepo::new().await;
        repo.write("big.txt", &"line\n".repeat(400_000));
        repo.git(&["add", "."]).await;
        let error = repo.command().args(["show", ":big.txt"]).limit(1024).run().await.unwrap_err();
        assert_eq!(error.problem, Problem::TooLarge);
    }

    #[tokio::test]
    async fn dropping_a_run_stops_what_git_started_too() {
        let repo = TestRepo::new().await;
        // The shell git starts writes a file after a second, unless it's stopped with git.
        let command = repo.command().config("alias.slow", "!sleep 1; echo done > finished.txt").arg("slow");
        let stopped = tokio::time::timeout(Duration::from_millis(300), command.run()).await;
        assert!(stopped.is_err());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!repo.dir().join("finished.txt").exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_stopped_while_git_is_starting_leaves_nothing_running() {
        let repo = TestRepo::new().await;
        for number in 0..200 {
            let command = repo.command().config("alias.slow", &format!("!sleep 1; echo done > finished-{number}.txt")).arg("slow");
            let _ = tokio::time::timeout(Duration::from_millis(number % 100), command.run()).await;
        }
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let finished: Vec<_> = std::fs::read_dir(repo.dir()).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("finished-")).collect();
        assert!(finished.is_empty(), "{} runs kept going after being stopped", finished.len());
    }

    #[tokio::test]
    async fn a_background_program_holding_the_pipes_doesnt_hang_the_run() {
        let repo = TestRepo::new().await;
        let started = std::time::Instant::now();
        let output = repo.command().config("alias.leave", "!sleep 5 & echo started").arg("leave").run().await.unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "started");
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[tokio::test]
    async fn progress_arrives_line_by_line_and_errors_keep_only_whole_lines() {
        let repo = TestRepo::new().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let lines = seen.clone();
        let command = repo.command().config("alias.noisy", r"!printf 'Counting: 50%%\rCounting: 100%%\rfatal: it broke\n' >&2; exit 3").arg("noisy");
        let error = command.on_progress(move |line| lines.lock().unwrap().push(line.to_string())).run().await.unwrap_err();
        assert_eq!(*seen.lock().unwrap(), ["Counting: 50%", "Counting: 100%", "fatal: it broke"]);
        assert_eq!(error.message, "fatal: it broke");
    }
}
