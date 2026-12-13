use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::Git;
use crate::run::GitCommand;

static COUNT: AtomicU32 = AtomicU32::new(0);

/// A repository in a temp folder, removed afterwards. It ignores the computer's own git config.
pub struct TestRepo {
    git: Arc<Git>,
    folder: PathBuf,
    dir: PathBuf,
}

impl TestRepo {
    pub async fn new() -> Self {
        Self::with_format("sha1").await
    }

    pub async fn with_format(format: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("fran-git-test-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&folder).unwrap();
        // macOS and Windows hand out temp paths that go through links or short names, and git prints the real one.
        let folder = std::fs::canonicalize(&folder).unwrap();
        let folder = PathBuf::from(folder.to_string_lossy().trim_start_matches(r"\\?\").to_string());
        let dir = folder.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Self { git: Git::find(&[]).await.unwrap(), folder, dir };
        repo.git(&["init", "--quiet", "--initial-branch=main", &format!("--object-format={format}")]).await;
        for (name, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false"), ("commit.gpgSign", "false"), ("gc.auto", "0")] {
            repo.git(&["config", name, value]).await;
        }
        repo
    }

    pub fn program(&self) -> Arc<Git> {
        self.git.clone()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Holds the repository and is removed with it.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn command(&self) -> GitCommand {
        self.command_in(&self.dir)
    }

    pub fn command_in(&self, dir: &Path) -> GitCommand {
        let nothing = self.folder.join("no-config");
        self.git.command(dir).env("GIT_CONFIG_GLOBAL", &nothing).env("GIT_CONFIG_SYSTEM", &nothing).config("protocol.file.allow", "always")
    }

    pub async fn git(&self, args: &[&str]) -> String {
        self.command().args(args).text().await.unwrap()
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn remove(&self, path: &str) {
        std::fs::remove_file(self.dir.join(path)).unwrap();
    }

    /// A hook that runs `script` with `sh`.
    pub fn hook(&self, name: &str, script: &str) {
        let path = format!(".git/hooks/{name}");
        self.write(&path, &format!("#!/bin/sh\n{script}"));
        crate::fs::set_mode(self.dir.join(path), 0o755).unwrap();
    }

    pub async fn commit_all(&self, message: &str) {
        self.git(&["add", "--all"]).await;
        self.git(&["commit", "--quiet", "--message", message]).await;
    }
}

impl Drop for TestRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// `fran-git`, which cargo doesn't build for another package's tests, so it's built here.
pub fn helper_program() -> PathBuf {
    use std::sync::OnceLock;
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let built = std::process::Command::new(env!("CARGO")).args(["build", "--quiet", "-p", "git-helper"]).status().unwrap();
            assert!(built.success());
            let target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
            // A folder with a space and a quote, like an install path can have.
            let dir = target.join("fran's git test");
            std::fs::create_dir_all(&dir).unwrap();
            let name = format!("fran-git{}", std::env::consts::EXE_SUFFIX);
            std::fs::copy(target.join("debug").join(&name), dir.join(&name)).unwrap();
            dir.join(name)
        })
        .clone()
}
