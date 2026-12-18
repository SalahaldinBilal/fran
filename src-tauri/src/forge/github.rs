//! GitHub and GitHub Enterprise Server.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Method, StatusCode, Url};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::changes::{
    ChangeEdit, ChangeFilter, ChangeRequest, ChangeRequestDetail, Check, CommentKind, ForgeComment, Label, MergeMethod, MergeRequest, NewChangeRequest, Rerun, ReviewDraft, ReviewThread,
};
use super::http::{Client, Failure, Kept};
use super::notifications::NotificationPage;
use super::runs::{RunDetail, RunFilter, RunPage, StepLog, Workflow, WorkflowFile};
use super::{BranchAccess, Capabilities, Forge, ForgeRepo, ForgeUser, Issue, NewRepo, RepoRef, SigningKeyAdded};
use crate::error::{AppError, AppResult, ErrorDetail};

pub const PUBLIC_HOST: &str = "github.com";
/// The OAuth app's client id, which isn't a secret. Only the device flow uses it, so there's no client secret.
pub const CLIENT_ID: &str = "Ov23liXvw3qoJLIBUtBf";
pub const SCOPES: &str = "repo workflow read:org notifications user:email write:ssh_signing_key";
const USER_AGENT: &str = "Fran";
const LIST_PAGES: usize = 10;
const PER_PAGE: &str = "per_page=100";
/// A new fork takes a moment before it can be pushed to. Two seconds apart, so a minute.
const FORK_READY_TRIES: usize = 30;

/// Where a GitHub's API and sign-in pages are.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub api: String,
    pub graphql: String,
    pub web: String,
}

impl Endpoints {
    pub fn for_host(host: &str) -> Self {
        if host == PUBLIC_HOST {
            Self { api: "https://api.github.com".to_string(), graphql: "https://api.github.com/graphql".to_string(), web: "https://github.com".to_string() }
        } else {
            Self { api: format!("https://{host}/api/v3"), graphql: format!("https://{host}/api/graphql"), web: format!("https://{host}") }
        }
    }
}

pub struct GitHub {
    pub(super) client: Client,
    pub(super) endpoints: Endpoints,
    pub(super) kept: Arc<Kept>,
    /// Names the account in a signed out error.
    account: Option<String>,
}

/// GitHub's ISO 8601 times (`2024-05-06T07:08:09Z`) as milliseconds since 1970.
pub fn iso_millis(text: &str) -> Option<i64> {
    let (date, time) = text.trim().trim_end_matches('Z').split_once('T')?;
    let mut date = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let time = time.split(['+', '.']).next()?;
    let mut time = time.splitn(3, ':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    let (year, month) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * month + 2) / 5 + day - 1;
    let of_era_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    let days = era * 146_097 + of_era_days - 719_468;
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000)
}

pub(super) fn text(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string)
}

fn repo_of(value: &Value) -> Option<ForgeRepo> {
    Some(ForgeRepo {
        owner: value.get("owner").and_then(|owner| text(owner, "login"))?,
        name: text(value, "name")?,
        description: text(value, "description"),
        private: value.get("private").and_then(Value::as_bool).unwrap_or(false),
        fork: value.get("fork").and_then(Value::as_bool).unwrap_or(false),
        clone_url: text(value, "clone_url")?,
        ssh_url: text(value, "ssh_url").unwrap_or_default(),
        web_url: text(value, "html_url").unwrap_or_default(),
        pushed_at: text(value, "pushed_at").and_then(|at| iso_millis(&at)),
    })
}

/// The primary email when the account shows it, else its noreply address, so "Keep my email addresses private" holds.
pub fn commit_email_of(user: &Value, emails: &[Value], host: &str) -> Option<String> {
    let primary = emails.iter().find(|email| email.get("primary").and_then(Value::as_bool) == Some(true));
    let public = primary.filter(|email| matches!(email.get("visibility").and_then(Value::as_str), Some("public") | None));
    if let Some(address) = public.and_then(|email| text(email, "email")) {
        return Some(address);
    }
    noreply_of(user, host)
}

fn noreply_of(user: &Value, host: &str) -> Option<String> {
    let id = user.get("id").and_then(Value::as_u64)?;
    Some(format!("{id}+{}@users.noreply.{host}", text(user, "login")?))
}

pub(super) fn user_of(value: &Value) -> Option<ForgeUser> {
    Some(ForgeUser { login: text(value, "login")?, name: text(value, "name"), avatar_url: text(value, "avatar_url"), email: None })
}

pub(super) fn segment(text: &str) -> String {
    let mut url = Url::parse("http://x/").expect("a fixed address");
    url.path_segments_mut().expect("an address with a path").push(text);
    url.path().trim_start_matches('/').to_string()
}

impl GitHub {
    pub fn new(endpoints: Endpoints, token: Option<Zeroizing<String>>, account: Option<String>, kept: Arc<Kept>) -> AppResult<Self> {
        let client = Client::new(token, account.clone().unwrap_or_default(), USER_AGENT)?;
        Ok(Self { client, endpoints, kept, account })
    }

    pub(super) fn api(&self, path: &str) -> String {
        format!("{}/{path}", self.endpoints.api.trim_end_matches('/'))
    }

    pub(super) fn repo_path(repo: &RepoRef) -> String {
        format!("repos/{}/{}", segment(&repo.owner), segment(&repo.name))
    }

    pub(super) fn failed(&self, failure: Failure) -> AppError {
        match failure.status {
            StatusCode::UNAUTHORIZED => AppError::new(
                "GitHub didn't accept this account's token. Sign in again.",
                ErrorDetail::ForgeSignedOut { account: self.account.clone().unwrap_or_default() },
            ),
            StatusCode::TOO_MANY_REQUESTS => AppError::general(match failure.reset {
                Some(reset) => format!("GitHub is limiting requests from this account. Try again in {} minutes.", ((reset - now_seconds()).max(60) + 59) / 60),
                None => "GitHub is limiting requests from this account. Try again in a few minutes.".to_string(),
            }),
            StatusCode::BAD_GATEWAY if failure.message.is_some() => AppError::general(format!("Couldn't reach GitHub: {}", failure.message.unwrap_or_default())),
            status => AppError::general(failure.message.map(|message| format!("GitHub: {message}")).unwrap_or_else(|| format!("GitHub answered with HTTP {status}"))),
        }
    }

    pub(super) async fn get(&self, path: &str) -> AppResult<Value> {
        self.client.send(&self.kept, Method::GET, &self.api(path), None).await.map(|page| page.body).map_err(|failure| self.failed(failure))
    }

    pub(super) async fn list(&self, path: &str) -> AppResult<Vec<Value>> {
        self.client.all(&self.kept, &self.api(path), LIST_PAGES).await.map_err(|failure| self.failed(failure))
    }

    pub(super) async fn post(&self, path: &str, body: &Value) -> AppResult<Value> {
        self.client.send(&self.kept, Method::POST, &self.api(path), Some(body)).await.map(|page| page.body).map_err(|failure| self.failed(failure))
    }

    pub(super) async fn call(&self, method: Method, path: &str, body: Option<&Value>) -> AppResult<Value> {
        self.client.send(&Kept::default(), method, &self.api(path), body).await.map(|page| page.body).map_err(|failure| self.failed(failure))
    }

    pub(super) async fn graphql(&self, query: &str, variables: Value) -> AppResult<Value> {
        self.client.graphql(&self.endpoints.graphql, query, variables).await.map_err(|failure| self.failed(failure))
    }

    pub(super) fn host(&self) -> String {
        Url::parse(&self.endpoints.web).ok().and_then(|url| url.host_str().map(str::to_lowercase)).unwrap_or_default()
    }
}

/// The type and key of an OpenSSH public key, without its comment, which GitHub drops.
fn key_parts(key: &str) -> String {
    key.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or_default()
}

#[async_trait]
impl Forge for GitHub {
    fn capabilities(&self) -> Capabilities {
        Capabilities { device_sign_in: !CLIENT_ID.is_empty(), forks: true, branch_rules: true, avatars: true, change_requests: true, auto_merge: true, check_logs: true, runs: true }
    }

    fn head_ref(&self, number: u64) -> String {
        format!("refs/pull/{number}/head")
    }

    fn template_paths(&self) -> &'static [&'static str] {
        &[
            ".github/pull_request_template.md",
            ".github/PULL_REQUEST_TEMPLATE.md",
            "pull_request_template.md",
            "PULL_REQUEST_TEMPLATE.md",
            "docs/pull_request_template.md",
            "docs/PULL_REQUEST_TEMPLATE.md",
        ]
    }

    async fn change_requests(&self, repo: &RepoRef, filter: ChangeFilter, text: &str) -> AppResult<Vec<ChangeRequest>> {
        self.list_changes(repo, filter, text).await
    }

    async fn change_request_for_branch(&self, repo: &RepoRef, head_owner: &str, branch: &str) -> AppResult<Option<ChangeRequest>> {
        self.change_for_branch(repo, head_owner, branch).await
    }

    async fn change_request(&self, repo: &RepoRef, number: u64) -> AppResult<ChangeRequestDetail> {
        self.change_detail(repo, number).await
    }

    async fn review_threads(&self, repo: &RepoRef, number: u64) -> AppResult<Vec<ReviewThread>> {
        self.threads(repo, number).await
    }

    async fn checks(&self, repo: &RepoRef, commit: &str) -> AppResult<Vec<Check>> {
        self.commit_checks(repo, commit).await
    }

    async fn check_log(&self, repo: &RepoRef, job: u64) -> AppResult<String> {
        self.job_log(repo, job).await
    }

    async fn rerun(&self, repo: &RepoRef, rerun: Rerun) -> AppResult<()> {
        let path = match rerun {
            Rerun::Job(job) => format!("{}/actions/jobs/{job}/rerun", Self::repo_path(repo)),
            Rerun::FailedJobs(run) => format!("{}/actions/runs/{run}/rerun-failed-jobs", Self::repo_path(repo)),
            Rerun::Run(run) => format!("{}/actions/runs/{run}/rerun", Self::repo_path(repo)),
        };
        self.call(Method::POST, &path, Some(&json!({}))).await.map(|_| ())
    }

    async fn create_change_request(&self, repo: &RepoRef, new: &NewChangeRequest) -> AppResult<ChangeRequest> {
        self.create_change(repo, new).await
    }

    async fn edit_change_request(&self, repo: &RepoRef, number: u64, edit: &ChangeEdit) -> AppResult<()> {
        self.edit_change(repo, number, edit).await
    }

    async fn set_draft(&self, id: &str, draft: bool) -> AppResult<()> {
        self.draft(id, draft).await
    }

    async fn merge(&self, repo: &RepoRef, number: u64, merge: &MergeRequest) -> AppResult<()> {
        self.merge_change(repo, number, merge).await
    }

    async fn set_auto_merge(&self, id: &str, method: Option<MergeMethod>) -> AppResult<()> {
        self.auto_merge(id, method).await
    }

    async fn update_branch(&self, repo: &RepoRef, number: u64, head: &str) -> AppResult<()> {
        let path = format!("{}/pulls/{number}/update-branch", Self::repo_path(repo));
        self.call(Method::PUT, &path, Some(&json!({ "expected_head_sha": head }))).await.map(|_| ())
    }

    async fn delete_branch(&self, repo: &RepoRef, branch: &str) -> AppResult<()> {
        let path = format!("{}/git/refs/heads/{}", Self::repo_path(repo), branch.split('/').map(segment).collect::<Vec<_>>().join("/"));
        self.call(Method::DELETE, &path, None).await.map(|_| ())
    }

    async fn labels(&self, repo: &RepoRef) -> AppResult<Vec<Label>> {
        let found = self.list(&format!("{}/labels?{PER_PAGE}", Self::repo_path(repo))).await?;
        Ok(found.iter().filter_map(|label| Some(Label { name: text(label, "name")?, color: text(label, "color").unwrap_or_default() })).collect())
    }

    async fn set_labels(&self, repo: &RepoRef, number: u64, labels: &[String]) -> AppResult<()> {
        let path = format!("{}/issues/{number}/labels", Self::repo_path(repo));
        self.call(Method::PUT, &path, Some(&json!({ "labels": labels }))).await.map(|_| ())
    }

    async fn request_reviewers(&self, repo: &RepoRef, number: u64, add: &[String], remove: &[String]) -> AppResult<()> {
        let path = format!("{}/pulls/{number}/requested_reviewers", Self::repo_path(repo));
        let split = |names: &[String]| -> (Vec<String>, Vec<String>) {
            let (teams, users): (Vec<&String>, Vec<&String>) = names.iter().partition(|name| name.contains('/'));
            (users.into_iter().cloned().collect(), teams.into_iter().filter_map(|team| team.split_once('/').map(|(_, slug)| slug.to_string())).collect())
        };
        if !add.is_empty() {
            let (users, teams) = split(add);
            self.call(Method::POST, &path, Some(&json!({ "reviewers": users, "team_reviewers": teams }))).await?;
        }
        if !remove.is_empty() {
            let (users, teams) = split(remove);
            self.call(Method::DELETE, &path, Some(&json!({ "reviewers": users, "team_reviewers": teams }))).await?;
        }
        Ok(())
    }

    async fn comment(&self, repo: &RepoRef, number: u64, body: &str) -> AppResult<ForgeComment> {
        let path = format!("{}/issues/{number}/comments", Self::repo_path(repo));
        let made = self.call(Method::POST, &path, Some(&json!({ "body": body }))).await?;
        super::github_changes::rest_comment(&made, CommentKind::Conversation).ok_or_else(|| AppError::general("GitHub added the comment but its answer couldn't be read"))
    }

    async fn reply(&self, repo: &RepoRef, number: u64, to: u64, body: &str) -> AppResult<ForgeComment> {
        let path = format!("{}/pulls/{number}/comments/{to}/replies", Self::repo_path(repo));
        let made = self.call(Method::POST, &path, Some(&json!({ "body": body }))).await?;
        super::github_changes::rest_comment(&made, CommentKind::Line).ok_or_else(|| AppError::general("GitHub added the reply but its answer couldn't be read"))
    }

    async fn edit_comment(&self, repo: &RepoRef, kind: CommentKind, id: u64, body: &str) -> AppResult<()> {
        let path = match kind {
            CommentKind::Conversation => format!("{}/issues/comments/{id}", Self::repo_path(repo)),
            CommentKind::Line => format!("{}/pulls/comments/{id}", Self::repo_path(repo)),
        };
        self.call(Method::PATCH, &path, Some(&json!({ "body": body }))).await.map(|_| ())
    }

    async fn delete_comment(&self, repo: &RepoRef, kind: CommentKind, id: u64) -> AppResult<()> {
        let path = match kind {
            CommentKind::Conversation => format!("{}/issues/comments/{id}", Self::repo_path(repo)),
            CommentKind::Line => format!("{}/pulls/comments/{id}", Self::repo_path(repo)),
        };
        self.call(Method::DELETE, &path, None).await.map(|_| ())
    }

    async fn resolve_thread(&self, id: &str, resolved: bool) -> AppResult<()> {
        self.resolve(id, resolved).await
    }

    async fn submit_review(&self, repo: &RepoRef, number: u64, review: &ReviewDraft) -> AppResult<()> {
        self.review(repo, number, review).await
    }

    async fn notifications(&self, since: Option<&str>) -> AppResult<NotificationPage> {
        self.poll_notifications(since).await
    }

    async fn picture(&self, url: &str) -> AppResult<Option<(String, Vec<u8>)>> {
        self.fetch_picture(url).await
    }

    async fn add_signing_key(&self, title: &str, public_key: &str) -> AppResult<SigningKeyAdded> {
        let wanted = key_parts(public_key);
        let listed = match self.client.all(&Kept::default(), &self.api(&format!("user/ssh_signing_keys?{PER_PAGE}")), LIST_PAGES).await {
            Ok(listed) => listed,
            // Tokens from before Fran asked for `write:ssh_signing_key` get these.
            Err(failure) if matches!(failure.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) => {
                return Err(AppError::new(
                    "This account's sign-in can't add signing keys yet. Sign in again to allow it.",
                    ErrorDetail::ForgeSignedOut { account: self.account.clone().unwrap_or_default() },
                ));
            }
            Err(failure) => return Err(self.failed(failure)),
        };
        if listed.iter().any(|key| text(key, "key").is_some_and(|key| key_parts(&key) == wanted)) {
            return Ok(SigningKeyAdded::AlreadyThere);
        }
        self.post("user/ssh_signing_keys", &json!({ "title": title, "key": wanted })).await?;
        Ok(SigningKeyAdded::Added)
    }

    async fn workflows(&self, repo: &RepoRef) -> AppResult<Vec<Workflow>> {
        self.list_workflows(repo).await
    }

    async fn runs(&self, repo: &RepoRef, filter: &RunFilter, page: u32) -> AppResult<RunPage> {
        self.list_runs(repo, filter, page).await
    }

    async fn run(&self, repo: &RepoRef, id: u64) -> AppResult<RunDetail> {
        self.run_detail(repo, id).await
    }

    async fn cancel_run(&self, repo: &RepoRef, id: u64) -> AppResult<()> {
        self.run_action(repo, id, "cancel").await
    }

    async fn step_log(&self, repo: &RepoRef, job: u64, step: u32) -> AppResult<StepLog> {
        self.read_step_log(repo, job, step).await
    }

    async fn workflow_file(&self, repo: &RepoRef, path: &str, reference: &str) -> AppResult<WorkflowFile> {
        self.read_workflow_file(repo, path, reference).await
    }

    async fn start_workflow(&self, repo: &RepoRef, workflow: u64, reference: &str, inputs: &HashMap<String, String>) -> AppResult<()> {
        self.dispatch(repo, workflow, reference, inputs).await
    }

    async fn save_artifact(&self, repo: &RepoRef, id: u64, to: &Path) -> AppResult<()> {
        self.download_artifact(repo, id, to).await
    }

    async fn viewer(&self) -> AppResult<ForgeUser> {
        user_of(&self.get("user").await?).ok_or_else(|| AppError::general("GitHub didn't say who this token belongs to"))
    }

    async fn commit_email(&self) -> AppResult<String> {
        let user = self.get("user").await?;
        // A pasted token without `user:email` can't list them, which leaves the noreply address.
        let emails = self.list("user/emails").await.unwrap_or_default();
        commit_email_of(&user, &emails, &self.host()).ok_or_else(|| AppError::general("GitHub didn't say who this token belongs to"))
    }

    async fn owners(&self) -> AppResult<Vec<String>> {
        Ok(self.list(&format!("user/orgs?{PER_PAGE}")).await?.iter().filter_map(|org| text(org, "login")).collect())
    }

    async fn repositories(&self) -> AppResult<Vec<ForgeRepo>> {
        let found = self.list(&format!("user/repos?{PER_PAGE}&sort=pushed&affiliation=owner,collaborator,organization_member")).await?;
        Ok(found.iter().filter_map(repo_of).collect())
    }

    async fn create_repository(&self, new: &NewRepo) -> AppResult<ForgeRepo> {
        let path = match &new.owner {
            Some(owner) => format!("orgs/{}/repos", segment(owner)),
            None => "user/repos".to_string(),
        };
        let body = json!({ "name": new.name.trim(), "description": new.description.trim(), "private": new.private });
        repo_of(&self.post(&path, &body).await?).ok_or_else(|| AppError::general("GitHub made the repository but its answer couldn't be read"))
    }

    async fn fork(&self, repo: &RepoRef) -> AppResult<ForgeRepo> {
        let path = format!("{}/forks", Self::repo_path(repo));
        let fork = repo_of(&self.post(&path, &json!({})).await?).ok_or_else(|| AppError::general("GitHub made the fork but its answer couldn't be read"))?;
        // GitHub copies the repository in the background, so a push right away would fail until its branches are there.
        let made = RepoRef { owner: fork.owner.clone(), name: fork.name.clone() };
        let branches = format!("{}/branches?per_page=1", Self::repo_path(&made));
        for _ in 0..FORK_READY_TRIES {
            // Not kept by ETag, since an empty answer would be given back as long as nothing changed.
            let found = self.client.send(&Kept::default(), Method::GET, &self.api(&branches), None).await;
            if found.is_ok_and(|page| page.body.as_array().is_some_and(|list| !list.is_empty())) {
                return Ok(fork);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err(AppError::general(format!("The fork is made at {}, but GitHub is still copying it. Fork again in a minute to set it up here.", fork.web_url)))
    }

    async fn issues(&self, repo: &RepoRef) -> AppResult<Vec<Issue>> {
        let path = format!("{}/issues?state=all&sort=updated&{PER_PAGE}", Self::repo_path(repo));
        let found = self.client.all(&self.kept, &self.api(&path), 3).await.map_err(|failure| self.failed(failure))?;
        Ok(found
            .iter()
            .filter_map(|issue| {
                Some(Issue {
                    number: issue.get("number")?.as_u64()?,
                    title: text(issue, "title").unwrap_or_default(),
                    open: text(issue, "state").as_deref() == Some("open"),
                    change_request: issue.get("pull_request").is_some(),
                })
            })
            .collect())
    }

    async fn people(&self, repo: &RepoRef) -> AppResult<Vec<ForgeUser>> {
        let path = format!("{}/assignees?{PER_PAGE}", Self::repo_path(repo));
        Ok(self.list(&path).await?.iter().filter_map(|user| Some(ForgeUser { email: noreply_of(user, &self.host()), ..user_of(user)? })).collect())
    }

    async fn branch_access(&self, repo: &RepoRef, branch: &str) -> AppResult<BranchAccess> {
        let info = self.get(&Self::repo_path(repo)).await?;
        let can_push = info.get("permissions").and_then(|permissions| permissions.get("push")).and_then(Value::as_bool).unwrap_or(false);
        let parent = info.get("parent").and_then(|parent| {
            Some(RepoRef { owner: parent.get("owner").and_then(|owner| text(owner, "login"))?, name: text(parent, "name")? })
        });
        let branch_path = format!("{}/branches/{}", Self::repo_path(repo), segment(branch));
        // A branch only this computer has isn't on GitHub yet, so nothing protects it.
        let protected = match self.get(&branch_path).await {
            Ok(found) => found.get("protected").and_then(Value::as_bool).unwrap_or(false),
            Err(_) => false,
        };
        let rules_path = format!("{}/rules/branches/{}", Self::repo_path(repo), segment(branch));
        let rules = self.get(&rules_path).await.unwrap_or(Value::Null);
        let kinds: Vec<&str> = rules.as_array().into_iter().flatten().filter_map(|rule| rule.get("type").and_then(Value::as_str)).collect();
        let needs_change_request = kinds.contains(&"pull_request");
        Ok(BranchAccess { can_push, protected: protected || needs_change_request || kinds.contains(&"non_fast_forward") || kinds.contains(&"update"), needs_change_request, parent })
    }
}

/// The first step of signing in through the browser.
pub struct DeviceCode {
    pub device_code: Zeroizing<String>,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

/// What signing in or refreshing gives. An app with expiring tokens also gives a refresh token.
pub struct Grant {
    pub token: Zeroizing<String>,
    pub refresh: Option<Zeroizing<String>>,
    pub expires_in: Option<u64>,
}

pub enum Poll {
    Waiting,
    /// GitHub asks to wait longer between tries.
    SlowDown,
    Token(Grant),
}

fn grant_of(answer: &Value) -> Option<Grant> {
    Some(Grant {
        token: Zeroizing::new(text(answer, "access_token")?),
        refresh: text(answer, "refresh_token").map(Zeroizing::new),
        expires_in: answer.get("expires_in").and_then(Value::as_u64),
    })
}

/// A new token from a refresh token. None when GitHub turns the refresh token down.
pub async fn refresh(web: &str, client_id: &str, refresh_token: &str) -> AppResult<Option<Grant>> {
    let mut url = Url::parse(&format!("{}/login/oauth/access_token", web.trim_end_matches('/'))).map_err(|error| AppError::general(error.to_string()))?;
    url.query_pairs_mut().append_pair("client_id", client_id).append_pair("grant_type", "refresh_token").append_pair("refresh_token", refresh_token);
    Ok(grant_of(&Client::new(None, String::new(), USER_AGENT)?.post_form(url).await?))
}

pub async fn device_start(web: &str, client_id: &str) -> AppResult<DeviceCode> {
    if client_id.is_empty() {
        return Err(AppError::general("Signing in through the browser isn't set up in this build of Fran. Use a token instead."));
    }
    let mut url = Url::parse(&format!("{}/login/device/code", web.trim_end_matches('/'))).map_err(|error| AppError::general(error.to_string()))?;
    url.query_pairs_mut().append_pair("client_id", client_id).append_pair("scope", SCOPES);
    let answer = Client::new(None, String::new(), USER_AGENT)?.post_form(url).await?;
    if let Some(error) = text(&answer, "error_description").or_else(|| text(&answer, "error")) {
        return Err(AppError::general(format!("GitHub: {error}")));
    }
    Ok(DeviceCode {
        device_code: Zeroizing::new(text(&answer, "device_code").ok_or_else(|| AppError::general("GitHub didn't give a sign-in code"))?),
        user_code: text(&answer, "user_code").ok_or_else(|| AppError::general("GitHub didn't give a sign-in code"))?,
        verification_uri: text(&answer, "verification_uri").unwrap_or_else(|| format!("{web}/login/device")),
        interval: answer.get("interval").and_then(Value::as_u64).unwrap_or(5).max(1),
        expires_in: answer.get("expires_in").and_then(Value::as_u64).unwrap_or(900),
    })
}

pub async fn device_poll(web: &str, client_id: &str, device_code: &str) -> AppResult<Poll> {
    let mut url = Url::parse(&format!("{}/login/oauth/access_token", web.trim_end_matches('/'))).map_err(|error| AppError::general(error.to_string()))?;
    url.query_pairs_mut().append_pair("client_id", client_id).append_pair("device_code", device_code).append_pair("grant_type", "urn:ietf:params:oauth:grant-type:device_code");
    let answer = Client::new(None, String::new(), USER_AGENT)?.post_form(url).await?;
    if let Some(grant) = grant_of(&answer) {
        return Ok(Poll::Token(grant));
    }
    match text(&answer, "error").as_deref() {
        Some("authorization_pending") => Ok(Poll::Waiting),
        Some("slow_down") => Ok(Poll::SlowDown),
        Some("expired_token") => Err(AppError::general("The sign-in code expired. Start again.")),
        Some("access_denied") => Err(AppError::general("Signing in was cancelled on GitHub")),
        _ => Err(AppError::general(text(&answer, "error_description").map(|said| format!("GitHub: {said}")).unwrap_or_else(|| "GitHub's answer couldn't be read".to_string()))),
    }
}

/// A picture address for an email GitHub knows, without asking GitHub first. A noreply address names its user.
pub fn avatar_url(email: &str, size: u32) -> String {
    let email = email.trim().to_lowercase();
    if let Some(local) = email.strip_suffix("@users.noreply.github.com")
        && let Some((id, _)) = local.split_once('+')
        && !id.is_empty()
        && id.chars().all(|character| character.is_ascii_digit())
    {
        return format!("https://avatars.githubusercontent.com/u/{id}?s={size}");
    }
    let mut url = Url::parse("https://avatars.githubusercontent.com/u/e").expect("a fixed address");
    url.query_pairs_mut().append_pair("email", &email).append_pair("s", &size.to_string());
    url.to_string()
}
