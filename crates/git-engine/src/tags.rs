//! Tags: listing, making, deleting, and sending them to a remote or taking them off it.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::remotes::{Asking, Progress, remote_name};
use crate::undo::Step;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInfo {
    /// Without `refs/tags/`.
    pub name: String,
    /// The commit it ends at, also through an annotated tag. None for a tag of something else, like a tree.
    pub commit: Option<String>,
    pub annotated: bool,
    /// The tag's own message for an annotated one, the commit's subject otherwise.
    pub subject: String,
    /// When the tag was made, or for a plain one when its commit was. Seconds since 1970.
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tags {
    pub tags: Vec<TagInfo>,
    /// `tag.gpgSign`, what a new tag starts with.
    pub sign_by_default: bool,
}

/// A tag as it was, to make it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub name: String,
    /// What the ref points at: the tag object of an annotated tag, the commit of a plain one.
    pub object: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTag {
    pub name: String,
    pub commit: String,
    /// Makes it an annotated tag.
    pub message: Option<String>,
    /// Signed with the user's own key, which makes it annotated too.
    #[serde(default)]
    pub sign: bool,
}

fn parse_tag(line: &str) -> Option<TagInfo> {
    let mut parts = line.split('\0');
    let name = parts.next()?.strip_prefix("refs/tags/")?.to_string();
    let object = parts.next()?;
    let kind = parts.next()?;
    let peeled = parts.next()?;
    let peeled_kind = parts.next()?;
    let created_at = parts.next()?.parse().unwrap_or(0);
    let subject = parts.next()?.to_string();
    let annotated = kind == "tag";
    let commit = match (kind, peeled_kind) {
        ("commit", _) => Some(object.to_string()),
        ("tag", "commit") => Some(peeled.to_string()),
        _ => None,
    };
    Some(TagInfo { name, commit, annotated, subject, created_at })
}

/// `*objectname` peels one level only, so a tag of a tag is peeled by `commit_of`.
fn peeled_further(line: &str) -> Option<String> {
    let mut parts = line.split('\0');
    let name = parts.next()?.strip_prefix("refs/tags/")?;
    let kinds = (parts.nth(1)?, parts.nth(1)?);
    (kinds == ("tag", "tag")).then(|| name.to_string())
}

/// The names in `ls-remote --tags --refs` output, `<id>\trefs/tags/<name>` a line.
fn parse_remote_tags(output: &[u8]) -> BTreeSet<String> {
    String::from_utf8_lossy(output).lines().filter_map(|line| line.split_once('\t')?.1.strip_prefix("refs/tags/").map(str::to_string)).collect()
}

fn checked_commit(commit: &str) -> GitResult<&str> {
    if commit.len() < 4 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GitError::general(format!("\"{commit}\" isn't a commit id")));
    }
    Ok(commit)
}

impl Checkout {
    /// Newest first.
    pub async fn tags(&self) -> GitResult<Tags> {
        const FORMAT: &str = "%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)%00%(creatordate:unix)%00%(contents:subject)";
        let output = self.command().args(["for-each-ref", "--format", FORMAT, "refs/tags"]).background().text().await?;
        let mut tags: Vec<TagInfo> = output.lines().filter_map(parse_tag).collect();
        for name in output.lines().filter_map(peeled_further) {
            let commit = self.commit_of(&format!("refs/tags/{name}")).await;
            if let Some(tag) = tags.iter_mut().find(|tag| tag.name == name) {
                tag.commit = commit;
            }
        }
        tags.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.name.cmp(&b.name)));
        let sign_by_default = self.config().bool("tag.gpgsign").unwrap_or(false);
        Ok(Tags { tags, sign_by_default })
    }

    /// Names come from people, so one git would read as an option, or that isn't a valid ref, is refused.
    async fn checked_tag_name(&self, name: &str) -> GitResult<String> {
        let name = name.trim();
        let refused = || GitError::general(format!("\"{name}\" can't be a tag name"));
        if name.is_empty() || name.starts_with('-') {
            return Err(refused());
        }
        self.command().args(["check-ref-format"]).arg(format!("refs/tags/{name}")).run().await.map_err(|_| refused())?;
        Ok(name.to_string())
    }

    pub(crate) async fn tag_as_it_is(&self, name: &str) -> GitResult<Tag> {
        let object = self.command().args(["rev-parse", "--verify", "--quiet", "--end-of-options"]).arg(format!("refs/tags/{name}")).text().await;
        let object = object.ok().map(|text| text.trim().to_string()).filter(|object| !object.is_empty());
        let object = object.ok_or_else(|| GitError::general(format!("There's no tag called {name}")))?;
        Ok(Tag { name: name.to_string(), object })
    }

    pub(crate) async fn make_tag(&self, tag: &Tag) -> GitResult<()> {
        // An empty old value makes git refuse when there's a tag with that name again.
        self.command().args(["update-ref", "-m", "Fran: undo"]).arg(format!("refs/tags/{}", tag.name)).arg(&tag.object).arg("").run().await?;
        Ok(())
    }

    /// Refused when the tag points somewhere else since.
    pub(crate) async fn delete_unmoved_tag(&self, tag: &Tag) -> GitResult<()> {
        let reference = format!("refs/tags/{}", tag.name);
        self.command().args(["update-ref", "-m", "Fran: undo", "-d"]).arg(&reference).arg(&tag.object).run().await.map_err(|_| GitError::general(format!("{} changed since, so this would throw that away", tag.name)))?;
        Ok(())
    }

    pub async fn create_tag(self: &Arc<Self>, new: NewTag) -> GitResult<Step> {
        let name = self.checked_tag_name(&new.name).await?;
        let commit = checked_commit(&new.commit)?.to_string();
        let message = new.message.map(|message| message.trim().to_string()).filter(|message| !message.is_empty());
        if new.sign && message.is_none() {
            return Err(GitError::general("A signed tag needs a message"));
        }
        self.write(move |checkout| async move {
            let mut command = checkout.command().arg("tag");
            command = match (&message, new.sign) {
                (Some(message), true) => command.args(["--sign", "--cleanup=strip", "--file=-"]).stdin(message.clone().into_bytes()),
                (Some(message), false) => command.args(["--annotate", "--no-sign", "--cleanup=strip", "--file=-"]).stdin(message.clone().into_bytes()),
                (None, _) => command.arg("--no-sign"),
            };
            command.args(["--end-of-options", &name, &commit]).run().await?;
            Ok(Step::MakeTag { tag: checkout.tag_as_it_is(&name).await? })
        })
        .await
    }

    pub async fn delete_tag(self: &Arc<Self>, name: String) -> GitResult<Step> {
        let name = self.checked_tag_name(&name).await?;
        self.write(move |checkout| async move {
            let tag = checkout.tag_as_it_is(&name).await?;
            checkout.delete_unmoved_tag(&tag).await?;
            Ok(Step::DeleteTag { tag })
        })
        .await
    }

    /// One tag, or every tag when `name` is None. A tag the remote has pointing elsewhere is refused by git.
    pub async fn push_tags(self: &Arc<Self>, remote: &str, name: Option<String>, asking: Asking, progress: impl FnMut(Progress) + Send + 'static) -> GitResult<()> {
        let command = self.network("push", &asking, progress).args(["--end-of-options", remote_name(remote)?]);
        let command = match name {
            Some(name) => {
                let name = self.checked_tag_name(&name).await?;
                command.arg(format!("refs/tags/{name}:refs/tags/{name}"))
            }
            None => command.arg("refs/tags/*:refs/tags/*"),
        };
        let result = self.talk_to_remote(command, asking.cancel.clone()).await;
        drop(asking);
        result
    }

    /// Takes the tag off the remote. The local tag stays.
    /// The names of the tags the remote has. Changes nothing here.
    pub async fn remote_tags(self: &Arc<Self>, remote: &str, asking: Asking) -> GitResult<BTreeSet<String>> {
        let command = asking.apply(self.command().args(["ls-remote", "--tags", "--refs", "--end-of-options", remote_name(remote)?])).limit(16 * 1024 * 1024).background();
        let output = command.run_unless(asking.cancel.as_ref()).await;
        drop(asking);
        Ok(parse_remote_tags(&output?.stdout))
    }

    pub async fn delete_remote_tag(self: &Arc<Self>, remote: &str, name: String, asking: Asking) -> GitResult<()> {
        let name = self.checked_tag_name(&name).await?;
        let command = self.network("push", &asking, |_| {}).args(["--end-of-options", remote_name(remote)?]).arg(format!(":refs/tags/{name}"));
        let result = self.talk_to_remote(command, asking.cancel.clone()).await;
        drop(asking);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discarded::Discarded;
    use crate::remotes::PushOptions;
    use crate::testing::TestRepo;

    async fn open(repo: &TestRepo) -> Arc<Checkout> {
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        checkout
    }

    fn asking() -> Asking {
        Asking { session: None, interactive: true, cancel: None }
    }

    #[tokio::test]
    async fn plain_and_annotated_tags_are_listed_with_their_commit_and_deleted_ones_come_back_on_undo() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let first = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        repo.write("a.txt", "b\n");
        repo.commit_all("second").await;
        let second = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        let checkout = open(&repo).await;
        let kept = Arc::new(Discarded::new(repo.folder().join("kept")));

        checkout.create_tag(NewTag { name: "v1".into(), commit: first.clone(), message: None, sign: false }).await.unwrap();
        let made = checkout.create_tag(NewTag { name: "v2".into(), commit: second.clone(), message: Some("Release two\n\nWith notes".into()), sign: false }).await.unwrap();
        // A tag of a tag ends at the same commit.
        repo.git(&["tag", "--annotate", "--message", "pointer", "v2-again", "v2"]).await;
        let listed = checkout.tags().await.unwrap().tags;
        let found = |name: &str| listed.iter().find(|tag| tag.name == name).unwrap().clone();
        assert_eq!((found("v1").commit, found("v1").annotated, found("v1").subject), (Some(first.clone()), false, "first".to_string()));
        assert_eq!((found("v2").commit, found("v2").annotated, found("v2").subject), (Some(second.clone()), true, "Release two".to_string()));
        assert_eq!(found("v2-again").commit, Some(second.clone()));

        assert!(checkout.create_tag(NewTag { name: "v1".into(), commit: second.clone(), message: None, sign: false }).await.is_err(), "a tag that exists isn't moved");
        assert!(checkout.create_tag(NewTag { name: "--force".into(), commit: second.clone(), message: None, sign: false }).await.is_err());
        assert!(checkout.create_tag(NewTag { name: "two words".into(), commit: second.clone(), message: None, sign: false }).await.is_err());

        // Undoing the delete brings back the annotated tag itself, message and all.
        let deleted = checkout.delete_tag("v2".into()).await.unwrap();
        assert_eq!(deleted.label(), "deleting tag v2");
        assert!(repo.command().args(["rev-parse", "--verify", "--quiet", "refs/tags/v2"]).run().await.is_err());
        let (_, redo) = checkout.undo(deleted, kept.clone()).await.unwrap();
        assert_eq!(repo.git(&["tag", "--list", "--format=%(contents)", "v2"]).await.trim(), "Release two\n\nWith notes");
        checkout.undo(redo.unwrap(), kept.clone()).await.unwrap();
        assert!(repo.command().args(["rev-parse", "--verify", "--quiet", "refs/tags/v2"]).run().await.is_err());

        // Undoing a tag made here is refused once it was moved in a terminal.
        assert_eq!(made.label(), "creating tag v2");
        let v3 = checkout.create_tag(NewTag { name: "v3".into(), commit: first.clone(), message: None, sign: false }).await.unwrap();
        repo.git(&["tag", "--force", "v3", &second]).await;
        assert!(checkout.undo(v3, kept).await.is_err());
        assert_eq!(repo.git(&["rev-parse", "v3"]).await.trim(), second);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_tag_is_pushed_alone_or_with_all_others_and_taken_off_the_remote() {
        let repo = TestRepo::new().await;
        let remote = repo.folder().join("remote.git");
        repo.command_in(repo.folder()).args(["init", "--quiet", "--bare", "--initial-branch=main"]).arg(&remote).run().await.unwrap();
        repo.git(&["remote", "add", "origin", &remote.to_string_lossy()]).await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        let head = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        let checkout = open(&repo).await;
        checkout.create_tag(NewTag { name: "v1".into(), commit: head.clone(), message: None, sign: false }).await.unwrap();
        // Annotated, which `ls-remote` would list twice without `--refs`, once as `v2^{}`.
        checkout.create_tag(NewTag { name: "v2".into(), commit: head.clone(), message: Some("Two".into()), sign: false }).await.unwrap();
        let on_remote = || async { repo.command_in(repo.folder()).args(["--git-dir"]).arg(&remote).args(["tag", "--list"]).text().await.unwrap() };
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<BTreeSet<_>>();
        assert!(checkout.remote_tags("origin", asking()).await.unwrap().is_empty());

        checkout.push_tags("origin", Some("v1".into()), asking(), |_| {}).await.unwrap();
        assert_eq!(on_remote().await, "v1\n");
        assert_eq!(checkout.remote_tags("origin", asking()).await.unwrap(), names(&["v1"]));
        checkout.push_tags("origin", None, asking(), |_| {}).await.unwrap();
        assert_eq!(on_remote().await, "v1\nv2\n");
        assert_eq!(checkout.remote_tags("origin", asking()).await.unwrap(), names(&["v1", "v2"]));
        checkout.delete_remote_tag("origin", "v1".into(), asking()).await.unwrap();
        assert_eq!(on_remote().await, "v2\n");
        assert_eq!(checkout.remote_tags("origin", asking()).await.unwrap(), names(&["v2"]));
        assert!(checkout.remote_tags("--upload-pack=evil", asking()).await.is_err());
        assert!(checkout.tags().await.unwrap().tags.iter().any(|tag| tag.name == "v1"), "the local tag stays");
        assert!(checkout.push_tags("--upload-pack=evil", None, asking(), |_| {}).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_push_sends_new_tags_and_deletes_the_ones_deleted_here_with_the_branch() {
        let repo = TestRepo::new().await;
        let remote = repo.folder().join("remote.git");
        repo.command_in(repo.folder()).args(["init", "--quiet", "--bare", "--initial-branch=main"]).arg(&remote).run().await.unwrap();
        repo.git(&["remote", "add", "origin", &remote.to_string_lossy()]).await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["push", "--quiet", "--set-upstream", "origin", "main"]).await;
        repo.git(&["tag", "old"]).await;
        repo.git(&["push", "--quiet", "origin", "refs/tags/old"]).await;
        let checkout = open(&repo).await;
        let head = repo.git(&["rev-parse", "HEAD"]).await.trim().to_string();
        checkout.create_tag(NewTag { name: "new".into(), commit: head.clone(), message: None, sign: false }).await.unwrap();
        checkout.delete_tag("old".into()).await.unwrap();
        let on_remote = || async { repo.command_in(repo.folder()).args(["--git-dir"]).arg(&remote).args(["tag", "--list"]).text().await.unwrap() };

        // Nothing ahead on the branch, so only the tags change.
        let options = PushOptions { tags: vec!["new".into()], delete_tags: vec!["old".into()], ..Default::default() };
        checkout.push(options, asking(), |_| {}).await.unwrap();
        assert_eq!(on_remote().await, "new\n");

        repo.write("a.txt", "b\n");
        repo.commit_all("second").await;
        checkout.refresh().await.unwrap();
        // A name git would read as more than one tag is left out, and the branch still goes.
        let options = PushOptions { tags: vec!["*".into(), "a:b".into()], ..Default::default() };
        checkout.push(options, asking(), |_| {}).await.unwrap();
        assert_eq!(on_remote().await, "new\n");
        let pushed = repo.command_in(repo.folder()).args(["--git-dir"]).arg(&remote).args(["rev-parse", "main"]).text().await.unwrap();
        assert_eq!(pushed.trim(), repo.git(&["rev-parse", "HEAD"]).await.trim());
    }
}
