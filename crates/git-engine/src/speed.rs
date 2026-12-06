//! Git's own ways to make a status faster: the untracked cache and the file monitor daemon. Only turned on when asked.

use std::sync::Arc;

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Speedups {
    pub untracked_cache: bool,
    /// None where git has no daemon for this system.
    pub file_monitor: Option<bool>,
}

impl Speedups {
    /// Something that isn't on yet and could be.
    pub fn any_left(&self) -> bool {
        !self.untracked_cache || self.file_monitor == Some(false)
    }
}

impl Checkout {
    pub async fn speedups(&self) -> Speedups {
        let config = self.config();
        let untracked_cache = config.bool("core.untrackedcache") == Some(true);
        let file_monitor = if config.bool("core.fsmonitor") == Some(true) {
            Some(true)
        } else if self.has_file_monitor().await {
            Some(false)
        } else {
            None
        };
        Speedups { untracked_cache, file_monitor }
    }

    /// Git says so when its daemon doesn't exist for this system. Not running says nothing.
    async fn has_file_monitor(&self) -> bool {
        match self.command().args(["fsmonitor--daemon", "status"]).background().run().await {
            Ok(_) => true,
            Err(error) => !error.message.contains("not supported"),
        }
    }

    /// Sets them in the repository's own config and writes them into the index. A daemon that won't start (a network
    /// drive) is turned off again and its error returned.
    pub async fn turn_on_speedups(self: &Arc<Self>) -> GitResult<()> {
        let wanted = self.speedups().await;
        self.write(move |checkout| async move {
            let mut index = vec!["update-index"];
            if !wanted.untracked_cache {
                checkout.command().args(["config", "core.untrackedCache", "true"]).run().await?;
                index.push("--untracked-cache");
            }
            if wanted.file_monitor == Some(false) {
                checkout.command().args(["config", "core.fsmonitor", "true"]).run().await?;
                checkout.reload_config().await?;
                let started = checkout.command().args(["fsmonitor--daemon", "start"]).run().await;
                if let Err(error) = started.map(|_| ()).or_else(|error| if error.message.contains("already running") { Ok(()) } else { Err(error) }) {
                    let _ = checkout.command().args(["config", "--unset", "core.fsmonitor"]).run().await;
                    checkout.reload_config().await?;
                    return Err(GitError::general(format!("Git's file monitor didn't start: {}", error.message)));
                }
                index.push("--fsmonitor");
            }
            checkout.reload_config().await?;
            if index.len() > 1 {
                checkout.command().args(index).run().await?;
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::status::Section;
    use crate::testing::TestRepo;
    use crate::Checkout;

    #[tokio::test]
    async fn edits_still_show_once_the_speedups_are_on() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        assert!(checkout.speedups().await.any_left());

        checkout.turn_on_speedups().await.unwrap();
        let on = checkout.speedups().await;
        assert!(on.untracked_cache);
        assert_ne!(on.file_monitor, Some(false));
        assert!(!on.any_left());

        repo.write("a.txt", "changed\n");
        repo.write("new/b.txt", "b\n");
        let listed: Vec<String> = checkout.refresh().await.unwrap().rows(Section::All, 0, usize::MAX).map(|entry| String::from_utf8_lossy(entry.path).into_owned()).collect();
        let _ = repo.command().args(["fsmonitor--daemon", "stop"]).run().await;
        assert_eq!(listed, ["a.txt", "new/b.txt"]);
    }
}
