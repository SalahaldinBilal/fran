//! Says which folders git ignores completely, so a build writing thousands of files costs nothing.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use crate::error::GitResult;
use crate::paths::{absolute, to_os};
use crate::program::Git;

/// A Windows command line holds about 32,000 characters, and a path at most 260 unless long paths are on.
const FOLDERS_AT_ONCE: usize = 50;

pub struct IgnoredFolders {
    git: Arc<Git>,
    dir: PathBuf,
    known: HashMap<Vec<u8>, bool>,
}

/// `a` and `a/b` for `a/b/c`.
fn parents(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.iter().enumerate().filter(|(_, byte)| **byte == b'/').map(|(end, _)| &path[..end])
}

impl IgnoredFolders {
    pub fn new(git: Arc<Git>, dir: PathBuf) -> Self {
        Self { git, dir, known: HashMap::new() }
    }

    /// After an ignore file or the index changed.
    pub fn forget(&mut self) {
        self.known.clear();
    }

    /// Whether `visible` answers for these without starting git.
    pub fn knows(&self, paths: &BTreeSet<Vec<u8>>) -> bool {
        paths.iter().all(|path| self.hidden(path) || parents(path).all(|folder| self.known.contains_key(folder)))
    }

    /// The paths that aren't below a folder that's ignored and has nothing tracked in it.
    pub async fn visible(&mut self, mut paths: BTreeSet<Vec<u8>>) -> GitResult<BTreeSet<Vec<u8>>> {
        paths.retain(|path| !self.hidden(path));
        let above: BTreeSet<&[u8]> = paths.iter().flat_map(|path| parents(path)).filter(|folder| !self.known.contains_key(*folder)).collect();
        self.learn(above).await?;
        paths.retain(|path| !self.hidden(path));

        // A path can be a folder itself.
        let itself: BTreeSet<&[u8]> = paths.iter().map(|path| &path[..]).filter(|path| !self.known.contains_key(*path) && crate::fs::is_dir(absolute(&self.dir, path))).collect();
        self.learn(itself).await?;
        paths.retain(|path| !self.hidden(path));
        Ok(paths)
    }

    fn hidden(&self, path: &[u8]) -> bool {
        parents(path).chain([path]).any(|folder| self.known.get(folder) == Some(&true))
    }

    async fn learn(&mut self, folders: BTreeSet<&[u8]>) -> GitResult<()> {
        if folders.is_empty() {
            return Ok(());
        }
        let ignored = self.ignored(&folders).await?;
        self.known.extend(folders.into_iter().map(|folder| (folder.to_vec(), ignored.contains(folder))));
        Ok(())
    }

    async fn ignored(&self, folders: &BTreeSet<&[u8]>) -> GitResult<BTreeSet<Vec<u8>>> {
        let list: Vec<u8> = folders.iter().flat_map(|folder| folder.iter().copied().chain([0])).collect();
        // Exit code 1 means none of them are.
        let output = self.git.command(&self.dir).args(["check-ignore", "-z", "--stdin"]).stdin(list).background().output().await?;
        if output.status.code() != Some(0) && output.status.code() != Some(1) {
            return Err(output.error());
        }
        let ignored: BTreeSet<Vec<u8>> = output.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()).map(<[u8]>::to_vec).collect();
        let top: Vec<&Vec<u8>> = ignored.iter().filter(|path| !parents(path).any(|parent| ignored.contains(parent))).collect();
        if top.is_empty() {
            return Ok(ignored);
        }
        // Files added with --force stay tracked inside an ignored folder, and their edits have to show.
        let mut with_tracked: BTreeSet<Vec<u8>> = BTreeSet::new();
        for group in top.chunks(FOLDERS_AT_ONCE) {
            let tracked = self.git.command(&self.dir).args(["ls-files", "-z", "--"]).args(group.iter().map(|path| to_os(path))).env("GIT_LITERAL_PATHSPECS", "1").background().run().await?;
            with_tracked.extend(tracked.stdout.split(|byte| *byte == 0).flat_map(|path| parents(path)).map(<[u8]>::to_vec));
        }
        Ok(ignored.difference(&with_tracked).cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    async fn visible(folders: &mut IgnoredFolders, paths: &[&str]) -> Vec<String> {
        let paths = paths.iter().map(|path| path.as_bytes().to_vec()).collect();
        folders.visible(paths).await.unwrap().into_iter().map(|path| String::from_utf8(path).unwrap()).collect()
    }

    #[tokio::test]
    async fn build_output_is_dropped_but_tracked_files_inside_it_are_not() {
        let repo = TestRepo::new().await;
        repo.write(".gitignore", "target/\n*.log\n");
        for path in ["src/main.rs", "target/debug/app.o", "other/target/x", "vendor/target/kept.txt"] {
            repo.write(path, "x");
        }
        repo.git(&["add", "."]).await;
        repo.git(&["add", "--force", "vendor/target/kept.txt"]).await;

        let mut folders = IgnoredFolders::new(repo.program(), repo.dir().to_path_buf());
        let paths = ["src/main.rs", "target/debug/app.o", "other/target/x", "vendor/target/kept.txt", "new folder/file"];
        assert_eq!(visible(&mut folders, &paths).await, ["new folder/file", "src/main.rs", "vendor/target/kept.txt"]);

        repo.write(".gitignore", "");
        folders.forget();
        assert!(visible(&mut folders, &paths).await.contains(&"target/debug/app.o".to_string()));
    }
}
