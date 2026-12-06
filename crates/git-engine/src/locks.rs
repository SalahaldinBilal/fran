//! Lock files git left behind, like `index.lock`, and who has them open.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockHolder {
    pub pid: u32,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct LockFile {
    pub path: PathBuf,
    /// How long ago it was made, as far as the file's time says.
    pub age: Duration,
    /// Processes that have it open. Empty when it was left by a git that stopped before it was done.
    pub holders: Vec<LockHolder>,
}

/// The lock file named in a git error like `Unable to create '/repo/.git/index.lock': File exists.`
pub fn lock_in_message(message: &str) -> Option<PathBuf> {
    let start = message.find("Unable to create '")? + "Unable to create '".len();
    let rest = &message[start..];
    let path = &rest[..rest.find("': ")?];
    path.ends_with(".lock").then(|| PathBuf::from(path))
}

impl Checkout {
    /// What's known about a lock file in this repository's git folders. None when it's gone.
    pub async fn lock_file(&self, path: &Path) -> GitResult<Option<LockFile>> {
        let Some(path) = self.own_lock(path)? else {
            return Ok(None);
        };
        let age = crate::fs::metadata(&path).and_then(|metadata| metadata.modified()).ok().and_then(|made| made.elapsed().ok()).unwrap_or_default();
        let holders = match crate::remote::find(&path) {
            Some((host, inside)) => holders_there(&host, &inside).await,
            None => {
                let held = path.clone();
                tokio::task::spawn_blocking(move || holders(&held)).await.map_err(|error| GitError::general(error.to_string()))?
            }
        };
        Ok(Some(LockFile { path, age, holders }))
    }

    /// Removes a lock file nothing has open, between Fran's own writes. Refused while a process holds it.
    pub async fn remove_lock(self: &Arc<Self>, path: PathBuf) -> GitResult<()> {
        self.write(move |checkout| async move {
            let Some(found) = checkout.lock_file(&path).await? else {
                return Ok(());
            };
            if let Some(holder) = found.holders.first() {
                return Err(GitError::general(format!("{} (process {}) still has it open", holder.name, holder.pid)));
            }
            match crate::fs::remove_file(&found.path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(GitError::general(format!("{} couldn't be removed: {error}", found.path.display()))),
                _ => Ok(()),
            }
        })
        .await
    }

    /// The real path of a `.lock` file inside this checkout's git folder or the shared one, None when it's gone.
    fn own_lock(&self, path: &Path) -> GitResult<Option<PathBuf>> {
        let refused = || GitError::general(format!("{} isn't one of this repository's lock files", path.display()));
        if path.extension().is_none_or(|extension| extension != "lock") {
            return Err(refused());
        }
        // Git on an SSH host names the lock by the host's own path.
        let path = match self.git().host() {
            host if host.is_remote() && !crate::remote::is_remote(path) => host.outside(&path.to_string_lossy()),
            _ => path.to_path_buf(),
        };
        let real = match crate::fs::canonicalize(&path) {
            Ok(real) => real,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let inside = [self.git_dir(), self.common_dir()].iter().filter_map(|folder| crate::fs::canonicalize(folder).ok()).any(|folder| real.starts_with(&folder));
        if !inside || !crate::fs::is_file(&real) {
            return Err(refused());
        }
        Ok(Some(real))
    }
}

/// The Restart Manager lists every process with a handle on the file.
#[cfg(windows)]
fn holders(path: &Path) -> Vec<LockHolder> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::RestartManager::{CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession};
    use windows::core::{PCWSTR, PWSTR};

    // Canonical paths start with `\\?\`, which the Restart Manager doesn't match against open files.
    let text = path.as_os_str().to_string_lossy();
    let plain = text.strip_prefix(r"\\?\").filter(|rest| !rest.starts_with("UNC\\")).map_or(path.as_os_str().to_owned(), std::ffi::OsString::from);
    let wide: Vec<u16> = plain.encode_wide().chain(Some(0)).collect();
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let mut session = 0u32;
    // SAFETY: the buffers outlive the session, which is ended before they go.
    unsafe {
        if RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut found = Vec::new();
        if RmRegisterResources(session, Some(&[PCWSTR(wide.as_ptr())]), None, None) == ERROR_SUCCESS {
            let mut infos: Vec<RM_PROCESS_INFO> = Vec::new();
            for _ in 0..3 {
                let mut needed = 0u32;
                let mut count = infos.len() as u32;
                let mut reasons = 0u32;
                let result = RmGetList(session, &mut needed, &mut count, if infos.is_empty() { None } else { Some(infos.as_mut_ptr()) }, &mut reasons);
                if result == ERROR_MORE_DATA {
                    infos = vec![RM_PROCESS_INFO::default(); needed as usize + 2];
                    continue;
                }
                if result == ERROR_SUCCESS {
                    found = infos[..count as usize]
                        .iter()
                        .map(|info| {
                            let end = info.strAppName.iter().position(|unit| *unit == 0).unwrap_or(info.strAppName.len());
                            LockHolder { pid: info.Process.dwProcessId, name: String::from_utf16_lossy(&info.strAppName[..end]) }
                        })
                        .collect();
                }
                break;
            }
        }
        let _ = RmEndSession(session);
        found
    }
}

/// Every process's open files are links under `/proc/<pid>/fd`. Only this user's processes can be read.
#[cfg(target_os = "linux")]
fn holders(path: &Path) -> Vec<LockHolder> {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for process in processes.flatten() {
        let Some(pid) = process.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        if files.flatten().any(|file| std::fs::read_link(file.path()).is_ok_and(|target| target == path)) {
            let name = std::fs::read_to_string(process.path().join("comm")).map(|name| name.trim().to_string()).unwrap_or_default();
            found.push(LockHolder { pid, name });
        }
    }
    found
}

/// `lsof` comes with macOS. `-Fpc` prints `p<pid>` and `c<name>` lines.
#[cfg(all(unix, not(target_os = "linux")))]
fn holders(path: &Path) -> Vec<LockHolder> {
    let Ok(output) = std::process::Command::new("lsof").arg("-Fpc").arg("--").arg(path).output() else {
        return Vec::new();
    };
    from_lsof(&output.stdout)
}

/// On an SSH host: `lsof` where it's installed, else the links under `/proc`, printed the way `lsof -Fpc` does.
async fn holders_there(host: &std::sync::Arc<dyn crate::remote::RemoteHost>, path: &str) -> Vec<LockHolder> {
    let quoted = String::from_utf8_lossy(&crate::remote::quoted(path.as_bytes())).into_owned();
    let script = format!(
        "t={quoted}; if command -v lsof >/dev/null 2>&1; then lsof -Fpc -- \"$t\"; else for d in /proc/[0-9]*; do for f in \"$d\"/fd/*; do if [ \"$(readlink \"$f\" 2>/dev/null)\" = \"$t\" ]; then printf 'p%s\\nc%s\\n' \"${{d#/proc/}}\" \"$(cat \"$d/comm\" 2>/dev/null)\"; break; fi; done; done; fi"
    );
    let mut line = b"sh -c ".to_vec();
    line.extend(crate::remote::quoted(script.as_bytes()));
    let Ok(mut child) = host.exec(line).await else {
        return Vec::new();
    };
    let mut output = Vec::new();
    let _ = tokio::io::AsyncReadExt::read_to_end(&mut child.stdout, &mut output).await;
    from_lsof(&output)
}

fn from_lsof(output: &[u8]) -> Vec<LockHolder> {
    let mut found: Vec<LockHolder> = Vec::new();
    for line in String::from_utf8_lossy(output).lines() {
        if let Some(pid) = line.strip_prefix('p').and_then(|pid| pid.parse().ok()) {
            found.push(LockHolder { pid, name: String::new() });
        } else if let (Some(name), Some(last)) = (line.strip_prefix('c'), found.last_mut()) {
            last.name = name.to_string();
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    #[test]
    fn the_lock_is_read_from_gits_message() {
        let held = "fatal: Unable to create 'C:/work/app/.git/index.lock': File exists.\n\nAnother git process seems to be running";
        assert_eq!(lock_in_message(held), Some(PathBuf::from("C:/work/app/.git/index.lock")));
        let reference = "error: cannot lock ref 'refs/heads/main': Unable to create '/r/.git/refs/heads/main.lock': File exists.";
        assert_eq!(lock_in_message(reference), Some(PathBuf::from("/r/.git/refs/heads/main.lock")));
        assert_eq!(lock_in_message("error: Unable to create temporary file: No space left on device"), None);
    }

    #[tokio::test]
    async fn a_lock_left_behind_can_be_removed_and_one_held_open_cannot() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let lock = checkout.git_dir().join("index.lock");

        std::fs::write(&lock, "").unwrap();
        repo.write("a.txt", "b\n");
        let error = checkout.stage(vec![b"a.txt".to_vec()]).await.unwrap_err();
        assert_eq!(error.problem, crate::error::Problem::Locked);
        let named = lock_in_message(&error.message).unwrap();

        let held = std::fs::File::open(&lock).unwrap();
        let found = checkout.lock_file(&named).await.unwrap().unwrap();
        assert!(found.holders.iter().any(|holder| holder.pid == std::process::id()), "{:?}", found.holders);
        assert!(checkout.remove_lock(named.clone()).await.is_err());
        assert!(lock.exists());

        drop(held);
        assert!(checkout.lock_file(&named).await.unwrap().unwrap().holders.is_empty());
        checkout.remove_lock(named.clone()).await.unwrap();
        assert!(!lock.exists());
        assert!(checkout.lock_file(&named).await.unwrap().is_none());
        checkout.stage(vec![b"a.txt".to_vec()]).await.unwrap();

        // Only lock files inside the repository's git folder.
        assert!(checkout.lock_file(&repo.dir().join("a.txt")).await.is_err());
        let outside = repo.folder().join("other.lock");
        std::fs::write(&outside, "").unwrap();
        assert!(checkout.remove_lock(outside.clone()).await.is_err());
        assert!(outside.exists());
    }
}
