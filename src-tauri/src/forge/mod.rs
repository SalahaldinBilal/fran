//! Platforms that host repositories. Everything behind `Forge` is per platform, GitHub is the only one so far.

pub mod accounts;
pub mod avatars;
pub mod change_commands;
pub mod changes;
pub mod commands;
pub mod github;
mod github_changes;
mod github_runs;
mod http;
pub mod notifications;
pub mod run_commands;
pub mod runs;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::git_store::plain_remote;
use accounts::{AccountsFile, ForgeAccount};
use changes::{
    ChangeEdit, ChangeFilter, ChangeRequest, ChangeRequestDetail, Check, CommentKind, ForgeComment, Label, MergeMethod, MergeRequest, NewChangeRequest, Rerun, ReviewDraft, ReviewThread,
};
use notifications::NotificationPage;
use runs::{RunDetail, RunFilter, RunPage, StepLog, Workflow, WorkflowFile};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeKind {
    Github,
}

/// What a forge has, so the window shows what's there without asking which forge it is.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub device_sign_in: bool,
    pub forks: bool,
    pub branch_rules: bool,
    pub avatars: bool,
    pub change_requests: bool,
    pub auto_merge: bool,
    pub check_logs: bool,
    pub runs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeUser {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    /// What commits can name them by. Only known in a repository's list of people.
    pub email: Option<String>,
}

/// A repository on a forge, as its lists show it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepo {
    pub owner: String,
    pub name: String,
    pub description: Option<String>,
    pub private: bool,
    pub fork: bool,
    pub clone_url: String,
    pub ssh_url: String,
    pub web_url: String,
    /// Milliseconds since 1970.
    pub pushed_at: Option<i64>,
}

/// Owner and name, as a remote's address names them. The owner can be a path of nested groups, as on GitLab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRepo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub private: bool,
    /// An organization, or None for the account itself.
    #[serde(default)]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub open: bool,
    pub change_request: bool,
}

/// What the account may do on a branch.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchAccess {
    pub can_push: bool,
    pub protected: bool,
    pub needs_change_request: bool,
    /// The repository this one is a fork of.
    pub parent: Option<RepoRef>,
}

#[async_trait]
pub trait Forge: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    async fn viewer(&self) -> AppResult<ForgeUser>;
    /// What the account's commits are made with.
    async fn commit_email(&self) -> AppResult<String>;
    /// Organizations the account can make repositories in.
    async fn owners(&self) -> AppResult<Vec<String>>;
    async fn repositories(&self) -> AppResult<Vec<ForgeRepo>>;
    async fn create_repository(&self, new: &NewRepo) -> AppResult<ForgeRepo>;
    async fn fork(&self, repo: &RepoRef) -> AppResult<ForgeRepo>;
    async fn issues(&self, repo: &RepoRef) -> AppResult<Vec<Issue>>;
    async fn people(&self, repo: &RepoRef) -> AppResult<Vec<ForgeUser>>;
    async fn branch_access(&self, repo: &RepoRef, branch: &str) -> AppResult<BranchAccess>;

    /// The ref a change request's head can be fetched from, like `refs/pull/12/head`.
    fn head_ref(&self, number: u64) -> String;
    /// Where a repository keeps the description a new change request starts with, first match wins.
    fn template_paths(&self) -> &'static [&'static str];
    /// Newest change first. `text` narrows it like the forge's own search.
    async fn change_requests(&self, repo: &RepoRef, filter: ChangeFilter, text: &str) -> AppResult<Vec<ChangeRequest>>;
    /// The open one whose head is this branch, of this repository or a fork owned by `head_owner`.
    async fn change_request_for_branch(&self, repo: &RepoRef, head_owner: &str, branch: &str) -> AppResult<Option<ChangeRequest>>;
    async fn change_request(&self, repo: &RepoRef, number: u64) -> AppResult<ChangeRequestDetail>;
    async fn review_threads(&self, repo: &RepoRef, number: u64) -> AppResult<Vec<ReviewThread>>;
    async fn checks(&self, repo: &RepoRef, commit: &str) -> AppResult<Vec<Check>>;
    /// A job's whole log, plain text.
    async fn check_log(&self, repo: &RepoRef, job: u64) -> AppResult<String>;
    async fn rerun(&self, repo: &RepoRef, rerun: Rerun) -> AppResult<()>;
    async fn create_change_request(&self, repo: &RepoRef, new: &NewChangeRequest) -> AppResult<ChangeRequest>;
    async fn edit_change_request(&self, repo: &RepoRef, number: u64, edit: &ChangeEdit) -> AppResult<()>;
    /// `id` is the forge's own id of the change request, from its detail.
    async fn set_draft(&self, id: &str, draft: bool) -> AppResult<()>;
    async fn merge(&self, repo: &RepoRef, number: u64, merge: &MergeRequest) -> AppResult<()>;
    /// None turns auto merge off.
    async fn set_auto_merge(&self, id: &str, method: Option<MergeMethod>) -> AppResult<()>;
    /// Brings the base's new commits into the head, refused when the head moved from `head`.
    async fn update_branch(&self, repo: &RepoRef, number: u64, head: &str) -> AppResult<()>;
    async fn delete_branch(&self, repo: &RepoRef, branch: &str) -> AppResult<()>;
    async fn labels(&self, repo: &RepoRef) -> AppResult<Vec<Label>>;
    async fn set_labels(&self, repo: &RepoRef, number: u64, labels: &[String]) -> AppResult<()>;
    async fn request_reviewers(&self, repo: &RepoRef, number: u64, add: &[String], remove: &[String]) -> AppResult<()>;
    async fn comment(&self, repo: &RepoRef, number: u64, body: &str) -> AppResult<ForgeComment>;
    async fn reply(&self, repo: &RepoRef, number: u64, to: u64, body: &str) -> AppResult<ForgeComment>;
    async fn edit_comment(&self, repo: &RepoRef, kind: CommentKind, id: u64, body: &str) -> AppResult<()>;
    async fn delete_comment(&self, repo: &RepoRef, kind: CommentKind, id: u64) -> AppResult<()>;
    /// `id` is the forge's own id of the thread.
    async fn resolve_thread(&self, id: &str, resolved: bool) -> AppResult<()>;
    async fn submit_review(&self, repo: &RepoRef, number: u64, review: &ReviewDraft) -> AppResult<()>;
    /// What changed since `since`, the value the last page gave. The page says when to ask again.
    async fn notifications(&self, since: Option<&str>) -> AppResult<NotificationPage>;
    /// Bytes of a picture a description or comment shows, only from hosts this forge serves pictures from.
    async fn picture(&self, url: &str) -> AppResult<Option<(String, Vec<u8>)>>;
    /// Adds an SSH public key the account signs commits with, so the forge shows them as verified.
    async fn add_signing_key(&self, title: &str, public_key: &str) -> AppResult<SigningKeyAdded>;

    async fn workflows(&self, repo: &RepoRef) -> AppResult<Vec<Workflow>>;
    /// Newest first. `page` counts from 1.
    async fn runs(&self, repo: &RepoRef, filter: &RunFilter, page: u32) -> AppResult<RunPage>;
    async fn run(&self, repo: &RepoRef, id: u64) -> AppResult<RunDetail>;
    async fn cancel_run(&self, repo: &RepoRef, id: u64) -> AppResult<()>;
    async fn step_log(&self, repo: &RepoRef, job: u64, step: u32) -> AppResult<StepLog>;
    /// The workflow file as it is at `reference`.
    async fn workflow_file(&self, repo: &RepoRef, path: &str, reference: &str) -> AppResult<WorkflowFile>;
    async fn start_workflow(&self, repo: &RepoRef, workflow: u64, reference: &str, inputs: &HashMap<String, String>) -> AppResult<()>;
    async fn save_artifact(&self, repo: &RepoRef, id: u64, to: &Path) -> AppResult<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SigningKeyAdded {
    Added,
    AlreadyThere,
}

/// The host part of a remote's address, lower case and without a port.
pub fn host_of(url: &str) -> Option<String> {
    plain_remote(url).and_then(|plain| plain.split_once('/').map(|(host, _)| host.to_string()))
}

/// Owner and name from a remote's address: the last part is the name, everything before it the owner.
pub fn repo_ref(url: &str) -> Option<RepoRef> {
    let plain = plain_remote(url)?;
    let (_, path) = plain.split_once('/')?;
    let (owner, name) = path.rsplit_once('/')?;
    (!owner.is_empty() && !name.is_empty()).then(|| RepoRef { owner: owner.to_string(), name: name.to_string() })
}

/// Which forge a host is: a known public one, else the host of a saved account.
pub fn kind_of(host: &str, accounts: &AccountsFile) -> Option<ForgeKind> {
    if host == github::PUBLIC_HOST {
        return Some(ForgeKind::Github);
    }
    accounts.accounts.iter().find(|account| account.host == host).map(|account| account.kind)
}

/// The account a repository's remote signs in with: the one picked for it, else the first one for its host.
pub fn account_for<'a>(accounts: &'a AccountsFile, host: &str, picked: Option<&str>) -> Option<&'a ForgeAccount> {
    let on_host = |account: &&ForgeAccount| account.host == host;
    picked.and_then(|id| accounts.accounts.iter().filter(on_host).find(|account| account.id == id)).or_else(|| accounts.accounts.iter().find(on_host))
}
