//! Fran's end of `fran-git`. Each running git command has a token, and a question with it goes to that command's handler.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use git_helper::{
    Answer, Ask, CREDENTIAL_ROLE, EDITOR_ROLE, ENDPOINT_ENV, FRAME_ERRORS, FRAME_EXIT, FRAME_INPUT, FRAME_OUTPUT, MAX_FRAME, MAX_LINE, Request, SSH_ROLE, TOKEN_ENV, WSL_ENV, frame, from_line, read_frame, to_line,
};
pub use git_helper::{CredentialQuery, SshQuery};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::host::Host;
use crate::remote::RemoteHost;
use crate::run::GitCommand;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Credential {
    pub username: String,
    pub password: Zeroizing<String>,
}

/// Answers for one git command. None declines, and git then fails or goes on without.
#[async_trait]
pub trait HelperHandler: Send + Sync {
    async fn credential(&self, _query: CredentialQuery) -> Option<Credential> {
        None
    }

    /// A passphrase, a password, or yes to an unknown host key.
    async fn password(&self, _prompt: String) -> Option<Zeroizing<String>> {
        None
    }

    /// The text git should use instead of what it put in the file.
    async fn edit(&self, _name: String, _text: String) -> Option<String> {
        None
    }

    /// A command for git's ssh, run by Fran's own connection. `Elsewhere` runs the system's ssh.
    async fn ssh(&self, _query: SshQuery) -> SshAnswer {
        SshAnswer::Elsewhere { through: false }
    }

    /// A plain connection for the system's ssh, when `ssh` answered `Elsewhere` with `through`. Ends with `Exit(0)`.
    async fn connect(&self, _host: String, _port: u16) -> SshAnswer {
        SshAnswer::Failed("Fran doesn't carry connections for this command".to_string())
    }
}

struct NoAnswers;

impl HelperHandler for NoAnswers {}

/// Signs with one key, kept by the app.
#[async_trait]
pub trait Signer: Send + Sync {
    /// An armored SSH signature of `data`.
    async fn sign(&self, namespace: String, data: Vec<u8>) -> Result<String, String>;
}

/// Commits and signed tags made by a run with this are signed by `signer`, as `public_key`. It joins the run's own
/// session when it has one, since a run only has one token.
#[derive(Clone)]
pub struct Signing {
    pub server: Arc<HelperServer>,
    pub public_key: String,
    pub signer: Arc<dyn Signer>,
}

impl Signing {
    /// The session to keep while the run lives, when the run had none of its own.
    pub(crate) fn attach(&self, command: GitCommand, token: Option<&str>) -> io::Result<(GitCommand, Option<HelperSession>)> {
        let (command, kept) = match token {
            Some(token) if self.server.allow_signing(token, self) => (command, None),
            _ => {
                let session = self.server.session(Arc::new(NoAnswers))?;
                self.server.allow_signing(&session.token, self);
                (session.attach(command), Some(session))
            }
        };
        // Git starts this program itself, not through `sh`, so the path goes as it is.
        let program = command.helper_program(&self.server.program);
        let command = command
            .config("gpg.format", "ssh")
            .config("user.signingKey", format!("key::{}", self.public_key))
            .config("gpg.ssh.program", program)
            .config("commit.gpgSign", "true");
        Ok((command, kept))
    }
}

struct Entry {
    handler: Arc<dyn HelperHandler>,
    signing: Option<(String, Arc<dyn Signer>)>,
}

pub enum RemoteOutput {
    Output(Vec<u8>),
    Errors(Vec<u8>),
    Exit(u32),
}

/// A command running on the far side. Shutting `input` down is the end of its input. `output` ends after `Exit`.
pub struct RemoteRun {
    pub input: Box<dyn AsyncWrite + Send + Unpin>,
    pub output: tokio::sync::mpsc::Receiver<RemoteOutput>,
}

pub enum SshAnswer {
    Connected(RemoteRun),
    /// The system's ssh logs in. With `through`, its connection comes back to `connect`.
    Elsewhere { through: bool },
    Failed(String),
}

type Sessions = Arc<Mutex<HashMap<String, Entry>>>;

pub struct HelperServer {
    endpoint: String,
    program: PathBuf,
    sessions: Sessions,
    task: JoinHandle<()>,
    #[cfg(unix)]
    dir: PathBuf,
}

fn random_name(bytes: usize) -> io::Result<String> {
    let mut random = Zeroizing::new(vec![0u8; bytes]);
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(hex::encode(&*random))
}

impl HelperServer {
    /// `program` is `fran-git`. Has to run inside a Tokio runtime.
    pub fn start(program: PathBuf) -> io::Result<Self> {
        let sessions = Sessions::default();

        #[cfg(windows)]
        {
            let endpoint = format!(r"\\.\pipe\fran-git-{}", random_name(16)?);
            let first = imp::listen(&endpoint, true)?;
            let task = tokio::spawn(imp::serve(endpoint.clone(), first, sessions.clone()));
            Ok(Self { endpoint, program, sessions, task })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;

            let dir = std::env::temp_dir().join(format!("fran-git-{}", random_name(8)?));
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            let path = dir.join("s");
            let listener = tokio::net::UnixListener::bind(&path)?;
            let task = tokio::spawn(imp::serve(listener, sessions.clone()));
            Ok(Self { endpoint: path.to_string_lossy().into_owned(), program, sessions, task, dir })
        }
    }

    pub fn session(&self, handler: Arc<dyn HelperHandler>) -> io::Result<HelperSession> {
        let token = random_name(32)?;
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.insert(token.clone(), Entry { handler, signing: None });
        }
        Ok(HelperSession { token, endpoint: self.endpoint.clone(), program: self.program.clone(), sessions: self.sessions.clone(), credentials: false, editor: false, ssh: false, proxy: None })
    }

    /// False when the session isn't this server's or is gone.
    fn allow_signing(&self, token: &str, signing: &Signing) -> bool {
        let Ok(mut sessions) = self.sessions.lock() else {
            return false;
        };
        let Some(entry) = sessions.get_mut(token) else {
            return false;
        };
        entry.signing = Some((signing.public_key.clone(), signing.signer.clone()));
        true
    }
}

impl Drop for HelperServer {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Answers questions for as long as it lives.
pub struct HelperSession {
    token: String,
    endpoint: String,
    program: PathBuf,
    sessions: Sessions,
    credentials: bool,
    editor: bool,
    ssh: bool,
    /// The proxy and the remote address it's for.
    proxy: Option<(Zeroizing<String>, String)>,
}

impl HelperSession {
    /// Git's ssh connections go through the handler's `ssh`.
    pub fn with_ssh(mut self) -> Self {
        self.ssh = true;
        self
    }

    /// Git's http connections go through this proxy, given in the environment so a login in it isn't on the command line.
    /// It's set for `remote` too, since a repository's own `http.<url>.proxy` would win over a plain `http.proxy`.
    pub fn with_proxy(mut self, url: Zeroizing<String>, remote: &str) -> Self {
        self.proxy = Some((url, remote.to_string()));
        self
    }

    /// Fran has the account for this remote, so the user's own credential helpers aren't asked.
    pub fn with_credentials(mut self) -> Self {
        self.credentials = true;
        self
    }

    /// Fran writes commit messages and rebase plans for this command.
    pub fn with_editor(mut self) -> Self {
        self.editor = true;
        self
    }

    /// On an SSH host the script Fran keeps there answers, and git's own ssh and network there are left alone.
    pub(crate) fn attach(&self, command: GitCommand) -> GitCommand {
        let remote = command.host().is_remote();
        let program_path = command.helper_program(&self.program);
        let program = shell_quoted(&program_path);
        let mut command = if remote { command } else { command.env(ENDPOINT_ENV, &self.endpoint).env(TOKEN_ENV, &self.token) };
        command = command.env("GIT_ASKPASS", &program_path).env("SSH_ASKPASS", &program_path).env("SSH_ASKPASS_REQUIRE", "force");
        if let Host::Wsl { distro } = command.host() {
            // `fran-git` runs on Windows and gets the distribution's paths from git.
            let distro = distro.clone();
            command = command.env(WSL_ENV, distro);
        }
        if self.credentials {
            command = command.config("credential.helper", "").config("credential.helper", format!("!{program} {CREDENTIAL_ROLE}")).config("credential.useHttpPath", "true");
        }
        if self.editor {
            let editor = format!("{program} {EDITOR_ROLE}");
            command = command.env("GIT_EDITOR", &editor).env("GIT_SEQUENCE_EDITOR", &editor);
        }
        if self.ssh && !remote {
            command = command.env("GIT_SSH_COMMAND", format!("{program} {SSH_ROLE}")).env("GIT_SSH_VARIANT", "ssh");
        }
        if let Some((proxy, remote)) = self.proxy.as_ref().filter(|_| !remote) {
            command = command
                .env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_0", "http.proxy")
                .env("GIT_CONFIG_VALUE_0", proxy.as_str())
                .env("GIT_CONFIG_KEY_1", format!("http.{remote}.proxy"))
                .env("GIT_CONFIG_VALUE_1", proxy.as_str());
        }
        command.with_token(&self.token)
    }
}

impl Drop for HelperSession {
    fn drop(&mut self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.remove(&self.token);
        }
    }
}

/// Git runs helpers and editors through `sh`, also on Windows.
fn shell_quoted(path: &std::ffi::OsStr) -> String {
    let text = path.to_string_lossy();
    let text = if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() };
    format!("'{}'", text.replace('\'', r"'\''"))
}

async fn answer(handler: Arc<dyn HelperHandler>, signing: Option<(String, Arc<dyn Signer>)>, ask: Ask) -> Answer {
    let answer = match ask {
        Ask::Credential(query) => handler.credential(query).await.map(|credential| Answer::Credential { username: credential.username, password: credential.password }),
        Ask::Password { prompt } => handler.password(prompt).await.map(|value| Answer::Password { value }),
        Ask::Edit { name, text } => handler.edit(name, text).await.map(|text| Answer::Edit { text }),
        // The key git names has to be the one Fran set, so a repository's own config can't pick another vault key.
        Ask::Sign { namespace, public_key, data } => Some(match signing {
            Some((allowed, signer)) if same_key(&allowed, &public_key) => match signer.sign(namespace, data).await {
                Ok(text) => Answer::Signature { text },
                Err(message) => Answer::Failed { message },
            },
            _ => Answer::Failed { message: "Fran only signs with the key of the repository's author profile".to_string() },
        }),
        Ask::Ssh(_) | Ask::Connect { .. } => None,
    };
    answer.unwrap_or(Answer::Decline)
}

/// The type and key, without the comment.
fn same_key(one: &str, other: &str) -> bool {
    let parts = |key: &str| key.split_whitespace().take(2).map(str::to_string).collect::<Vec<_>>();
    parts(one) == parts(other)
}

/// What git runs on an SSH host for prompts, the editor, credentials and signing. It sends the question and the files
/// that go with it to Fran over a port forwarded back, each part as its length on a line and then its bytes, and gets
/// `ok` with the answer, `no`, or `error <why>`. Fran's side is `HelperServer::relay`.
const REMOTE_SCRIPT: &str = r#"#!/bin/sh
port=@PORT@
if [ -z "$FRAN_GIT_TOKEN_FILE" ] || [ ! -r "$FRAN_GIT_TOKEN_FILE" ]; then
  echo "fran-git: this is started by git, from Fran" >&2
  exit 1
fi
item() { printf '%s\n' "$(printf '%s' "$1" | wc -c | tr -d ' ')"; printf '%s' "$1"; }
file() { if [ -f "$1" ]; then printf '%s\n' "$(wc -c < "$1" | tr -d ' ')"; cat "$1"; else printf '0\n'; fi; }
scratch="$(dirname "$0")/q.$$"
trap 'rm -f "$scratch" "$scratch.in" "$scratch.a"' EXIT
if [ "$1" = credential ]; then cat > "$scratch.in"; fi
key= last= previous=
if [ "$1" = -Y ]; then
  for arg; do
    if [ "$previous" = -f ]; then key=$arg; fi
    previous=$arg
    last=$arg
  done
fi
{
  printf 'fran-git 1\n'
  item "$(cat "$FRAN_GIT_TOKEN_FILE")"
  printf '%s\n' "$#"
  for arg; do item "$arg"; done
  case "$1" in
    credential) file "$scratch.in" ;;
    editor) file "$2" ;;
    -Y) file "$key"; file "$last" ;;
  esac
} > "$scratch"
if command -v bash >/dev/null 2>&1; then
  bash -c 'exec 3<>"/dev/tcp/127.0.0.1/$1" && cat "$2" >&3 && cat <&3 > "$3"' fran-git "$port" "$scratch" "$scratch.a"
elif command -v nc >/dev/null 2>&1; then
  nc 127.0.0.1 "$port" < "$scratch" > "$scratch.a"
else
  echo "fran-git: Fran's helper needs bash or nc on this host, and it has neither" >&2
  exit 1
fi
status=$(head -n 1 "$scratch.a" 2>/dev/null)
case "$status" in
  ok)
    case "$1" in
      editor) tail -n +2 "$scratch.a" > "$2" ;;
      -Y) tail -n +2 "$scratch.a" > "$last.sig" ;;
      *) tail -n +2 "$scratch.a" ;;
    esac ;;
  "error "*) printf 'fran-git: %s\n' "${status#error }" >&2; exit 1 ;;
  "") echo "fran-git: Fran couldn't be reached from this host" >&2; exit 1 ;;
  *) exit 1 ;;
esac
"#;

/// Where the script is on the host.
pub fn remote_script(remote: &Arc<dyn RemoteHost>) -> String {
    format!("{}/fran-git", remote.private_dir())
}

/// The script's folder and the port written into it, once per connection.
static SCRIPTS_WRITTEN: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Mutex::default);

async fn prepare_remote(remote: &Arc<dyn RemoteHost>) -> io::Result<()> {
    let port = remote.helper_port().await?;
    let key = format!("{}:{port}", remote.private_dir());
    if SCRIPTS_WRITTEN.lock().map(|written| written.contains(&key)).unwrap_or(false) {
        return Ok(());
    }
    let script = remote_script(remote);
    remote.write(&script, REMOTE_SCRIPT.replace("@PORT@", &port.to_string()).into_bytes()).await?;
    remote.set_mode(&script, 0o700).await?;
    if let Ok(mut written) = SCRIPTS_WRITTEN.lock() {
        written.insert(key);
    }
    Ok(())
}

/// The token of one run on an SSH host, in a file in Fran's private folder there. Removed when dropped.
pub(crate) struct RemoteToken {
    remote: Arc<dyn RemoteHost>,
    path: String,
}

impl RemoteToken {
    pub(crate) async fn write(remote: &Arc<dyn RemoteHost>, token: &str) -> io::Result<Self> {
        prepare_remote(remote).await?;
        let path = format!("{}/t-{}", remote.private_dir(), random_name(12)?);
        remote.write(&path, token.as_bytes().to_vec()).await?;
        remote.set_mode(&path, 0o600).await?;
        Ok(Self { remote: remote.clone(), path })
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

impl Drop for RemoteToken {
    fn drop(&mut self) {
        let (remote, path) = (self.remote.clone(), std::mem::take(&mut self.path));
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = remote.remove_file(&path).await;
            });
        }
    }
}

const MOST_ARGS: usize = 64;

async fn relay_line<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<usize> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        reader.read_exact(&mut byte).await?;
        if byte[0] == b'\n' {
            break;
        }
        if line.len() > 20 {
            return Err(io::Error::other("a length that's too long"));
        }
        line.push(byte[0]);
    }
    std::str::from_utf8(&line).ok().and_then(|text| text.trim().parse().ok()).ok_or_else(|| io::Error::other("not a length"))
}

async fn relay_item<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Vec<u8>> {
    let length = relay_line(reader).await?;
    if length > MAX_LINE {
        return Err(io::Error::other("more than Fran takes"));
    }
    let mut bytes = vec![0u8; length];
    reader.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// The script's question, with the token it came with.
async fn relay_request<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<(String, Vec<String>, Vec<Vec<u8>>)> {
    let mut greeting = vec![0u8; git_helper::RELAY_GREETING.len()];
    reader.read_exact(&mut greeting).await?;
    if greeting != git_helper::RELAY_GREETING {
        return Err(io::Error::other("not Fran's helper"));
    }
    let token = String::from_utf8_lossy(&relay_item(reader).await?).trim().to_string();
    let count = relay_line(reader).await?;
    if count == 0 || count > MOST_ARGS {
        return Err(io::Error::other("no question"));
    }
    let mut args = Vec::with_capacity(count);
    for _ in 0..count {
        args.push(String::from_utf8_lossy(&relay_item(reader).await?).into_owned());
    }
    let files = match args[0].as_str() {
        CREDENTIAL_ROLE | EDITOR_ROLE => 1,
        git_helper::SIGN_FLAG => 2,
        _ => 0,
    };
    let mut contents = Vec::with_capacity(files);
    for _ in 0..files {
        contents.push(relay_item(reader).await?);
    }
    Ok((token, args, contents))
}

/// The script's question as one of `fran-git`'s, None for what needs no answer.
fn relay_ask(args: &[String], mut files: Vec<Vec<u8>>) -> Result<Option<Ask>, String> {
    match args[0].as_str() {
        CREDENTIAL_ROLE => match args.get(1).map(String::as_str) {
            Some("get") => Ok(Some(Ask::Credential(git_helper::parse_credential(&String::from_utf8_lossy(&files[0]))))),
            // Fran keeps its own tokens, so git's store and erase change nothing.
            _ => Ok(None),
        },
        EDITOR_ROLE => {
            let name = args.get(1).and_then(|path| path.rsplit('/').next()).unwrap_or_default().to_string();
            Ok(Some(Ask::Edit { name, text: String::from_utf8_lossy(&files[0]).into_owned() }))
        }
        git_helper::SIGN_FLAG => {
            let (namespace, ..) = git_helper::parse_sign_args(args).ok_or_else(|| "Fran only signs, it doesn't check signatures".to_string())?;
            let data = files.pop().unwrap_or_default();
            let public_key = String::from_utf8_lossy(&files.pop().unwrap_or_default()).trim().to_string();
            Ok(Some(Ask::Sign { namespace, public_key, data }))
        }
        prompt => Ok(Some(Ask::Password { prompt: prompt.to_string() })),
    }
}

fn relay_reply(answer: Answer) -> Zeroizing<Vec<u8>> {
    let ok = |body: &[u8]| Zeroizing::new([b"ok\n", body].concat());
    match answer {
        Answer::Credential { username, password } => match git_helper::credential_reply(&username, &password) {
            Some(text) => ok(text.as_bytes()),
            None => Zeroizing::new(b"no\n".to_vec()),
        },
        Answer::Password { value } => ok(Zeroizing::new(format!("{}\n", value.as_str())).as_bytes()),
        Answer::Edit { text } => ok(text.as_bytes()),
        Answer::Signature { text } => ok(text.as_bytes()),
        Answer::Failed { message } => Zeroizing::new(format!("error {}\n", message.replace(['\n', '\r'], " ")).into_bytes()),
        _ => Zeroizing::new(b"no\n".to_vec()),
    }
}

impl HelperServer {
    /// Answers the helper script on an SSH host, over a connection forwarded back from it.
    pub async fn relay<S: AsyncRead + AsyncWrite + Send + Unpin>(&self, mut stream: S) -> io::Result<()> {
        let (token, args, files) = tokio::time::timeout(REQUEST_TIMEOUT, relay_request(&mut stream)).await.map_err(|_| io::Error::other("the helper took too long to ask"))??;
        let found = self.sessions.lock().ok().and_then(|sessions| sessions.get(&token).map(|entry| (entry.handler.clone(), entry.signing.clone())));
        let reply = match (found, relay_ask(&args, files)) {
            (_, Err(message)) => relay_reply(Answer::Failed { message }),
            (Some(_), Ok(None)) => relay_reply(Answer::Edit { text: String::new() }),
            (Some((handler, signing)), Ok(Some(ask))) => relay_reply(answer(handler, signing, ask).await),
            (None, _) => relay_reply(Answer::Decline),
        };
        stream.write_all(&reply).await?;
        stream.flush().await?;
        stream.shutdown().await
    }
}

async fn talk<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(stream: S, sessions: Sessions) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = Zeroizing::new(Vec::new());
    let mut limited = (&mut stream).take(MAX_LINE as u64);
    tokio::time::timeout(REQUEST_TIMEOUT, limited.read_until(b'\n', &mut line)).await??;
    let request: Request = from_line(&line)?;
    let found = sessions.lock().ok().and_then(|sessions| sessions.get(&request.token).map(|entry| (entry.handler.clone(), entry.signing.clone())));
    let decided = async move {
        let streamed = |answer: SshAnswer| match answer {
            SshAnswer::Connected(run) => Err(run),
            SshAnswer::Elsewhere { through } => Ok(Answer::SshElsewhere { through }),
            SshAnswer::Failed(message) => Ok(Answer::Failed { message }),
        };
        match (found, request.ask) {
            (Some((handler, _)), Ask::Ssh(query)) => streamed(handler.ssh(query).await),
            (Some((handler, _)), Ask::Connect { host, port }) => streamed(handler.connect(host, port).await),
            (Some((handler, signing)), ask) => Ok(answer(handler, signing, ask).await),
            (None, _) => Ok(Answer::Decline),
        }
    };
    // A question still open when git is stopped, or a login waiting on one, would otherwise wait forever.
    let decided = tokio::select! {
        decided = decided => decided,
        () = peer_gone(&mut stream) => return Ok(()),
    };
    match decided {
        Err(run) => {
            stream.get_mut().write_all(&to_line(&Answer::Ssh)?).await?;
            stream.get_mut().flush().await?;
            pump(stream, run).await
        }
        Ok(reply) => {
            stream.get_mut().write_all(&to_line(&reply)?).await?;
            stream.get_mut().flush().await
        }
    }
}

/// `fran-git` sends nothing after its question until it has the answer, so a read only ends when it's gone.
async fn peer_gone<R: AsyncRead + Unpin>(stream: &mut R) {
    let mut byte = [0u8; 1];
    while let Ok(read) = stream.read(&mut byte).await {
        if read == 0 {
            return;
        }
    }
}

/// Passes git's input to the remote command and its output back, until the command exits. Input is read in a task of
/// its own, since a frame read that's dropped half way (as in a `select!`) loses the bytes it already took.
async fn pump<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(stream: BufReader<S>, run: RemoteRun) -> io::Result<()> {
    let RemoteRun { mut input, mut output } = run;
    let (mut from_git, mut to_git) = tokio::io::split(stream);
    let forwarding = tokio::spawn(async move {
        loop {
            match read_frame(&mut from_git).await {
                Ok(Some((FRAME_INPUT, bytes))) if !bytes.is_empty() => {
                    if input.write_all(&bytes).await.is_err() || input.flush().await.is_err() {
                        break;
                    }
                }
                Ok(Some((FRAME_INPUT, _)) | None) | Err(_) => break,
                Ok(Some(_)) => {}
            }
        }
        let _ = input.shutdown().await;
    });
    let sent = async {
        loop {
            let (kind, bytes) = match output.recv().await {
                Some(RemoteOutput::Output(bytes)) => (FRAME_OUTPUT, bytes),
                Some(RemoteOutput::Errors(bytes)) => (FRAME_ERRORS, bytes),
                Some(RemoteOutput::Exit(code)) => (FRAME_EXIT, code.to_be_bytes().to_vec()),
                None => (FRAME_EXIT, 255u32.to_be_bytes().to_vec()),
            };
            for piece in bytes.chunks(MAX_FRAME).chain(bytes.is_empty().then_some(&[][..])) {
                to_git.write_all(&frame(kind, piece)).await?;
            }
            to_git.flush().await?;
            if kind == FRAME_EXIT {
                return Ok(());
            }
        }
    }
    .await;
    forwarding.abort();
    sent
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::time::Duration;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    use super::{Sessions, talk};

    pub fn listen(endpoint: &str, first: bool) -> io::Result<NamedPipeServer> {
        // The default security only lets this user, administrators and the system write to it.
        ServerOptions::new().first_pipe_instance(first).reject_remote_clients(true).create(endpoint)
    }

    pub async fn serve(endpoint: String, mut waiting: NamedPipeServer, sessions: Sessions) {
        loop {
            if waiting.connect().await.is_err() {
                let _ = waiting.disconnect();
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            let next = loop {
                match listen(&endpoint, false) {
                    Ok(next) => break next,
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            };
            let connected = std::mem::replace(&mut waiting, next);
            tokio::spawn(talk(connected, sessions.clone()));
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::time::Duration;

    use tokio::net::UnixListener;

    use super::{Sessions, talk};

    pub async fn serve(listener: UnixListener, sessions: Sessions) {
        let me = unsafe { libc::geteuid() };
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            if stream.peer_cred().is_ok_and(|peer| peer.uid() == me) {
                tokio::spawn(talk(stream, sessions.clone()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    struct Handler;

    #[async_trait]
    impl HelperHandler for Handler {
        async fn credential(&self, query: CredentialQuery) -> Option<Credential> {
            (query.host == "git.example.com").then(|| Credential { username: "me".into(), password: Zeroizing::new("token with spaces".to_string()) })
        }

        async fn password(&self, prompt: String) -> Option<Zeroizing<String>> {
            prompt.contains("id_ed25519").then(|| Zeroizing::new("passphrase".to_string()))
        }

        async fn edit(&self, name: String, text: String) -> Option<String> {
            (name == "git-rebase-todo").then(|| text.replace("pick", "drop"))
        }
    }

    fn server() -> HelperServer {
        HelperServer::start(crate::testing::helper_program()).unwrap()
    }

    async fn fill(repo: &TestRepo, session: &HelperSession, host: &str) -> crate::run::Output {
        let request = format!("protocol=https\nhost={host}\n\n").into_bytes();
        repo.command().args(["credential", "fill"]).stdin(request).helper(session).output().await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn git_gets_the_accounts_token_and_only_for_its_host() {
        let repo = TestRepo::new().await;
        let server = server();
        let session = server.session(Arc::new(Handler)).unwrap().with_credentials();
        let filled = fill(&repo, &session, "git.example.com").await;
        let text = String::from_utf8_lossy(&filled.stdout).into_owned();
        assert!(text.contains("username=me\n") && text.contains("password=token with spaces\n"), "{text} {}", filled.stderr);

        let refused = fill(&repo, &session, "git.example.com.evil.net").await;
        assert!(!refused.status.success());
        assert!(!String::from_utf8_lossy(&refused.stdout).contains("token"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_users_own_helpers_are_left_alone_without_an_account() {
        let repo = TestRepo::new().await;
        repo.git(&["config", "credential.helper", "!f() { echo username=theirs; echo password=own; }; f"]).await;
        let server = server();
        let without = server.session(Arc::new(Handler)).unwrap();
        assert!(String::from_utf8_lossy(&fill(&repo, &without, "git.example.com").await.stdout).contains("username=theirs"));
        let with = server.session(Arc::new(Handler)).unwrap().with_credentials();
        assert!(String::from_utf8_lossy(&fill(&repo, &with, "git.example.com").await.stdout).contains("username=me"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_token_stops_working_with_its_command() {
        let repo = TestRepo::new().await;
        let server = server();
        let session = server.session(Arc::new(Handler)).unwrap().with_credentials();
        server.sessions.lock().unwrap().clear();
        let refused = fill(&repo, &session, "git.example.com").await;
        assert!(!refused.status.success() && !String::from_utf8_lossy(&refused.stdout).contains("token"));
    }

    /// Runs the remote side of git's ssh on this computer, against `served`, whatever path git asks for.
    struct LocalSsh {
        served: PathBuf,
        asked: Mutex<Vec<SshQuery>>,
    }

    #[async_trait]
    impl HelperHandler for LocalSsh {
        async fn ssh(&self, query: SshQuery) -> SshAnswer {
            self.asked.lock().unwrap().push(query.clone());
            if query.host != "git.example.com" {
                return SshAnswer::Failed("not this host".into());
            }
            let Some(service) = query.command.split_whitespace().next().and_then(|program| program.strip_prefix("git-")) else {
                return SshAnswer::Failed("not a git command".into());
            };
            let mut command = tokio::process::Command::new("git");
            command.arg(service).arg(&self.served).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
            if let Some(protocol) = &query.protocol {
                command.env("GIT_PROTOCOL", protocol);
            }
            let mut child = command.spawn().unwrap();
            let (sender, output) = tokio::sync::mpsc::channel(16);
            let (mut stdout, mut stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
            let errors = sender.clone();
            tokio::spawn(async move {
                let mut text = Vec::new();
                let _ = stderr.read_to_end(&mut text).await;
                let _ = errors.send(RemoteOutput::Errors(text)).await;
            });
            let input = Box::new(child.stdin.take().unwrap());
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 8192];
                while let Ok(read) = stdout.read(&mut buffer).await {
                    if read == 0 || sender.send(RemoteOutput::Output(buffer[..read].to_vec())).await.is_err() {
                        break;
                    }
                }
                let code = child.wait().await.ok().and_then(|status| status.code()).unwrap_or(255);
                let _ = sender.send(RemoteOutput::Exit(code as u32)).await;
            });
            SshAnswer::Connected(RemoteRun { input, output })
        }
    }

    /// Waits for an answer that never comes, like a login whose question nobody answers.
    struct NeverAnswers {
        dropped: Arc<std::sync::atomic::AtomicBool>,
    }

    struct SetOnDrop(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl HelperHandler for NeverAnswers {
        async fn ssh(&self, _query: SshQuery) -> SshAnswer {
            let _waiting = SetOnDrop(self.dropped.clone());
            std::future::pending().await
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_git_stops_frans_side_of_a_question_too() {
        let repo = TestRepo::new().await;
        let server = server();
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let session = server.session(Arc::new(NeverAnswers { dropped: dropped.clone() })).unwrap().with_ssh();
        let asked = repo.command().args(["ls-remote", "ssh://git.example.com/app.git"]).helper(&session).output();
        assert!(tokio::time::timeout(Duration::from_secs(3), asked).await.is_err(), "git can't finish while the answer is waiting");
        let gave_up = async {
            while !dropped.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        assert!(tokio::time::timeout(Duration::from_secs(5), gave_up).await.is_ok(), "Fran kept waiting after git and fran-git were gone");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_clone_over_ssh_goes_through_frans_connection() {
        let served = TestRepo::new().await;
        served.write("file.txt", "served");
        served.commit_all("first").await;
        let repo = TestRepo::new().await;
        let server = server();
        let handler = Arc::new(LocalSsh { served: served.dir().to_path_buf(), asked: Mutex::new(Vec::new()) });
        let session = server.session(handler.clone()).unwrap().with_ssh();
        let into = repo.folder().join("clone");
        let output = repo.command().args(["clone", "--quiet", "ssh://me@git.example.com:2222/team/app.git"]).arg(&into).helper(&session).output().await.unwrap();
        assert!(output.status.success(), "{}", output.stderr);
        assert_eq!(std::fs::read_to_string(into.join("file.txt")).unwrap(), "served");
        let asked = handler.asked.lock().unwrap()[0].clone();
        assert_eq!((asked.user.as_deref(), asked.port, asked.command.as_str()), (Some("me"), Some(2222), "git-upload-pack '/team/app.git'"));
        assert_eq!(asked.protocol.as_deref(), Some("version=2"));

        let refused = repo.command().args(["ls-remote", "ssh://elsewhere.example.com/app.git"]).helper(&session).output().await.unwrap();
        assert!(!refused.status.success() && refused.stderr.contains("not this host"), "{}", refused.stderr);
    }

    struct TestSigner {
        asked: Mutex<Vec<(String, Vec<u8>)>>,
    }

    const SIGNATURE: &str = "-----BEGIN SSH SIGNATURE-----\nU1NIU0lHAAAAAQ==\n-----END SSH SIGNATURE-----\n";
    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOmIdkBRMAQsA6dS0dnTtq1Xn0FW8YQWzS8cTxXmIk9N laptop";

    #[async_trait]
    impl Signer for TestSigner {
        async fn sign(&self, namespace: String, data: Vec<u8>) -> Result<String, String> {
            self.asked.lock().unwrap().push((namespace, data));
            Ok(SIGNATURE.to_string())
        }
    }

    fn signing(server: &Arc<HelperServer>) -> (Signing, Arc<TestSigner>) {
        let signer = Arc::new(TestSigner { asked: Mutex::new(Vec::new()) });
        (Signing { server: server.clone(), public_key: KEY.to_string(), signer: signer.clone() }, signer)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_is_signed_through_fran() {
        let repo = TestRepo::new().await;
        repo.write("first.txt", "unsigned");
        repo.commit_all("unsigned").await;
        repo.write("file.txt", "signed");
        repo.git(&["add", "file.txt"]).await;
        let server = Arc::new(server());
        let (signing, signer) = signing(&server);
        repo.command().args(["commit", "--quiet", "--message", "signed"]).signed_by(signing).run().await.unwrap();
        let commit = repo.git(&["cat-file", "commit", "HEAD"]).await;
        assert!(commit.contains("gpgsig -----BEGIN SSH SIGNATURE-----"), "{commit}");
        let (namespace, data) = signer.asked.lock().unwrap()[0].clone();
        assert_eq!(namespace, "git");
        assert!(String::from_utf8_lossy(&data).starts_with("tree ") && String::from_utf8_lossy(&data).ends_with("signed\n"));

        let checkout = crate::Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let head = repo.git(&["rev-parse", "HEAD"]).await;
        let read = checkout.commit_signature(head.trim()).await.unwrap().unwrap();
        assert_eq!(read.armored, SIGNATURE);
        assert_eq!(read.payload, data, "what git signed");
        let parent = repo.git(&["rev-parse", "HEAD~1"]).await;
        assert!(checkout.commit_signature(parent.trim()).await.unwrap().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_rebase_with_frans_editor_is_signed_too() {
        let repo = TestRepo::new().await;
        for number in 0..3 {
            repo.write("file.txt", &number.to_string());
            repo.commit_all(&format!("commit {number}")).await;
        }
        let server = Arc::new(server());
        let (signing, signer) = signing(&server);
        let session = server.session(Arc::new(KeepsPlan)).unwrap().with_editor();
        repo.command().signed_by(signing).args(["rebase", "--interactive", "--force-rebase", "HEAD~2"]).helper(&session).run().await.unwrap();
        assert_eq!(signer.asked.lock().unwrap().len(), 2);
        assert!(repo.git(&["cat-file", "commit", "HEAD~1"]).await.contains("gpgsig "));
    }

    struct KeepsPlan;

    #[async_trait]
    impl HelperHandler for KeepsPlan {
        async fn edit(&self, _name: String, text: String) -> Option<String> {
            Some(text)
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_rebase_plan_goes_through_fran() {
        let repo = TestRepo::new().await;
        for number in 0..3 {
            repo.write("file.txt", &number.to_string());
            repo.commit_all(&format!("commit {number}")).await;
        }
        let server = server();
        let session = server.session(Arc::new(Handler)).unwrap().with_editor();
        repo.command().args(["rebase", "--interactive", "HEAD~2"]).helper(&session).run().await.unwrap();
        assert_eq!(repo.git(&["log", "--format=%s"]).await.trim(), "commit 0");
    }
}
