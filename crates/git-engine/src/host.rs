//! Where git runs: on this computer, inside a WSL distribution for a folder under `\\wsl.localhost` or `\\wsl$`, or on
//! an SSH host for a folder under `fran-ssh://`. WSL files are read from here through the share, an SSH host's
//! through `crate::fs`. Paths go in as the other side's own (`/home/...`, `/mnt/c/...`) and come back out as Fran's.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::remote::{self, RemoteRef};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Host {
    Local,
    Wsl { distro: String },
    Ssh(RemoteRef),
}

const WSL_SHARES: [&str; 2] = ["wsl.localhost", "wsl$"];

/// The distribution's name and the rest of a `\\wsl.localhost\<name>\rest` path, `/` between the parts.
fn wsl_parts(path: &Path) -> Option<(String, String)> {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text.strip_prefix(r"\\?\UNC\").or_else(|| text.strip_prefix(r"\\"))?;
    let mut parts = text.split('\\').filter(|part| !part.is_empty());
    let share = parts.next()?;
    if !WSL_SHARES.iter().any(|known| share.eq_ignore_ascii_case(known)) {
        return None;
    }
    let distro = parts.next()?.to_string();
    let rest: Vec<&str> = parts.collect();
    Some((distro, rest.join("/")))
}

impl Host {
    /// Where git runs for a folder.
    pub fn of_path(path: &Path) -> Self {
        if let Some((id, _)) = remote::split(path)
            && let Some(found) = remote::registered(&id)
        {
            return Self::Ssh(RemoteRef(found));
        }
        match wsl_parts(path) {
            Some((distro, _)) if cfg!(windows) => Self::Wsl { distro },
            _ => Self::Local,
        }
    }

    /// Changes to files here send no events, so they're only seen by asking git again.
    pub fn sends_no_events(&self) -> bool {
        matches!(self, Self::Wsl { .. } | Self::Ssh(_))
    }

    /// Fran's programs and files on this computer can't be handed to git there.
    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Ssh(_))
    }

    /// A folder for files that are only needed for a moment, where git runs.
    pub fn scratch_dir(&self) -> PathBuf {
        match self {
            Self::Ssh(host) => remote::path_on(host.0.id(), &host.0.private_dir()),
            _ => std::env::temp_dir(),
        }
    }

    /// A path as git sees it there.
    pub fn inside(&self, path: &Path) -> OsString {
        if let Self::Ssh(host) = self {
            return match remote::split(path) {
                Some((id, inside)) if id == host.0.id() => inside.into(),
                _ => path.as_os_str().to_os_string(),
            };
        }
        let Self::Wsl { distro } = self else {
            return path.as_os_str().to_os_string();
        };
        if let Some((name, rest)) = wsl_parts(path)
            && name.eq_ignore_ascii_case(distro)
        {
            return format!("/{rest}").into();
        }
        let text = path.to_string_lossy();
        let mut chars = text.chars();
        match (chars.next(), chars.next(), chars.next()) {
            (Some(drive), Some(':'), Some('\\' | '/')) if drive.is_ascii_alphabetic() => format!("/mnt/{}/{}", drive.to_ascii_lowercase(), text[3..].replace('\\', "/")).into(),
            _ => path.as_os_str().to_os_string(),
        }
    }

    /// A path git printed there, as this computer reads it.
    pub fn outside(&self, text: &str) -> PathBuf {
        match self {
            Self::Ssh(host) if text.starts_with('/') => remote::path_on(host.0.id(), text),
            Self::Ssh(_) => PathBuf::from(text),
            Self::Wsl { distro } => git_helper::local_path(text, Some(distro)),
            // Git on Windows prints `C:/x`. The rest of the app uses `C:\x`.
            Self::Local if cfg!(windows) => PathBuf::from(text.replace('/', "\\")),
            Self::Local => PathBuf::from(text),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn wsl_folders_run_git_in_their_distribution_with_its_own_paths() {
        let folder = Path::new(r"\\wsl.localhost\Ubuntu-26.04\home\me\app");
        let host = Host::of_path(folder);
        assert_eq!(host, Host::Wsl { distro: "Ubuntu-26.04".into() });
        assert_eq!(Host::of_path(Path::new(r"\\wsl$\Ubuntu-26.04\home")), host, "the older share name");
        assert_eq!(Host::of_path(Path::new(r"C:\repos\app")), Host::Local);
        assert_eq!(Host::of_path(Path::new(r"\\server\share\app")), Host::Local);

        assert_eq!(host.inside(folder), OsString::from("/home/me/app"));
        assert_eq!(host.inside(Path::new(r"\\WSL.LOCALHOST\ubuntu-26.04\tmp")), OsString::from("/tmp"));
        assert_eq!(host.inside(Path::new(r"C:\Program Files\Fran\fran-git.exe")), OsString::from("/mnt/c/Program Files/Fran/fran-git.exe"));
        assert_eq!(host.inside(Path::new(r"\\wsl.localhost\Debian\home")), OsString::from(r"\\wsl.localhost\Debian\home"), "another distribution's files aren't there");

        assert_eq!(host.outside("/home/me/app/.git"), PathBuf::from(r"\\wsl.localhost\Ubuntu-26.04\home\me\app\.git"));
        assert_eq!(host.outside("/mnt/d/work/app"), PathBuf::from(r"D:\work\app"));
        assert_eq!(host.outside("/mnt/data/app"), PathBuf::from(r"\\wsl.localhost\Ubuntu-26.04\mnt\data\app"), "a folder under /mnt that isn't a drive");
        assert_eq!(host.outside(&host.inside(folder).to_string_lossy()), folder);
    }

    #[cfg(windows)]
    mod in_wsl {
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use async_trait::async_trait;

        use crate::commit::{CommitOptions, Picked};
        use crate::helper::{HelperHandler, HelperServer, Signer, Signing};
        use crate::{Checkout, Git};

        fn wsl(distro: Option<&str>, script: &str) -> Option<String> {
            let mut command = std::process::Command::new("wsl.exe");
            if let Some(distro) = distro {
                command.args(["-d", distro]);
            }
            let output = command.args(["-e", "sh", "-c", script]).output().ok()?;
            output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
        }

        /// The default distribution, when it has git.
        fn distro() -> Option<String> {
            wsl(None, "command -v git >/dev/null && echo \"$WSL_DISTRO_NAME\"").filter(|name| !name.is_empty())
        }

        struct Repo {
            distro: String,
            inside: String,
        }

        impl Drop for Repo {
            fn drop(&mut self) {
                let _ = wsl(Some(&self.distro), &format!("rm -rf '{}'", self.inside));
            }
        }

        struct Recorder(Mutex<Vec<Vec<u8>>>);

        #[async_trait]
        impl Signer for Recorder {
            async fn sign(&self, _namespace: String, data: Vec<u8>) -> Result<String, String> {
                self.0.lock().unwrap().push(data);
                Ok("-----BEGIN SSH SIGNATURE-----\nU1NIU0lHAAAAAQ==\n-----END SSH SIGNATURE-----\n".to_string())
            }
        }

        /// Answers the rebase plan with the plan git wrote, the way Fran's editor gets and returns it.
        struct KeepsPlan(Mutex<Vec<String>>);

        #[async_trait]
        impl HelperHandler for KeepsPlan {
            async fn edit(&self, name: String, text: String) -> Option<String> {
                self.0.lock().unwrap().push(name);
                Some(text)
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_repository_in_wsl_runs_git_inside_its_distribution() {
            let Some(distro) = distro() else {
                eprintln!("skipped: no WSL distribution with git");
                return;
            };
            let inside = format!("/tmp/fran-wsl-test-{}", std::process::id());
            let repo = Repo { distro: distro.clone(), inside: inside.clone() };
            let made = wsl(
                Some(&distro),
                &format!("rm -rf '{inside}' && mkdir -p '{inside}' && cd '{inside}' && git init -q -b main && git config user.name Test && git config user.email t@example.com && git config commit.gpgSign false && echo one > a.txt && git add a.txt && git commit -qm first && echo two > a.txt && git commit -qam second"),
            );
            assert!(made.is_some(), "the test repository couldn't be made in {distro}");
            let folder = std::path::PathBuf::from(format!(r"\\wsl.localhost\{distro}{}", inside.replace('/', "\\")));

            let git = Git::in_wsl(&distro).await.unwrap();
            let checkout = Checkout::open(git.clone(), &folder).await.unwrap();
            assert_eq!(checkout.root(), folder, "git's own path, read back as this computer's");
            assert_eq!(checkout.git_dir(), folder.join(".git"));

            // Edits made from Windows through the share, seen by git inside.
            std::fs::write(folder.join("b.txt"), "new\n").unwrap();
            std::fs::write(folder.join("a.txt"), "changed\n").unwrap();
            let snapshot = checkout.refresh().await.unwrap();
            assert!(snapshot.find(b"b.txt").is_some() && snapshot.find(b"a.txt").is_some());

            // Fran's own index next to the real one, a Windows path handed to git inside.
            let picked = Picked { whole: vec![b"b.txt".to_vec()], parts: Vec::new() };
            checkout.commit(CommitOptions { message: "third".into(), amend: false, sign_off: false, skip_hooks: false }, picked).await.unwrap();
            assert_eq!(checkout.command().args(["log", "-1", "--format=%s"]).text().await.unwrap().trim(), "third");
            assert!(checkout.snapshot().find(b"a.txt").is_some(), "only what was picked went in");

            // `fran-git` runs on Windows, started by git inside, and reads the files git names there.
            let server = Arc::new(HelperServer::start(crate::testing::helper_program()).unwrap());
            let signer = Arc::new(Recorder(Mutex::new(Vec::new())));
            let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOmIdkBRMAQsA6dS0dnTtq1Xn0FW8YQWzS8cTxXmIk9N laptop".to_string();
            let signing = Signing { server: server.clone(), public_key: key, signer: signer.clone() };
            checkout.command().args(["commit", "--quiet", "--allow-empty", "--message", "signed"]).signed_by(signing).run().await.unwrap();
            assert_eq!(signer.0.lock().unwrap().len(), 1);
            assert!(checkout.command().args(["cat-file", "commit", "HEAD"]).text().await.unwrap().contains("gpgsig "));

            checkout.command().args(["checkout", "--", "a.txt"]).run().await.unwrap();
            let editor = Arc::new(KeepsPlan(Mutex::new(Vec::new())));
            let session = server.session(editor.clone()).unwrap().with_editor();
            checkout.command().args(["rebase", "--interactive", "HEAD~2"]).helper(&session).run().await.unwrap();
            assert_eq!(*editor.0.lock().unwrap(), ["git-rebase-todo"]);

            let watching = checkout.watch(|_| {}).await.unwrap();
            assert!(watching.polled(), "a WSL folder sends no change events");

            // Stopping a run stops git inside the distribution too, and what it started.
            let slow = checkout.command().config("alias.slow", "!sleep 2; touch stopped.txt").arg("slow");
            assert!(tokio::time::timeout(Duration::from_millis(500), slow.run()).await.is_err());
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert!(!folder.join("stopped.txt").exists(), "git kept running inside WSL after it was stopped");
            drop(repo);
        }
    }
}
