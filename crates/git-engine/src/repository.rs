//! What the repository settings dialog changes: remotes, the author for this repository and the root `.gitignore`.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::remotes::{Remote, checked_url, remote_name};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySettings {
    pub remotes: Vec<Remote>,
    /// The root `.gitignore` with `\n` line ends, empty when there's none.
    pub ignore: String,
    /// Set in this repository's own config. None uses the global one.
    pub author_name: Option<String>,
    pub author_email: Option<String>,
    /// What applies without the repository's own, shown when it's empty.
    pub global_name: Option<String>,
    pub global_email: Option<String>,
}

/// An http address without a login in it, since passwords in remote addresses end up in plain text in the config.
/// Other addresses keep their user, which SSH needs (`git@host:team/app`).
pub fn without_login(url: &str) -> String {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return url.to_string();
    }
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..host_end].rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

fn checked_remote_url(url: &str) -> GitResult<String> {
    Ok(without_login(checked_url(url)?))
}

impl Checkout {
    fn ignore_path(&self) -> PathBuf {
        self.root().join(".gitignore")
    }

    async fn config_value(&self, scope: &str, name: &str) -> Option<String> {
        let text = self.command().args(["config", scope, "--get", name]).background().text().await.ok()?;
        let value = text.trim_end_matches(['\r', '\n']).to_string();
        (!value.is_empty()).then_some(value)
    }

    /// Whether the repository's own config names an author.
    pub async fn has_own_author(&self) -> bool {
        let (name, email) = tokio::join!(self.config_value("--local", "user.name"), self.config_value("--local", "user.email"));
        name.is_some() || email.is_some()
    }

    pub async fn repository_settings(&self) -> GitResult<RepositorySettings> {
        let ignore = match crate::fs::read_to_string(self.ignore_path()) {
            Ok(text) => text.replace("\r\n", "\n"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(GitError::general(format!("The .gitignore couldn't be read: {error}"))),
        };
        let (author_name, author_email, global_name, global_email) = tokio::join!(
            self.config_value("--local", "user.name"),
            self.config_value("--local", "user.email"),
            self.config_value("--global", "user.name"),
            self.config_value("--global", "user.email"),
        );
        Ok(RepositorySettings { remotes: self.remotes(), ignore, author_name, author_email, global_name, global_email })
    }

    /// Changes the config in the write turn, then reads it again so the next read sees it.
    async fn change_config(self: &Arc<Self>, args: Vec<String>) -> GitResult<()> {
        self.write(move |checkout| async move {
            let result = checkout.command().args(args).run().await;
            checkout.reload_config().await?;
            result.map(|_| ())
        })
        .await
    }

    pub async fn add_remote(self: &Arc<Self>, name: &str, url: &str) -> GitResult<()> {
        let name = remote_name(name.trim())?.to_string();
        let url = checked_remote_url(url)?;
        self.change_config(vec!["remote".into(), "add".into(), "--end-of-options".into(), name, url]).await
    }

    /// Git moves the remote's branches and what local branches follow along with it.
    pub async fn rename_remote(self: &Arc<Self>, from: &str, to: &str) -> GitResult<()> {
        let from = remote_name(from)?.to_string();
        let to = remote_name(to.trim())?.to_string();
        self.change_config(vec!["remote".into(), "rename".into(), "--end-of-options".into(), from, to]).await
    }

    pub async fn set_remote_url(self: &Arc<Self>, name: &str, url: &str) -> GitResult<()> {
        let name = remote_name(name)?.to_string();
        let url = checked_remote_url(url)?;
        self.change_config(vec!["remote".into(), "set-url".into(), "--end-of-options".into(), name, url]).await
    }

    /// The branch pulls from and pushes to its own name on `remote` from now on, like after forking the repository.
    pub async fn follow_remote(self: &Arc<Self>, branch: &str, remote: &str) -> GitResult<()> {
        let remote = remote_name(remote)?.to_string();
        if branch.is_empty() || branch.starts_with('-') || branch.chars().any(|character| character.is_control() || character == ' ') {
            return Err(GitError::general("That branch name can't be followed"));
        }
        let (key, merge) = (format!("branch.{branch}.remote"), format!("branch.{branch}.merge"));
        self.change_config(vec!["config".into(), "--local".into(), key, remote]).await?;
        self.change_config(vec!["config".into(), "--local".into(), merge, format!("refs/heads/{branch}")]).await
    }

    /// Takes its remote branches with it. Local branches stay.
    pub async fn remove_remote(self: &Arc<Self>, name: &str) -> GitResult<()> {
        let name = remote_name(name)?.to_string();
        self.change_config(vec!["remote".into(), "remove".into(), "--end-of-options".into(), name]).await
    }

    /// Empty or None takes the repository's own value out, so the global one applies again.
    pub async fn set_author(self: &Arc<Self>, name: Option<String>, email: Option<String>) -> GitResult<()> {
        let clean = |value: Option<String>| value.map(|value| value.trim().to_string()).filter(|value| !value.is_empty());
        let (name, email) = (clean(name), clean(email));
        if [&name, &email].into_iter().flatten().any(|value| value.chars().any(char::is_control)) {
            return Err(GitError::general("A name or email can't have line breaks in it"));
        }
        self.write(move |checkout| async move {
            for (key, value) in [("user.name", name), ("user.email", email)] {
                let command = checkout.command().args(["config", "--local"]);
                let result = match value {
                    Some(value) => command.args(["--replace-all", key]).arg(value).run().await.map(|_| ()),
                    // Git says 5 when there was nothing to take out.
                    None => match command.args(["--unset-all", key]).run().await {
                        Err(error) if error.message.contains("exit code 5") => Ok(()),
                        other => other.map(|_| ()),
                    },
                };
                if let Err(error) = result {
                    checkout.reload_config().await?;
                    return Err(error);
                }
            }
            checkout.reload_config().await
        })
        .await
    }

    /// Writes the root `.gitignore`, with the line ends the file already had. A link is refused, since writing through
    /// it would change a file outside the repository.
    pub fn save_ignore(&self, text: &str) -> GitResult<()> {
        let path = self.ignore_path();
        let existing = match crate::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_symlink() => return Err(GitError::general("The .gitignore is a link, so Fran leaves it alone")),
            Ok(_) => Some(crate::fs::read(&path)?),
            Err(_) => None,
        };
        if existing.is_none() && text.is_empty() {
            return Ok(());
        }
        let crlf = existing.as_deref().is_some_and(|bytes| bytes.windows(2).any(|pair| pair == b"\r\n"));
        let text = if crlf { text.replace("\r\n", "\n").replace('\n', "\r\n") } else { text.to_string() };
        crate::fs::write(&path, text).map_err(|error| GitError::general(format!("The .gitignore couldn't be saved: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    #[test]
    fn a_password_in_an_http_address_is_never_saved_but_an_ssh_user_stays() {
        assert_eq!(without_login("https://me:ghp_secret@github.com/team/app.git"), "https://github.com/team/app.git");
        assert_eq!(without_login("http://token@git.local:8080/a?x=@b"), "http://git.local:8080/a?x=@b");
        assert_eq!(without_login("ssh://git@host:22/team/app.git"), "ssh://git@host:22/team/app.git");
        assert_eq!(without_login("git@github.com:team/app.git"), "git@github.com:team/app.git");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renaming_a_remote_keeps_what_the_branch_follows_and_removing_it_leaves_the_branch() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();

        checkout.add_remote("origin", "https://me:secret@example.com/app.git").await.unwrap();
        assert_eq!(repo.git(&["config", "remote.origin.url"]).await.trim(), "https://example.com/app.git");
        assert!(checkout.add_remote("--upload-pack=x", "https://example.com/x.git").await.is_err());
        assert!(checkout.add_remote("other", "ext::sh -c touch% /tmp/pwned").await.is_err());
        repo.git(&["config", "branch.main.remote", "origin"]).await;
        repo.git(&["config", "branch.main.merge", "refs/heads/main"]).await;

        checkout.rename_remote("origin", "upstream").await.unwrap();
        assert_eq!(repo.git(&["config", "branch.main.remote"]).await.trim(), "upstream");
        assert_eq!(checkout.remotes().iter().map(|remote| remote.name.as_str()).collect::<Vec<_>>(), ["upstream"], "the cached config is read again");

        checkout.set_remote_url("upstream", "git@example.com:team/app.git").await.unwrap();
        assert_eq!(checkout.remotes()[0].url, "git@example.com:team/app.git");
        checkout.remove_remote("upstream").await.unwrap();
        assert!(checkout.remotes().is_empty());
        assert_eq!(repo.git(&["branch", "--show-current"]).await.trim(), "main");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_author_for_one_repository_is_set_and_taken_out_again() {
        let repo = TestRepo::new().await;
        repo.git(&["config", "--unset", "user.name"]).await;
        repo.git(&["config", "--unset", "user.email"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        assert_eq!(checkout.repository_settings().await.unwrap().author_name, None);

        checkout.set_author(Some(" Work Me ".into()), Some("me@work.example".into())).await.unwrap();
        let settings = checkout.repository_settings().await.unwrap();
        assert_eq!((settings.author_name.as_deref(), settings.author_email.as_deref()), (Some("Work Me"), Some("me@work.example")));
        assert_eq!(checkout.config().text("user.name"), Some("Work Me"));

        checkout.set_author(Some(String::new()), None).await.unwrap();
        let settings = checkout.repository_settings().await.unwrap();
        assert_eq!((settings.author_name, settings.author_email), (None, None));
        assert!(checkout.set_author(Some("a\nb".into()), None).await.is_err());
    }

    #[tokio::test]
    async fn the_gitignore_keeps_its_windows_line_ends() {
        let repo = TestRepo::new().await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.save_ignore("").unwrap();
        assert!(!repo.dir().join(".gitignore").exists(), "nothing typed makes no file");

        repo.write(".gitignore", "target/\r\n");
        assert_eq!(checkout.repository_settings().await.unwrap().ignore, "target/\n");
        checkout.save_ignore("target/\nnode_modules/\n").unwrap();
        assert_eq!(std::fs::read_to_string(repo.dir().join(".gitignore")).unwrap(), "target/\r\nnode_modules/\r\n");
    }
}
