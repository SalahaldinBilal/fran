//! A computer reached over SSH that holds repositories. The app gives the engine its processes and files, and the
//! engine names its folders `fran-ssh://<id>/<path>`, so a path says where it is.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::sync::oneshot;

pub const SCHEME: &str = "fran-ssh:";
const PID_WAIT: Duration = Duration::from_secs(30);
/// Git on the far side gets this long after a polite stop before it's killed.
const STOP_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    File,
    Dir,
    Link,
    Other,
}

#[derive(Debug, Clone)]
pub struct Metadata {
    pub kind: FileKind,
    pub len: u64,
    pub modified: Option<SystemTime>,
    /// Permission bits, where the system has them.
    pub mode: Option<u32>,
}

impl Metadata {
    pub fn is_dir(&self) -> bool {
        self.kind == FileKind::Dir
    }

    pub fn is_file(&self) -> bool {
        self.kind == FileKind::File
    }

    pub fn is_symlink(&self) -> bool {
        self.kind == FileKind::Link
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn modified(&self) -> io::Result<SystemTime> {
        self.modified.ok_or_else(|| io::Error::other("the time it changed isn't known"))
    }
}

/// A command running on the host. Dropping it closes its channel.
pub struct RemoteChild {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub stderr: Box<dyn AsyncRead + Send + Unpin>,
    /// The exit code, None when it ended without one (a signal, a dropped connection).
    pub exit: oneshot::Receiver<Option<u32>>,
    /// Held until the command is done.
    pub keep: Box<dyn Send>,
}

/// Paths are the host's own, absolute, with `/` between the parts. Errors for a missing file have the kind `NotFound`.
#[async_trait]
pub trait RemoteHost: Send + Sync {
    /// The saved host's id, the `<id>` in `fran-ssh://<id>/<path>`.
    fn id(&self) -> &str;

    /// For messages, like the saved host's name.
    fn label(&self) -> &str;

    /// Runs a command line with `sh` there.
    async fn exec(&self, command: Vec<u8>) -> io::Result<RemoteChild>;

    /// Fails with `FileTooLarge` past `limit` bytes.
    async fn read(&self, path: &str, limit: u64) -> io::Result<Vec<u8>>;
    async fn write(&self, path: &str, bytes: Vec<u8>) -> io::Result<()>;
    async fn metadata(&self, path: &str, follow_links: bool) -> io::Result<Metadata>;
    async fn read_link(&self, path: &str) -> io::Result<String>;
    /// Names and kinds, without `.` and `..`.
    async fn read_dir(&self, path: &str) -> io::Result<Vec<(String, FileKind)>>;
    async fn create_dir(&self, path: &str) -> io::Result<()>;
    async fn remove_file(&self, path: &str) -> io::Result<()>;
    async fn remove_dir(&self, path: &str) -> io::Result<()>;
    async fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    async fn symlink(&self, points_to: &str, link: &str) -> io::Result<()>;
    async fn set_mode(&self, path: &str, mode: u32) -> io::Result<()>;
    async fn canonicalize(&self, path: &str) -> io::Result<String>;

    /// A folder only this user can open, for Fran's own files there while it's connected. It exists before any other
    /// call returns.
    fn private_dir(&self) -> String;

    /// A port on the host's 127.0.0.1 that comes back to Fran's helper, set up on first use.
    async fn helper_port(&self) -> io::Result<u16>;
}

/// Compared and hashed by id, which names the host.
#[derive(Clone)]
pub struct RemoteRef(pub Arc<dyn RemoteHost>);

impl fmt::Debug for RemoteRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RemoteRef({})", self.0.id())
    }
}

impl PartialEq for RemoteRef {
    fn eq(&self, other: &Self) -> bool {
        self.0.id() == other.0.id()
    }
}

impl Eq for RemoteRef {}

impl std::hash::Hash for RemoteRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.id().hash(state);
    }
}

static HOSTS: LazyLock<Mutex<HashMap<String, Weak<dyn RemoteHost>>>> = LazyLock::new(Mutex::default);

/// Paths under this host go to it from now on, for as long as something holds it.
pub fn register(remote: &Arc<dyn RemoteHost>) {
    if let Ok(mut hosts) = HOSTS.lock() {
        hosts.retain(|_, host| host.strong_count() > 0);
        hosts.insert(remote.id().to_string(), Arc::downgrade(remote));
    }
}

pub fn registered(id: &str) -> Option<Arc<dyn RemoteHost>> {
    HOSTS.lock().ok()?.get(id)?.upgrade()
}

/// The host's id and its own path, for a path under `fran-ssh://`.
pub fn split(path: &Path) -> Option<(String, String)> {
    let text = path.to_string_lossy().replace('\\', "/");
    let rest = text.strip_prefix(SCHEME)?.trim_start_matches('/');
    let (id, inside) = rest.split_once('/').unwrap_or((rest, ""));
    if id.is_empty() {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in inside.split('/').filter(|part| !part.is_empty() && *part != ".") {
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    Some((id.to_string(), format!("/{}", parts.join("/"))))
}

pub fn is_remote(path: &Path) -> bool {
    path.to_string_lossy().starts_with(SCHEME)
}

/// The host and its own path, when it's registered.
pub fn find(path: &Path) -> Option<(Arc<dyn RemoteHost>, String)> {
    let (id, inside) = split(path)?;
    Some((registered(&id)?, inside))
}

/// `fran-ssh://<id>/<path>` for a path on the host.
pub fn path_on(id: &str, inside: &str) -> PathBuf {
    PathBuf::from(format!("{SCHEME}//{id}/{}", inside.trim_start_matches('/')))
}

/// Quoted for `sh`.
pub fn quoted(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.push(b'\'');
    for byte in bytes {
        if *byte == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(*byte);
        }
    }
    out.push(b'\'');
    out
}

#[cfg(unix)]
pub fn os_bytes(text: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    text.as_bytes().to_vec()
}

#[cfg(not(unix))]
pub fn os_bytes(text: &std::ffi::OsStr) -> Vec<u8> {
    text.to_string_lossy().into_owned().into_bytes()
}

/// What runs there: in `dir`, without the variables in `unset`, with `env`, then the program. The shell prints its
/// process id first, so the run can be stopped, then becomes the program. The user's own shell may not be `sh`, so
/// the whole line goes to `sh -c`.
pub fn command_line(dir: &str, unset: &[OsString], env: &[(OsString, OsString)], program: &str, args: &[OsString]) -> Vec<u8> {
    let mut script = b"printf '%s\\n' \"$$\" >&2; cd -- ".to_vec();
    script.extend(quoted(dir.as_bytes()));
    script.extend_from_slice(b" || exit 128; ");
    if !unset.is_empty() {
        script.extend_from_slice(b"unset");
        for name in unset {
            script.push(b' ');
            script.extend(os_bytes(name));
        }
        script.extend_from_slice(b"; ");
    }
    script.extend_from_slice(b"exec env");
    for (name, value) in env {
        let mut pair = os_bytes(name);
        pair.push(b'=');
        pair.extend(os_bytes(value));
        script.push(b' ');
        script.extend(quoted(&pair));
    }
    script.push(b' ');
    script.extend(quoted(program.as_bytes()));
    for arg in args {
        script.push(b' ');
        script.extend(quoted(&os_bytes(arg)));
    }
    let mut line = b"sh -c ".to_vec();
    line.extend(quoted(&script));
    line
}

/// A command on the host started with `command_line`. Dropping it before `finished` stops it and what it started.
pub struct RemoteProcess {
    remote: Arc<dyn RemoteHost>,
    pid: u32,
    finished: bool,
    _keep: Box<dyn Send>,
}

pub struct RemoteStreams {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub stderr: Box<dyn AsyncRead + Send + Unpin>,
    pub exit: oneshot::Receiver<Option<u32>>,
}

impl RemoteProcess {
    pub async fn start(remote: Arc<dyn RemoteHost>, line: Vec<u8>) -> io::Result<(Self, RemoteStreams)> {
        let child = remote.exec(line).await?;
        let mut stderr = BufReader::new(child.stderr);
        let mut first = Vec::new();
        tokio::time::timeout(PID_WAIT, stderr.read_until(b'\n', &mut first)).await.map_err(|_| io::Error::other(format!("{} didn't start the command", remote.label())))??;
        let pid = String::from_utf8_lossy(&first).trim().parse().map_err(|_| io::Error::other(format!("{} didn't run the command: {}", remote.label(), String::from_utf8_lossy(&first).trim())))?;
        let streams = RemoteStreams { stdin: child.stdin, stdout: child.stdout, stderr: Box::new(stderr), exit: child.exit };
        Ok((Self { remote, pid, finished: false, _keep: child.keep }, streams))
    }

    pub fn finished(&mut self) {
        self.finished = true;
    }

    /// Stops the command and everything it started, gently first so git can remove its lock files.
    pub fn stop(&mut self) {
        if std::mem::replace(&mut self.finished, true) {
            return;
        }
        let (remote, pid) = (self.remote.clone(), self.pid);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(async move {
            let signal = |name: &str| format!("kill -{name} -- -{pid} 2>/dev/null || kill -{name} {pid} 2>/dev/null").into_bytes();
            let _ = run_quietly(&remote, signal("TERM")).await;
            tokio::time::sleep(STOP_GRACE).await;
            let _ = run_quietly(&remote, signal("KILL")).await;
        });
    }
}

impl Drop for RemoteProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run_quietly(remote: &Arc<dyn RemoteHost>, line: Vec<u8>) -> io::Result<()> {
    let child = remote.exec(line).await?;
    let _ = child.exit.await;
    Ok(())
}

/// The exit status a code stands for, as the local process API has it.
pub fn exit_status(code: Option<u32>) -> std::process::ExitStatus {
    let code = code.unwrap_or(255);
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(((code & 0xff) << 8) as i32)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for an SSH host: commands run in `sh`, inside the default WSL distribution on Windows, and files are
    /// that system's own, read through the share on Windows.
    mod stand_in {
        use std::path::PathBuf;
        use std::process::Stdio;

        use super::*;

        pub struct StandIn {
            pub id: String,
            #[cfg(windows)]
            pub distro: String,
            pub private: String,
        }

        impl StandIn {
            /// None on Windows without a WSL distribution that has git.
            pub fn new(name: &str) -> Option<Self> {
                #[cfg(windows)]
                {
                    let output = std::process::Command::new("wsl.exe").args(["-e", "sh", "-c", "command -v git >/dev/null && echo \"$WSL_DISTRO_NAME\""]).output().ok()?;
                    let distro = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !output.status.success() || distro.is_empty() {
                        return None;
                    }
                    let stand_in = Self { id: name.to_string(), distro, private: format!("/tmp/fran-stand-in-{}-{name}", std::process::id()) };
                    std::fs::create_dir_all(stand_in.here(&stand_in.private)).ok()?;
                    Some(stand_in)
                }
                #[cfg(not(windows))]
                {
                    let stand_in = Self { id: name.to_string(), private: format!("/tmp/fran-stand-in-{}-{name}", std::process::id()) };
                    std::fs::create_dir_all(&stand_in.private).ok()?;
                    Some(stand_in)
                }
            }

            /// The host's path as this computer opens it.
            pub fn here(&self, inside: &str) -> PathBuf {
                #[cfg(windows)]
                return PathBuf::from(format!(r"\\wsl.localhost\{}{}", self.distro, inside.replace('/', "\\")));
                #[cfg(not(windows))]
                return PathBuf::from(inside);
            }

            pub fn shell(&self, script: &str) -> std::process::Output {
                let mut command = self.command(script.as_bytes());
                command.stdin(Stdio::null());
                command.output().unwrap()
            }

            fn command(&self, line: &[u8]) -> std::process::Command {
                let line = String::from_utf8_lossy(line).into_owned();
                #[cfg(windows)]
                {
                    let mut command = std::process::Command::new("wsl.exe");
                    command.args(["-d", &self.distro, "-e", "sh", "-c", &line]);
                    command
                }
                #[cfg(not(windows))]
                {
                    let mut command = std::process::Command::new("sh");
                    command.args(["-c", &line]);
                    command
                }
            }
        }

        impl Drop for StandIn {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(self.here(&self.private));
            }
        }

        fn kind_of(found: &std::fs::Metadata) -> FileKind {
            if found.is_symlink() {
                FileKind::Link
            } else if found.is_dir() {
                FileKind::Dir
            } else if found.is_file() {
                FileKind::File
            } else {
                FileKind::Other
            }
        }

        #[async_trait]
        impl RemoteHost for StandIn {
            fn id(&self) -> &str {
                &self.id
            }

            fn label(&self) -> &str {
                "the test host"
            }

            async fn exec(&self, line: Vec<u8>) -> io::Result<RemoteChild> {
                let mut command = tokio::process::Command::from(self.command(&line));
                let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn()?;
                let stdin = Box::new(child.stdin.take().unwrap());
                let stdout = Box::new(child.stdout.take().unwrap());
                let stderr = Box::new(child.stderr.take().unwrap());
                let (exited, exit) = oneshot::channel();
                tokio::spawn(async move {
                    let code = child.wait().await.ok().and_then(|status| status.code()).map(|code| code as u32);
                    let _ = exited.send(code);
                });
                Ok(RemoteChild { stdin, stdout, stderr, exit, keep: Box::new(()) })
            }

            async fn read(&self, path: &str, limit: u64) -> io::Result<Vec<u8>> {
                let file = self.here(path);
                if std::fs::metadata(&file)?.len() > limit {
                    return Err(io::Error::new(io::ErrorKind::FileTooLarge, "too large"));
                }
                std::fs::read(file)
            }

            async fn write(&self, path: &str, bytes: Vec<u8>) -> io::Result<()> {
                std::fs::write(self.here(path), bytes)
            }

            async fn metadata(&self, path: &str, follow_links: bool) -> io::Result<Metadata> {
                let file = self.here(path);
                let found = if follow_links { std::fs::metadata(file)? } else { std::fs::symlink_metadata(file)? };
                Ok(Metadata { kind: kind_of(&found), len: found.len(), modified: found.modified().ok(), mode: None })
            }

            async fn read_link(&self, path: &str) -> io::Result<String> {
                Ok(std::fs::read_link(self.here(path))?.to_string_lossy().replace('\\', "/"))
            }

            async fn read_dir(&self, path: &str) -> io::Result<Vec<(String, FileKind)>> {
                let mut found = Vec::new();
                for entry in std::fs::read_dir(self.here(path))? {
                    let entry = entry?;
                    found.push((entry.file_name().to_string_lossy().into_owned(), kind_of(&std::fs::symlink_metadata(entry.path())?)));
                }
                Ok(found)
            }

            async fn create_dir(&self, path: &str) -> io::Result<()> {
                std::fs::create_dir(self.here(path))
            }

            async fn remove_file(&self, path: &str) -> io::Result<()> {
                std::fs::remove_file(self.here(path))
            }

            async fn remove_dir(&self, path: &str) -> io::Result<()> {
                std::fs::remove_dir(self.here(path))
            }

            async fn rename(&self, from: &str, to: &str) -> io::Result<()> {
                std::fs::rename(self.here(from), self.here(to))
            }

            async fn symlink(&self, points_to: &str, link: &str) -> io::Result<()> {
                let made = self.shell(&format!("ln -s -- {} {}", String::from_utf8_lossy(&quoted(points_to.as_bytes())), String::from_utf8_lossy(&quoted(link.as_bytes()))));
                if made.status.success() { Ok(()) } else { Err(io::Error::other("ln failed")) }
            }

            async fn set_mode(&self, path: &str, mode: u32) -> io::Result<()> {
                let made = self.shell(&format!("chmod {mode:o} {}", String::from_utf8_lossy(&quoted(path.as_bytes()))));
                if made.status.success() { Ok(()) } else { Err(io::Error::other("chmod failed")) }
            }

            async fn canonicalize(&self, path: &str) -> io::Result<String> {
                let found = self.shell(&format!("realpath -- {}", String::from_utf8_lossy(&quoted(path.as_bytes()))));
                if !found.status.success() {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "no such file"));
                }
                Ok(String::from_utf8_lossy(&found.stdout).trim().to_string())
            }

            fn private_dir(&self) -> String {
                self.private.clone()
            }

            async fn helper_port(&self) -> io::Result<u16> {
                Err(io::Error::other("the stand-in has no helper"))
            }
        }
    }

    mod on_a_host {
        use std::time::Duration;

        use super::stand_in::StandIn;
        use super::*;
        use crate::commit::{CommitOptions, Picked};
        use crate::conflicts::Choice;
        use crate::discarded::Discarded;
        use crate::{Checkout, Git};

        fn text(stand_in: &StandIn, inside: &str) -> String {
            std::fs::read_to_string(stand_in.here(inside)).unwrap_or_default()
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_repository_on_a_host_works_through_its_processes_and_files() {
            let Some(stand_in) = StandIn::new("host-test") else {
                eprintln!("skipped: no WSL distribution with git");
                return;
            };
            let dir = format!("{}/repo", stand_in.private);
            let made = stand_in.shell(&format!(
                "mkdir -p '{dir}' && cd '{dir}' && git init -q -b main && git config user.name Test && git config user.email t@example.com && git config commit.gpgSign false && printf 'one\\ntwo\\n' > a.txt && git add a.txt && git commit -qm first"
            ));
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            let stand_in = Arc::new(stand_in);
            let host: Arc<dyn RemoteHost> = stand_in.clone();

            let git = Git::on_ssh(host.clone()).await.unwrap();
            let folder = path_on("host-test", &dir);
            let checkout = Checkout::open(git.clone(), &folder).await.unwrap();
            assert_eq!(checkout.root(), folder, "the host's path, named for Fran");
            assert_eq!(checkout.git_dir(), folder.join(".git").as_path());

            // Edits made on the host, seen by git there, and read back through the file layer.
            crate::fs::write(folder.join("a.txt"), "one\nTWO\n").unwrap();
            crate::fs::write(folder.join("b.txt"), "new\n").unwrap();
            let snapshot = checkout.refresh().await.unwrap();
            assert!(snapshot.find(b"a.txt").is_some() && snapshot.find(b"b.txt").is_some());
            let side = checkout.side_bytes(b"a.txt", crate::diff::sides::Side::Worktree, 1024).await.unwrap();
            assert_eq!(side, b"one\nTWO\n");
            let (_, committed) = checkout.reads().object(b"HEAD:a.txt", 1024).await.unwrap().unwrap();
            assert_eq!(committed, b"one\ntwo\n", "through a cat-file kept open on the host");

            // A commit through Fran's own index, which lives in the host's git folder.
            let picked = Picked { whole: vec![b"b.txt".to_vec()], parts: Vec::new() };
            checkout.commit(CommitOptions { message: "second".into(), amend: false, sign_off: false, skip_hooks: false }, picked).await.unwrap();
            assert_eq!(checkout.command().args(["log", "-1", "--format=%s"]).text().await.unwrap().trim(), "second");
            assert!(checkout.snapshot().find(b"a.txt").is_some(), "only what was picked went in");

            // Discarding keeps a copy on this computer, and undoing puts the host's file back.
            let kept_at = std::env::temp_dir().join(format!("fran-host-discarded-{}", std::process::id()));
            let discarded = Arc::new(Discarded::new(kept_at.clone()));
            let step = checkout.discard(vec![b"a.txt".to_vec()], false, Some(discarded.clone())).await.unwrap().unwrap();
            assert_eq!(text(&stand_in, &format!("{dir}/a.txt")), "one\ntwo\n");
            checkout.undo(step, discarded).await.unwrap();
            assert_eq!(text(&stand_in, &format!("{dir}/a.txt")), "one\nTWO\n");
            let _ = std::fs::remove_dir_all(kept_at);

            // A conflict read from the host and resolved block by block.
            checkout.command().args(["commit", "-qam", "ours"]).run().await.unwrap();
            checkout.command().args(["checkout", "-q", "-b", "side", "HEAD~1"]).run().await.unwrap();
            crate::fs::write(folder.join("a.txt"), "one\ntheirs\n").unwrap();
            checkout.command().args(["commit", "-qam", "theirs"]).run().await.unwrap();
            checkout.command().args(["checkout", "-q", "main"]).run().await.unwrap();
            let _ = checkout.command().args(["merge", "side"]).output().await.unwrap();
            checkout.refresh().await.unwrap();
            let conflict = checkout.conflict(b"a.txt").unwrap();
            assert!(conflict.blocks.as_ref().is_some_and(|blocks| !blocks.is_empty()), "the conflict's blocks, read from the host");
            checkout.resolve_blocks(b"a.txt".to_vec(), conflict.version, vec![Choice::Theirs]).await.unwrap();
            assert_eq!(text(&stand_in, &format!("{dir}/a.txt")), "one\ntheirs\n");

            let watching = checkout.watch(|_| {}).await.unwrap();
            assert!(watching.polled(), "a host sends no change events");

            // Stopping a run stops git on the host and what it started.
            let slow = checkout.command().config("alias.slow", "!sleep 2; touch stopped.txt").arg("slow");
            assert!(tokio::time::timeout(Duration::from_millis(500), slow.run()).await.is_err());
            tokio::time::sleep(Duration::from_secs(4)).await;
            assert!(!crate::fs::exists(folder.join("stopped.txt")), "git kept running on the host after it was stopped");

            checkout.close().await;
        }
    }

    #[test]
    fn paths_on_a_host_carry_its_id() {
        let path = path_on("box-1", "/home/me/app");
        assert_eq!(split(&path), Some(("box-1".into(), "/home/me/app".into())));
        assert_eq!(split(&path.join("src").join("a.txt")), Some(("box-1".into(), "/home/me/app/src/a.txt".into())), "joined on any system");
        assert_eq!(split(&path.join("..").join("other")), Some(("box-1".into(), "/home/me/other".into())));
        assert_eq!(split(&path_on("box-1", "/")), Some(("box-1".into(), "/".into())));
        assert_eq!(split(Path::new("/home/me/app")), None);
        assert_eq!(split(Path::new("fran-ssh://")), None);
        assert!(is_remote(&path) && !is_remote(Path::new("C:\\fran-ssh")));
    }

    #[test]
    fn a_command_line_quotes_every_part() {
        let line = command_line("/srv/it's here", &["GIT_DIR".into()], &[("LC_ALL".into(), "C".into())], "git", &["log".into(), "--format=%s $HOME".into()]);
        let text = String::from_utf8(line).unwrap();
        assert!(text.starts_with("sh -c '"), "{text}");
        assert!(text.contains(r#"cd -- '\''/srv/it'\''\'\'''\''s here'\''"#), "{text}");
        assert!(text.contains(r"'\''--format=%s $HOME'\''"), "{text}");
    }
}
