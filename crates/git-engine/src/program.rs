use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::process::Command;

use crate::error::{GitError, GitResult, Problem};
use crate::host::Host;
use crate::process;
use crate::remote::{RemoteHost, RemoteProcess, RemoteRef};
use crate::run::GitCommand;

pub const OLDEST: Version = Version { major: 2, minor: 41, patch: 0 };

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// From `git version 2.50.1.windows.1` or `git version 2.39.5 (Apple Git-154)`.
    fn parse(text: &str) -> Option<Self> {
        let mut numbers = text.trim().strip_prefix("git version ")?.split([' ', '.', '-']).map(|part| part.parse().ok());
        Some(Self { major: numbers.next()??, minor: numbers.next()??, patch: numbers.next().flatten().unwrap_or(0) })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A git program Fran can use, and the environment it runs in.
#[derive(Debug)]
pub struct Git {
    path: PathBuf,
    version: Version,
    env: Vec<(OsString, Option<OsString>)>,
    host: Host,
}

impl Git {
    /// Tries the paths given first, then PATH, then the usual install folders. A git that's too old is remembered as the reason.
    pub async fn find(preferred: &[PathBuf]) -> GitResult<Arc<Self>> {
        let env = child_env().await;
        let search = env.iter().find(|(name, _)| name == "PATH").and_then(|(_, value)| value.clone()).or_else(|| std::env::var_os("PATH"));
        let mut too_old = None;
        for path in preferred.iter().cloned().chain(on_path(search.as_deref())).chain(usual_places()) {
            if !path.is_file() {
                continue;
            }
            match Self::check(&path, env.clone()).await {
                Ok(git) => return Ok(Arc::new(git)),
                Err(error) if matches!(error.problem, Problem::TooOld(_)) => too_old = too_old.or(Some(error)),
                Err(_) => {}
            }
        }
        Err(too_old.unwrap_or_else(|| GitError::new(Problem::NotInstalled, "Git isn't installed on this computer, or Fran couldn't find it")))
    }

    async fn check(path: &Path, env: Vec<(OsString, Option<OsString>)>) -> GitResult<Self> {
        let mut command = Command::new(path);
        process::prepare(&mut command);
        let output = command.arg("--version").output().await?;
        let version = Version::parse(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| GitError::general(format!("{} isn't git", path.display())))?;
        Ok(Self { path: path.to_path_buf(), version: new_enough(version, "")?, env, host: Host::Local })
    }

    /// The git a WSL distribution has, run through `wsl.exe`.
    pub async fn in_wsl(distro: &str) -> GitResult<Arc<Self>> {
        let mut command = Command::new("wsl.exe");
        process::prepare(&mut command);
        let output = command.args(["-d", distro, "--exec", "git", "--version"]).output().await?;
        let version = Version::parse(&String::from_utf8_lossy(&output.stdout))
            .ok_or_else(|| GitError::new(Problem::NotInstalled, format!("Git isn't installed in {distro}. Install it there, like with sudo apt install git.")))?;
        let version = new_enough(version, &format!(" in {distro}"))?;
        Ok(Arc::new(Self { path: PathBuf::from("git"), version, env: common_env(), host: Host::Wsl { distro: distro.to_string() } }))
    }

    /// The git an SSH host has. Its folders are `fran-ssh://<id>/...` from now on.
    pub async fn on_ssh(remote: Arc<dyn RemoteHost>) -> GitResult<Arc<Self>> {
        crate::remote::register(&remote);
        let line = crate::remote::command_line("/", &[], &[], "git", &["--version".into()]);
        let (mut process, mut streams) = RemoteProcess::start(remote.clone(), line).await?;
        let mut text = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut streams.stdout, &mut text).await?;
        let _ = streams.exit.await;
        process.finished();
        let label = remote.label().to_string();
        let version = Version::parse(&String::from_utf8_lossy(&text))
            .ok_or_else(|| GitError::new(Problem::NotInstalled, format!("Git isn't installed on {label}. Install it there, like with sudo apt install git.")))?;
        let version = new_enough(version, &format!(" on {label}"))?;
        Ok(Arc::new(Self { path: PathBuf::from("git"), version, env: common_env(), host: Host::Ssh(RemoteRef(remote)) }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn command(self: &Arc<Self>, dir: &Path) -> GitCommand {
        GitCommand::new(self.clone(), dir.to_path_buf())
    }

    /// The variables every run sets, by name.
    pub(crate) fn passed_env(&self) -> impl Iterator<Item = &std::ffi::OsStr> {
        self.env.iter().filter(|(_, value)| value.is_some()).map(|(name, _)| name.as_os_str())
    }

    /// The variables every run removes, and the ones it sets.
    pub(crate) fn env_parts(&self) -> (Vec<OsString>, Vec<(OsString, OsString)>) {
        let unset = self.env.iter().filter(|(_, value)| value.is_none()).map(|(name, _)| name.clone()).collect();
        let set = self.env.iter().filter_map(|(name, value)| Some((name.clone(), value.clone()?))).collect();
        (unset, set)
    }

    pub(crate) fn apply_env(&self, command: &mut Command) {
        for (name, value) in &self.env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
    }
}

fn new_enough(version: Version, place: &str) -> GitResult<Version> {
    if version < OLDEST {
        return Err(GitError::new(Problem::TooOld(version.to_string()), format!("Git {version}{place} is too old. Fran needs {}.{} or newer.", OLDEST.major, OLDEST.minor)));
    }
    Ok(version)
}

fn on_path(search: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    let name = format!("git{}", std::env::consts::EXE_SUFFIX);
    // An entry that isn't absolute would depend on the current folder, which could be a repository.
    search.map(|search| std::env::split_paths(search).filter(|dir| dir.is_absolute()).map(|dir| dir.join(&name)).collect()).unwrap_or_default()
}

#[cfg(windows)]
fn usual_places() -> Vec<PathBuf> {
    let under = |variable: &str, rest: &str| std::env::var_os(variable).map(|dir| PathBuf::from(dir).join(rest));
    let places = [under("ProgramFiles", r"Git\cmd\git.exe"), under("LOCALAPPDATA", r"Programs\Git\cmd\git.exe"), under("ProgramFiles(x86)", r"Git\cmd\git.exe")];
    places.into_iter().flatten().collect()
}

#[cfg(not(windows))]
fn usual_places() -> Vec<PathBuf> {
    ["/opt/homebrew/bin/git", "/usr/local/bin/git", "/usr/bin/git", "/run/current-system/sw/bin/git"].map(PathBuf::from).to_vec()
}

/// None removes a variable.
#[cfg(windows)]
async fn child_env() -> Vec<(OsString, Option<OsString>)> {
    common_env()
}

#[cfg(not(windows))]
async fn child_env() -> Vec<(OsString, Option<OsString>)> {
    let mut env = common_env();
    if let Some(path) = login_path().await {
        env.push(("PATH".into(), Some(path)));
    }
    // Inside an AppImage these point at Fran's own libraries, which the system's git must not load.
    if std::env::var_os("APPIMAGE").is_some() {
        for name in ["LD_LIBRARY_PATH", "LD_PRELOAD", "GTK_PATH", "GIO_MODULE_DIR", "GDK_PIXBUF_MODULE_FILE", "PYTHONHOME", "PERLLIB"] {
            env.push((name.into(), None));
        }
    }
    env
}

fn common_env() -> Vec<(OsString, Option<OsString>)> {
    let locale = if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" };
    let mut env: Vec<(OsString, Option<OsString>)> = vec![("LC_ALL".into(), Some(locale.into())), ("GIT_TERMINAL_PROMPT".into(), Some("0".into())), ("GIT_PAGER".into(), Some("cat".into()))];
    // Set when Fran itself was started from a hook or a git alias. They'd point every command at that repository.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR", "GIT_NAMESPACE", "GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT"] {
        env.push((name.into(), None));
    }
    env
}

/// An app started from the dock or a launcher doesn't get the PATH a terminal has, and hooks need it.
#[cfg(not(windows))]
async fn login_path() -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    use std::process::Stdio;
    use std::time::Duration;

    let shell = std::env::var_os("SHELL").filter(|shell| Path::new(shell).is_absolute())?;
    let mut command = Command::new(shell);
    process::prepare(&mut command);
    command.args(["-ilc", r#"printf '\0%s\0' "$PATH""#]).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output()).await.ok()?.ok()?;
    // Start-up files can print things of their own around it.
    let path = output.stdout.split(|byte| *byte == 0).nth(1)?;
    (!path.is_empty()).then(|| OsString::from_vec(path.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_as_each_system_prints_them() {
        let version = |text: &str| Version::parse(text).map(|version| version.to_string());
        assert_eq!(version("git version 2.50.1.windows.1\n").as_deref(), Some("2.50.1"));
        assert_eq!(version("git version 2.39.5 (Apple Git-154)\n").as_deref(), Some("2.39.5"));
        assert_eq!(version("git version 2.56.GIT\n").as_deref(), Some("2.56.0"));
        assert_eq!(version("git version 2.52.0-rc1\n").as_deref(), Some("2.52.0"));
        assert_eq!(version("hub version 1"), None);
    }
}
