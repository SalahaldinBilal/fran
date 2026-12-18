//! The GitHub module against a fake GitHub in this process, which keeps the rules that matter here: a bearer token,
//! `Link` pages, ETags with 304, rate limits, the device flow's answers and the rulesets endpoint.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use tauri::ipc::Channel;
use zeroize::Zeroizing;

use super::accounts::{AccountsFile, login_for, same_host};
use super::changes::{ChangeFilter, ChangeState, CheckStatus, ChecksState, EventKind, LineComment, MergeMethod, Mergeable, ReviewDraft, ReviewEvent, ReviewState, Side, TimelineItem};
use super::commands::change_target_of;
use super::github::{self, Endpoints, GitHub, Poll, avatar_url, iso_millis};
use super::http::Kept;
use super::notifications::{NotificationReason, Poller};
use super::runs::{RunFilter, RunState};
use super::{Forge, RepoRef, SigningKeyAdded};
use crate::error::ErrorDetail;
use crate::git::commands::{delete_tag, open_checkout, pending_tags};
use crate::git::manager::GitManager;
use crate::git_store::{GitLocalStore, Repository, RepositoryRemote, RepositoryStore};
use crate::vault::Vault;

const TOKEN: &str = "gho_fake_token_123";

#[derive(Default)]
struct Fake {
    /// Answers the device flow gives, in order, then the token.
    device: Mutex<Vec<&'static str>>,
    /// Requests for the repository list that sent an ETag GitHub knows.
    not_modified: Mutex<u32>,
    limited: Mutex<bool>,
    /// Reviews sent, as GitHub got them.
    reviews: Mutex<Vec<Value>>,
    /// The notifications GitHub has now, and the `Last-Modified` it goes with.
    notifications: Mutex<(Value, String)>,
    /// The account's signing keys, as GitHub keeps them (without the comment).
    signing_keys: Mutex<Vec<Value>>,
    /// The token is from before Fran asked for `write:ssh_signing_key`.
    no_signing_scope: Mutex<bool>,
    /// Addresses of the run lists asked for.
    asked: Mutex<Vec<String>>,
    /// Workflows started by hand, as GitHub got them.
    dispatched: Mutex<Vec<Value>>,
    /// Where an artifact's download goes.
    blob_url: Mutex<String>,
}

async fn list_signing_keys(headers: HeaderMap, State(fake): State<Arc<Fake>>) -> Response {
    if !authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, json!({ "message": "Bad credentials" }).to_string()).into_response();
    }
    if *fake.no_signing_scope.lock().unwrap() {
        return (StatusCode::NOT_FOUND, json!({ "message": "Not Found" }).to_string()).into_response();
    }
    json_response(Value::Array(fake.signing_keys.lock().unwrap().clone()))
}

async fn add_signing_key(State(fake): State<Arc<Fake>>, body: String) -> Response {
    let sent: Value = serde_json::from_str(&body).unwrap();
    let key = sent["key"].as_str().unwrap().split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    let mut keys = fake.signing_keys.lock().unwrap();
    if keys.iter().any(|known| known["key"] == key.as_str()) {
        return (StatusCode::UNPROCESSABLE_ENTITY, json!({ "message": "Validation Failed", "errors": [{ "message": "key is already in use" }] }).to_string()).into_response();
    }
    let added = json!({ "id": keys.len() + 1, "title": sent["title"], "key": key });
    keys.push(added.clone());
    (StatusCode::CREATED, [("content-type", "application/json")], added.to_string()).into_response()
}

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|value| value.to_str().ok()) == Some(&format!("Bearer {TOKEN}"))
}

async fn user(headers: HeaderMap, State(fake): State<Arc<Fake>>) -> Response {
    if *fake.limited.lock().unwrap() {
        let mut response = (StatusCode::FORBIDDEN, json!({ "message": "API rate limit exceeded" }).to_string()).into_response();
        response.headers_mut().insert("x-ratelimit-remaining", "0".parse().unwrap());
        response.headers_mut().insert("x-ratelimit-reset", "9999999999".parse().unwrap());
        return response;
    }
    if !authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, json!({ "message": "Bad credentials" }).to_string()).into_response();
    }
    json_response(json!({ "login": "fran", "name": "Fran", "avatar_url": "https://avatars.example/u/1" }))
}

fn json_response(body: Value) -> Response {
    (StatusCode::OK, [("content-type", "application/json")], body.to_string()).into_response()
}

fn repo(owner: &str, name: &str) -> Value {
    json!({
        "name": name,
        "owner": { "login": owner },
        "private": name.starts_with("secret"),
        "fork": false,
        "clone_url": format!("https://github.com/{owner}/{name}.git"),
        "ssh_url": format!("git@github.com:{owner}/{name}.git"),
        "html_url": format!("https://github.com/{owner}/{name}"),
        "pushed_at": "2024-05-06T07:08:09Z",
    })
}

/// Two pages of 2 and 1, linked like GitHub does, each with its own ETag.
async fn repos(uri: Uri, headers: HeaderMap, State(fake): State<Arc<Fake>>) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let second = uri.query().is_some_and(|query| query.contains("page=2"));
    let etag = if second { "\"page-2\"" } else { "\"page-1\"" };
    if headers.get("if-none-match").and_then(|value| value.to_str().ok()) == Some(etag) {
        *fake.not_modified.lock().unwrap() += 1;
        return StatusCode::NOT_MODIFIED.into_response();
    }
    let host = headers.get("host").and_then(|value| value.to_str().ok()).unwrap_or_default().to_string();
    let body = if second { json!([repo("fran", "secret-notes")]) } else { json!([repo("fran", "app"), repo("team", "site")]) };
    let mut response = json_response(body);
    response.headers_mut().insert("etag", etag.parse().unwrap());
    if !second {
        let link = format!("<http://{host}/user/repos?per_page=100&page=2>; rel=\"next\", <http://{host}/user/repos?per_page=100&page=2>; rel=\"last\"");
        response.headers_mut().insert("link", link.parse().unwrap());
    }
    response
}

async fn repository(Path((owner, name)): Path<(String, String)>) -> Response {
    let mut body = repo(&owner, &name);
    body["permissions"] = json!({ "push": owner == "fran" });
    body["parent"] = json!({ "name": "app", "owner": { "login": "upstream-org" } });
    json_response(body)
}

async fn branch(Path((_, _, branch)): Path<(String, String, String)>) -> Response {
    match branch.as_str() {
        "main" => json_response(json!({ "name": "main", "protected": false })),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Rulesets, which the old `protected` flag doesn't show.
async fn rules(Path((_, _, branch)): Path<(String, String, String)>) -> Response {
    match branch.as_str() {
        "main" => json_response(json!([{ "type": "deletion" }, { "type": "pull_request", "parameters": {} }])),
        _ => json_response(json!([])),
    }
}

async fn device_code(uri: Uri) -> Response {
    assert!(uri.query().unwrap_or_default().contains("client_id=the-client"), "{uri}");
    json_response(json!({ "device_code": "dc-1", "user_code": "ABCD-1234", "verification_uri": "https://github.com/login/device", "expires_in": 900, "interval": 5 }))
}

async fn access_token(uri: Uri, State(fake): State<Arc<Fake>>) -> Response {
    assert!(uri.query().unwrap_or_default().contains("device_code=dc-1"), "{uri}");
    let next = {
        let mut device = fake.device.lock().unwrap();
        if device.is_empty() { None } else { Some(device.remove(0)) }
    };
    match next {
        Some(error) => json_response(json!({ "error": error, "error_description": "said by GitHub" })),
        None => json_response(json!({ "access_token": TOKEN, "token_type": "bearer", "scope": github::SCOPES })),
    }
}

fn pull_row(number: u64, repo: &str, state: &str, draft: bool, cross: bool) -> Value {
    json!({
        "number": number, "title": format!("Change {number}"), "state": state, "isDraft": draft,
        "url": format!("https://github.com/{repo}/pull/{number}"), "createdAt": "2024-05-06T07:08:09Z", "updatedAt": "2024-05-07T07:08:09Z",
        "author": { "login": "octo", "avatarUrl": "https://avatars.example/u/2" },
        "headRefName": "feature", "baseRefName": "main", "isCrossRepository": cross, "headRepositoryOwner": { "login": if cross { "someone" } else { "fran" } },
        "repository": { "nameWithOwner": repo },
        "comments": { "totalCount": 3 },
        "reviewDecision": if number == 1 { json!("CHANGES_REQUESTED") } else { Value::Null },
        "labels": { "nodes": [{ "name": "bug", "color": "d73a4a" }] },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": if number == 1 { "FAILURE" } else { "PENDING" } } } }] },
    })
}

/// The fields of GitHub's `Comment` interface, from its public schema.
const COMMENT_INTERFACE: [&str; 15] = [
    "author", "authorAssociation", "body", "bodyHTML", "bodyText", "createdAt", "createdViaEmail", "editor", "id", "includesCreatedEdit", "lastEditedAt", "publishedAt", "updatedAt", "userContentEdits",
    "viewerDidAuthor",
];

/// The first field a fragment on `Comment` asks for that the interface doesn't have.
fn unknown_comment_field(query: &str) -> Option<&str> {
    let (_, fragment) = query.split_once(" on Comment {")?;
    let mut depth = 0;
    for word in fragment.split_whitespace() {
        match word {
            "{" => depth += 1,
            "}" if depth == 0 => return None,
            "}" => depth -= 1,
            field if depth == 0 && !COMMENT_INTERFACE.contains(&field) => return Some(field),
            _ => {}
        }
    }
    None
}

/// Answers by what the query asks for, the way GitHub's one GraphQL address does.
async fn graphql(headers: HeaderMap, body: String) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let request: Value = serde_json::from_str(&body).unwrap();
    let query = request["query"].as_str().unwrap_or_default();
    if let Some(field) = unknown_comment_field(query) {
        return json_response(json!({ "errors": [{ "message": format!("Field '{field}' doesn't exist on type 'Comment'") }] }));
    }
    if query.contains("search(") {
        let words = request["variables"]["q"].as_str().unwrap_or_default();
        assert!(words.starts_with("repo:fran/app is:pr"), "{words}");
        // GitHub's search can find rows of other repositories when a word asks for them.
        return json_response(json!({ "data": { "search": { "nodes": [
            pull_row(1, "fran/app", "OPEN", false, false),
            pull_row(2, "fran/app", "OPEN", true, true),
            pull_row(3, "other/app", "OPEN", false, false),
            {},
        ] } } }));
    }
    if query.contains("reviewThreads") {
        return json_response(json!({ "data": { "repository": { "pullRequest": { "reviewThreads": { "nodes": [{
            "id": "T1", "isResolved": false, "isOutdated": true, "path": "src/app.rs", "line": null, "startLine": null, "originalLine": 12, "diffSide": "LEFT",
            "viewerCanResolve": true, "viewerCanUnresolve": false, "viewerCanReply": true,
            "comments": { "nodes": [{ "databaseId": 77, "author": { "login": "octo" }, "body": "Why?", "createdAt": "2024-05-06T07:08:09Z", "lastEditedAt": null, "viewerCanUpdate": false, "viewerCanDelete": false, "url": "u" }] },
        }] } } } } }));
    }
    if query.contains("pullRequest(number") {
        let mut pull = pull_row(2, "fran/app", "OPEN", false, true);
        let extra = json!({
            "id": "PR_2", "body": "Fixes it", "headRefOid": "a".repeat(40), "baseRefOid": "b".repeat(40), "maintainerCanModify": true,
            "mergeable": "MERGEABLE", "mergeStateStatus": "BEHIND", "viewerCanUpdate": true,
            "headRepository": { "url": "https://github.com/someone/app", "sshUrl": "git@github.com:someone/app.git" },
            "autoMergeRequest": null,
            "reviewRequests": { "nodes": [
                { "requestedReviewer": { "__typename": "User", "login": "Octo" } },
                { "requestedReviewer": { "__typename": "Team", "slug": "core", "organization": { "login": "fran" } } },
            ] },
            "latestOpinionatedReviews": { "nodes": [{ "author": { "login": "octo" }, "state": "CHANGES_REQUESTED" }] },
            "timelineItems": { "nodes": [
                { "__typename": "PullRequestReview", "author": { "login": "octo" }, "state": "COMMENTED", "body": "", "createdAt": "2024-05-06T07:08:09Z", "url": "r1" },
                { "__typename": "PullRequestReview", "author": { "login": "octo" }, "state": "CHANGES_REQUESTED", "body": "Not yet", "createdAt": "2024-05-06T07:08:10Z", "url": "r2" },
                { "__typename": "IssueComment", "databaseId": 5, "author": { "login": "fran" }, "body": "Done", "createdAt": "2024-05-06T07:08:11Z", "lastEditedAt": "2024-05-06T07:09:11Z", "viewerCanUpdate": true, "viewerCanDelete": true, "url": "c5" },
                { "__typename": "ReviewRequestedEvent", "actor": { "login": "fran" }, "createdAt": "2024-05-06T07:08:12Z", "requestedReviewer": { "slug": "core" } },
                { "__typename": "SomethingNew", "createdAt": "2024-05-06T07:08:13Z" },
            ] },
        });
        pull.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        return json_response(json!({ "data": { "repository": {
            "mergeCommitAllowed": false, "squashMergeAllowed": true, "rebaseMergeAllowed": true, "autoMergeAllowed": true, "deleteBranchOnMerge": false,
            "pullRequest": pull,
        } } }));
    }
    json_response(json!({ "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve to a node" }] }))
}

async fn check_runs() -> Response {
    json_response(json!({ "check_runs": [
        { "id": 456, "name": "test", "status": "completed", "conclusion": "failure", "html_url": "https://github.com/fran/app/actions/runs/123/job/456", "app": { "slug": "github-actions", "name": "GitHub Actions" }, "started_at": "2024-05-06T07:08:09Z", "completed_at": "2024-05-06T07:10:09Z", "output": { "title": "1 test failed" } },
        { "id": 9, "name": "coverage", "status": "in_progress", "conclusion": null, "details_url": "https://ci.example/9", "app": { "slug": "other-ci", "name": "Other CI" } },
    ] }))
}

fn workflow_run() -> Value {
    json!({
        "id": 123, "name": "CI", "run_number": 482, "run_attempt": 2, "display_title": "Fix the pins", "workflow_id": 7,
        "path": ".github/workflows/ci.yml", "event": "push", "head_branch": "feature/pins", "head_sha": "a".repeat(40),
        "actor": { "login": "octo" }, "triggering_actor": { "login": "fran" }, "status": "completed", "conclusion": "failure",
        "created_at": "2024-05-06T07:08:09Z", "run_started_at": "2024-05-06T07:08:10Z", "updated_at": "2024-05-06T07:11:21Z",
        "html_url": "https://github.com/fran/app/actions/runs/123",
    })
}

async fn workflow_runs(uri: Uri, State(fake): State<Arc<Fake>>) -> Response {
    fake.asked.lock().unwrap().push(uri.to_string());
    json_response(json!({ "total_count": 31, "workflow_runs": [workflow_run()] }))
}

async fn one_run() -> Response {
    json_response(workflow_run())
}

async fn run_jobs(uri: Uri) -> Response {
    assert!(uri.query().unwrap_or_default().contains("filter=latest"), "{uri}");
    json_response(json!({ "jobs": [{
        "id": 456, "name": "test (windows-latest)", "status": "completed", "conclusion": "failure", "labels": ["windows-latest"],
        "started_at": "2024-05-06T07:08:20Z", "completed_at": "2024-05-06T07:11:11Z", "html_url": "https://github.com/fran/app/actions/runs/123/job/456",
        "steps": [
            { "number": 1, "name": "Set up job", "status": "completed", "conclusion": "success" },
            { "number": 4, "name": "Run cargo test", "status": "completed", "conclusion": "failure" },
            { "number": 5, "name": "Upload the report", "status": "completed", "conclusion": "skipped" },
        ],
    }] }))
}

async fn run_artifacts() -> Response {
    json_response(json!({ "artifacts": [
        { "id": 9, "name": "report", "size_in_bytes": 2048, "expired": false, "expires_at": "2024-08-04T07:08:09Z" },
        { "id": 10, "name": "coverage", "size_in_bytes": 1, "expired": true },
    ] }))
}

async fn dispatches(Path((_, _, workflow)): Path<(String, String, u64)>, State(fake): State<Arc<Fake>>, body: String) -> Response {
    let mut sent: Value = serde_json::from_str(&body).unwrap();
    sent["workflow"] = json!(workflow);
    fake.dispatched.lock().unwrap().push(sent);
    StatusCode::NO_CONTENT.into_response()
}

/// GitHub sends artifacts from another host, where the token must not go.
async fn artifact_zip(State(fake): State<Arc<Fake>>) -> Response {
    let to = fake.blob_url.lock().unwrap().clone();
    (StatusCode::FOUND, [("location", to)]).into_response()
}

async fn commit_status() -> Response {
    json_response(json!({ "statuses": [{ "context": "deploy/preview", "state": "pending", "description": "Building", "target_url": "https://preview.example", "created_at": "2024-05-06T07:08:09Z", "updated_at": "2024-05-06T07:08:09Z" }] }))
}

async fn reviews(State(fake): State<Arc<Fake>>, body: String) -> Response {
    fake.reviews.lock().unwrap().push(serde_json::from_str(&body).unwrap());
    json_response(json!({ "id": 1 }))
}

async fn notifications(headers: HeaderMap, State(fake): State<Arc<Fake>>) -> Response {
    let (body, modified) = fake.notifications.lock().unwrap().clone();
    let mut response = if headers.get("if-modified-since").and_then(|value| value.to_str().ok()) == Some(modified.as_str()) { StatusCode::NOT_MODIFIED.into_response() } else { json_response(body) };
    response.headers_mut().insert("last-modified", modified.parse().unwrap());
    response.headers_mut().insert("x-poll-interval", "60".parse().unwrap());
    response
}

async fn start() -> (Arc<Fake>, String) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let fake = Arc::new(Fake::default());
    let router = Router::new()
        .route("/graphql", post(graphql))
        .route("/repos/{owner}/{name}/commits/{sha}/check-runs", get(check_runs))
        .route("/repos/{owner}/{name}/actions/runs", get(workflow_runs))
        .route("/repos/{owner}/{name}/actions/workflows/{workflow}/runs", get(workflow_runs))
        .route("/repos/{owner}/{name}/actions/runs/{id}", get(one_run))
        .route("/repos/{owner}/{name}/actions/runs/{id}/jobs", get(run_jobs))
        .route("/repos/{owner}/{name}/actions/runs/{id}/artifacts", get(run_artifacts))
        .route("/repos/{owner}/{name}/actions/workflows/{workflow}/dispatches", post(dispatches))
        .route("/repos/{owner}/{name}/actions/artifacts/{id}/zip", get(artifact_zip))
        .route("/repos/{owner}/{name}/commits/{sha}/status", get(commit_status))
        .route("/repos/{owner}/{name}/pulls/{number}/reviews", post(reviews))
        .route("/notifications", get(notifications))
        .route("/user", get(user))
        .route("/user/repos", get(repos))
        .route("/user/ssh_signing_keys", get(list_signing_keys).post(add_signing_key))
        .route("/repos/{owner}/{name}", get(repository))
        .route("/repos/{owner}/{name}/branches/{branch}", get(branch))
        .route("/repos/{owner}/{name}/rules/branches/{branch}", get(rules))
        .route("/login/device/code", post(device_code))
        .route("/login/oauth/access_token", post(access_token))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (fake, url)
}

fn client(url: &str, token: Option<&str>, kept: &Arc<Kept>) -> GitHub {
    let endpoints = Endpoints { api: url.to_string(), graphql: format!("{url}/graphql"), web: url.to_string() };
    GitHub::new(endpoints, token.map(|token| Zeroizing::new(token.to_string())), Some("a1".to_string()), kept.clone()).unwrap()
}

#[tokio::test]
async fn signing_in_through_the_browser_waits_slows_down_and_then_gets_the_token() {
    let (fake, url) = start().await;
    *fake.device.lock().unwrap() = vec!["authorization_pending", "slow_down"];
    let code = github::device_start(&url, "the-client").await.unwrap();
    assert_eq!((code.user_code.as_str(), code.interval), ("ABCD-1234", 5));
    assert!(matches!(github::device_poll(&url, "the-client", &code.device_code).await.unwrap(), Poll::Waiting));
    assert!(matches!(github::device_poll(&url, "the-client", &code.device_code).await.unwrap(), Poll::SlowDown));
    match github::device_poll(&url, "the-client", &code.device_code).await.unwrap() {
        Poll::Token(grant) => assert_eq!(grant.token.as_str(), TOKEN),
        _ => panic!("no token"),
    }

    *fake.device.lock().unwrap() = vec!["expired_token"];
    let expired = github::device_poll(&url, "the-client", &code.device_code).await.err().unwrap();
    assert!(expired.message.contains("expired"), "{}", expired.message);
    let unset = github::device_start(&url, "").await.err().unwrap();
    assert!(unset.message.contains("token"), "{}", unset.message);
}

#[tokio::test]
async fn the_repository_list_follows_every_page_and_asks_again_for_free() {
    let (fake, url) = start().await;
    let kept = Arc::new(Kept::default());
    let github = client(&url, Some(TOKEN), &kept);
    let first = github.repositories().await.unwrap();
    let names: Vec<String> = first.iter().map(|repo| format!("{}/{}", repo.owner, repo.name)).collect();
    assert_eq!(names, ["fran/app", "team/site", "fran/secret-notes"]);
    assert!(first[2].private);
    assert_eq!(first[0].pushed_at, iso_millis("2024-05-06T07:08:09Z"));

    let again = github.repositories().await.unwrap();
    assert_eq!(again.len(), 3, "a 304 gives back the kept page, not an empty one");
    assert_eq!(*fake.not_modified.lock().unwrap(), 2);
}

#[tokio::test]
async fn a_token_github_refuses_asks_to_sign_in_again_and_never_shows_up_in_the_error() {
    let (fake, url) = start().await;
    let kept = Arc::new(Kept::default());
    let refused = client(&url, Some("gho_wrong_secret"), &kept).viewer().await.err().unwrap();
    assert!(matches!(&refused.detail, ErrorDetail::ForgeSignedOut { account } if account == "a1"), "{:?}", refused.detail);
    assert!(!refused.message.contains("gho_wrong_secret"));

    *fake.limited.lock().unwrap() = true;
    let limited = client(&url, Some(TOKEN), &kept).viewer().await.err().unwrap();
    assert!(limited.message.contains("limiting"), "{}", limited.message);
}

#[tokio::test]
async fn a_signing_key_is_added_once_and_an_old_sign_in_is_asked_to_sign_in_again() {
    let (fake, url) = start().await;
    let kept = Arc::new(Kept::default());
    let github = client(&url, Some(TOKEN), &kept);
    let laptop = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOmIdkBRMAQsA6dS0dnTtq1Xn0FW8YQWzS8cTxXmIk9N me@laptop";
    assert_eq!(github.add_signing_key("Laptop (Fran)", laptop).await.unwrap(), SigningKeyAdded::Added);
    assert_eq!(github.add_signing_key("Laptop (Fran)", laptop).await.unwrap(), SigningKeyAdded::AlreadyThere);
    let renamed = laptop.replace("me@laptop", "another comment");
    assert_eq!(github.add_signing_key("Laptop (Fran)", &renamed).await.unwrap(), SigningKeyAdded::AlreadyThere, "GitHub keeps keys without their comment");
    assert_eq!(fake.signing_keys.lock().unwrap().len(), 1);
    assert_eq!(fake.signing_keys.lock().unwrap()[0]["title"], "Laptop (Fran)");

    *fake.no_signing_scope.lock().unwrap() = true;
    let refused = github.add_signing_key("Desk (Fran)", "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBBB desk").await.err().unwrap();
    assert!(matches!(&refused.detail, ErrorDetail::ForgeSignedOut { account } if account == "a1"), "{:?}", refused.detail);
    assert!(refused.message.contains("Sign in again"), "{}", refused.message);
}

#[tokio::test]
async fn a_ruleset_that_wants_pull_requests_counts_as_a_protected_branch() {
    let (_, url) = start().await;
    let kept = Arc::new(Kept::default());
    let github = client(&url, Some(TOKEN), &kept);
    let main = github.branch_access(&RepoRef { owner: "team".into(), name: "site".into() }, "main").await.unwrap();
    assert!(main.protected && main.needs_change_request && !main.can_push);
    assert_eq!(main.parent, Some(RepoRef { owner: "upstream-org".into(), name: "app".into() }));
    let mine = github.branch_access(&RepoRef { owner: "fran".into(), name: "app".into() }, "only-here").await.unwrap();
    assert!(mine.can_push && !mine.protected && !mine.needs_change_request);
}

fn app() -> RepoRef {
    RepoRef { owner: "fran".into(), name: "app".into() }
}

#[tokio::test]
async fn a_pull_request_list_keeps_only_this_repositorys_rows_with_their_state_reviews_and_checks() {
    let (_, url) = start().await;
    let kept = Arc::new(Kept::default());
    let found = client(&url, Some(TOKEN), &kept).change_requests(&app(), ChangeFilter::Open, "repo:other/app").await.unwrap();
    assert_eq!(found.iter().map(|change| change.number).collect::<Vec<_>>(), [1, 2], "a row of another repository the search found is left out");
    assert_eq!((found[0].state, found[0].review, found[0].checks), (ChangeState::Open, Some(ReviewState::ChangesRequested), Some(ChecksState::Failed)));
    assert_eq!((found[1].state, found[1].checks), (ChangeState::Draft, Some(ChecksState::Pending)));
    assert_eq!((found[0].head_owner.as_deref(), found[1].head_owner.as_deref()), (None, Some("someone")), "only a head in a fork names its owner");
}

#[tokio::test]
async fn a_pull_requests_page_reads_merge_methods_reviewers_and_the_timeline() {
    let (_, url) = start().await;
    let kept = Arc::new(Kept::default());
    let detail = client(&url, Some(TOKEN), &kept).change_request(&app(), 2).await.unwrap();
    assert_eq!(detail.merge_methods, [MergeMethod::Squash, MergeMethod::Rebase]);
    assert_eq!(detail.mergeable, Mergeable::Behind);
    assert_eq!(detail.head_clone_url.as_deref(), Some("https://github.com/someone/app.git"));
    let reviewers: Vec<(String, Option<ReviewState>, bool, bool)> = detail.reviewers.iter().map(|reviewer| (reviewer.name.clone(), reviewer.state, reviewer.requested, reviewer.team)).collect();
    assert_eq!(
        reviewers,
        [("octo".to_string(), Some(ReviewState::ChangesRequested), true, false), ("fran/core".to_string(), None, true, true)],
        "asked again after asking for changes keeps both, and a team is named with its organization"
    );
    let kinds: Vec<&str> = detail
        .timeline
        .iter()
        .map(|item| match item {
            TimelineItem::Review { .. } => "review",
            TimelineItem::Comment { comment } if comment.edited && comment.can_delete => "comment",
            TimelineItem::Event { what: EventKind::ReviewRequested, whom: Some(whom), .. } if whom == "core" => "asked",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["review", "comment", "asked"], "an empty review that only held line comments and kinds Fran doesn't know are left out");

    let threads = client(&url, Some(TOKEN), &kept).review_threads(&app(), 2).await.unwrap();
    assert_eq!((threads[0].line, threads[0].original_line, threads[0].side, threads[0].outdated, threads[0].can_resolve), (None, Some(12), Side::Old, true, true));
    assert_eq!(threads[0].comments[0].id, 77);

    let missing = client(&url, Some(TOKEN), &kept).graphql("query { nothing }", json!({})).await.err().unwrap();
    assert!(missing.message.contains("Could not resolve"), "an error inside a 200 answer is an error: {}", missing.message);
}

#[tokio::test]
async fn checks_put_actions_jobs_other_apps_and_commit_statuses_together() {
    let (_, url) = start().await;
    let kept = Arc::new(Kept::default());
    let checks = client(&url, Some(TOKEN), &kept).checks(&app(), &"a".repeat(40)).await.unwrap();
    let seen: Vec<(&str, Option<&str>, CheckStatus, Option<u64>, Option<u64>)> = checks.iter().map(|check| (check.name.as_str(), check.group.as_deref(), check.status, check.job, check.run)).collect();
    assert_eq!(
        seen,
        [
            ("test", Some("CI"), CheckStatus::Failed, Some(456), Some(123)),
            ("coverage", Some("Other CI"), CheckStatus::Running, None, None),
            ("deploy/preview", None, CheckStatus::Running, None, None),
        ]
    );
    assert_eq!(checks[0].description.as_deref(), Some("1 test failed"));
}

#[tokio::test]
async fn the_run_list_sends_its_filters_and_a_workflows_runs_come_from_that_workflow() {
    let (fake, url) = start().await;
    let kept = Arc::new(Kept::default());
    let github = client(&url, Some(TOKEN), &kept);
    let filter = RunFilter { workflow: None, branch: Some("feature/pins".into()), event: Some("push".into()), state: Some(RunState::Failed) };
    let page = github.runs(&app(), &filter, 2).await.unwrap();
    let asked = fake.asked.lock().unwrap().last().cloned().unwrap();
    assert!(asked.starts_with("/repos/fran/app/actions/runs?"), "{asked}");
    for wanted in ["branch=feature%2Fpins", "event=push", "status=failure", "page=2"] {
        assert!(asked.contains(wanted), "{wanted} in {asked}");
    }
    let run = &page.runs[0];
    assert_eq!((page.total, run.number, run.attempt, run.workflow.as_str(), run.status), (31, 482, 2, "CI", CheckStatus::Failed));
    assert_eq!(run.actor.as_ref().map(|actor| actor.login.as_str()), Some("fran"), "a rerun names who ran it again");

    let running = RunFilter { workflow: Some(7), state: Some(RunState::Running), ..RunFilter::default() };
    github.runs(&app(), &running, 1).await.unwrap();
    let asked = fake.asked.lock().unwrap().last().cloned().unwrap();
    assert!(asked.starts_with("/repos/fran/app/actions/workflows/7/runs?") && asked.contains("status=in_progress"), "{asked}");
}

#[tokio::test]
async fn a_run_comes_with_its_jobs_steps_and_artifacts() {
    let (_, url) = start().await;
    let kept = Arc::new(Kept::default());
    let detail = client(&url, Some(TOKEN), &kept).run(&app(), 123).await.unwrap();
    let job = &detail.jobs[0];
    assert_eq!((job.id, job.status, job.runner.as_deref()), (456, CheckStatus::Failed, Some("windows-latest")));
    let steps: Vec<(u32, CheckStatus)> = job.steps.iter().map(|step| (step.number, step.status)).collect();
    assert_eq!(steps, [(1, CheckStatus::Passed), (4, CheckStatus::Failed), (5, CheckStatus::Skipped)]);
    let artifacts: Vec<(&str, u64, bool)> = detail.artifacts.iter().map(|artifact| (artifact.name.as_str(), artifact.size, artifact.expired)).collect();
    assert_eq!(artifacts, [("report", 2048, false), ("coverage", 1, true)]);
}

#[tokio::test]
async fn starting_a_workflow_sends_its_branch_and_inputs() {
    let (fake, url) = start().await;
    let kept = Arc::new(Kept::default());
    let inputs = std::collections::HashMap::from([("version".to_string(), "1.4.0".to_string()), ("dry_run".to_string(), "true".to_string())]);
    client(&url, Some(TOKEN), &kept).start_workflow(&app(), 7, "main", &inputs).await.unwrap();
    let sent = fake.dispatched.lock().unwrap()[0].clone();
    assert_eq!(sent, json!({ "workflow": 7, "ref": "main", "inputs": { "version": "1.4.0", "dry_run": "true" } }));
}

/// The download host, which notes whether a token reached it.
async fn blob(headers: HeaderMap, State(seen): State<Arc<Mutex<Option<bool>>>>) -> Response {
    *seen.lock().unwrap() = Some(headers.contains_key("authorization"));
    (StatusCode::OK, [("content-type", "application/zip")], vec![b'P', b'K', 3, 4, 42]).into_response()
}

#[tokio::test]
async fn an_artifact_is_saved_from_the_download_host_without_the_token() {
    let (fake, url) = start().await;
    let seen = Arc::new(Mutex::new(None));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = Router::new().route("/blob", get(blob)).with_state(seen.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    *fake.blob_url.lock().unwrap() = format!("http://localhost:{port}/blob");
    let folder = std::env::temp_dir().join(format!("fran-artifact-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let to = folder.join("report.zip");
    let kept = Arc::new(Kept::default());
    client(&url, Some(TOKEN), &kept).save_artifact(&app(), 9, &to).await.unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), [b'P', b'K', 3, 4, 42]);
    assert_eq!(*seen.lock().unwrap(), Some(false), "the token stays with GitHub");
    let _ = std::fs::remove_dir_all(folder);
}

#[tokio::test]
async fn a_review_sends_ranges_on_their_side_and_refuses_what_github_would() {
    let (fake, url) = start().await;
    let kept = Arc::new(Kept::default());
    let github = client(&url, Some(TOKEN), &kept);
    let comment = |line: u32, start: Option<u32>, side: Side| LineComment { path: "src/app.rs".into(), line, start_line: start, side, body: "Look".into() };
    let draft = |event: ReviewEvent, body: &str, comments: Vec<LineComment>| ReviewDraft { event, body: body.into(), comments, commit: "a".repeat(40) };
    let refused = github.submit_review(&app(), 2, &draft(ReviewEvent::RequestChanges, "  ", vec![comment(3, None, Side::New)])).await.err().unwrap();
    assert!(refused.message.contains("change"), "{}", refused.message);
    assert!(github.submit_review(&app(), 2, &draft(ReviewEvent::Comment, "", vec![])).await.is_err());
    assert!(fake.reviews.lock().unwrap().is_empty(), "nothing reaches GitHub when it would refuse it");

    github.submit_review(&app(), 2, &draft(ReviewEvent::Approve, "", vec![comment(14, Some(10), Side::Old), comment(5, Some(5), Side::New)])).await.unwrap();
    let sent = fake.reviews.lock().unwrap()[0].clone();
    assert_eq!(sent["event"], "APPROVE");
    assert_eq!(sent["comments"][0], json!({ "path": "src/app.rs", "line": 14, "side": "LEFT", "start_line": 10, "start_side": "LEFT", "body": "Look" }));
    assert!(sent["comments"][1].get("start_line").is_none(), "a range of one line is sent as one line, which GitHub wants");
}

#[tokio::test]
async fn notifications_show_only_what_changed_after_the_first_look() {
    let (fake, url) = start().await;
    let kept = Arc::new(Kept::default());
    let github = client(&url, Some(TOKEN), &kept);
    let item = |id: &str, reason: &str, updated: &str| json!({
        "id": id, "reason": reason, "updated_at": updated,
        "subject": { "title": format!("About {id}"), "type": "PullRequest", "url": format!("https://api.github.com/repos/fran/app/pulls/{id}"), "latest_comment_url": "x" },
        "repository": { "name": "app", "owner": { "login": "fran" } },
    });
    *fake.notifications.lock().unwrap() = (json!([item("7", "review_requested", "2024-05-06T07:08:09Z")]), "Mon, 06 May 2024 07:08:09 GMT".into());
    let poller = Poller::default();
    let first = github.notifications(None).await.unwrap();
    assert!(poller.take_new("a1", first).is_empty(), "what was there before Fran started doesn't pop up");
    assert!(!poller.due("a1"), "GitHub's poll interval is kept");

    let unchanged = github.notifications(poller.since("a1").as_deref()).await.unwrap();
    assert!(unchanged.unchanged);
    *fake.notifications.lock().unwrap() = (
        json!([item("7", "review_requested", "2024-05-06T07:08:09Z"), item("8", "ci_activity", "2024-05-06T08:00:00Z"), item("9", "mention", "2024-05-06T08:00:00Z")]),
        "Mon, 06 May 2024 08:00:00 GMT".into(),
    );
    let fresh = poller.take_new("a1", github.notifications(poller.since("a1").as_deref()).await.unwrap());
    let seen: Vec<(String, NotificationReason, Option<u64>)> = fresh.iter().map(|item| (item.id.clone(), item.reason, item.number)).collect();
    assert_eq!(seen, [("8".to_string(), NotificationReason::ChecksFailed, Some(8)), ("9".to_string(), NotificationReason::Mention, Some(9))]);
}

#[test]
fn a_noreply_address_names_its_github_user_and_others_go_by_email() {
    assert_eq!(avatar_url("12345+fran@users.noreply.github.com", 64), "https://avatars.githubusercontent.com/u/12345?s=64");
    assert_eq!(avatar_url("Fran+Work@Example.com", 64), "https://avatars.githubusercontent.com/u/e?email=fran%2Bwork%40example.com&s=64");
    // The older noreply form has no id in it.
    assert!(avatar_url("fran@users.noreply.github.com", 64).contains("email="));
}

#[test]
fn githubs_times_read_as_milliseconds() {
    assert_eq!(iso_millis("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(iso_millis("2024-02-29T12:30:15Z"), Some(1_709_209_815_000));
    assert_eq!(iso_millis("not a time"), None);
}

fn account_file() -> AccountsFile {
    serde_json::from_value(json!({
        "accounts": [
            { "id": "work", "kind": "github", "host": "github.com", "login": "fran-work", "tokenKind": "device" },
            { "id": "home", "kind": "github", "host": "github.com", "login": "fran", "tokenKind": "pasted" },
            { "id": "corp", "kind": "github", "host": "git.corp.example", "login": "fran", "tokenKind": "pasted" },
        ],
    }))
    .unwrap()
}

#[test]
fn git_gets_the_picked_accounts_token_only_over_https_and_only_for_its_host() {
    let dir = std::env::temp_dir().join(format!("fran-forge-{}", uuid::Uuid::new_v4()));
    let vault = Vault::for_tests(dir.join("secrets.vault"));
    for (id, token) in [("work", "t-work"), ("home", "t-home"), ("corp", "t-corp")] {
        vault.set(&format!("forgeAccount:{id}:token"), token).unwrap();
    }
    let file = account_file();
    let login = |url: &str, picked: Option<&str>| login_for(&file, &vault, url, picked).map(|login| (login.username, login.token.to_string()));
    assert_eq!(login("https://github.com/fran/app.git", None), Some(("fran-work".into(), "t-work".into())));
    assert_eq!(login("https://github.com/fran/app.git", Some("home")), Some(("fran".into(), "t-home".into())));
    assert_eq!(login("https://GIT.corp.example:8443/team/app", Some("home")), Some(("fran".into(), "t-corp".into())), "a pick for another host doesn't count");
    assert_eq!(login("git@github.com:fran/app.git", None), None, "ssh signs in with keys");
    assert_eq!(login("https://gitlab.com/fran/app", None), None);
    assert!(same_host("github.com:443", "github.com") && same_host("me@GitHub.com", "github.com"));
    assert!(!same_host("github.com.evil.example", "github.com"));
    let _ = std::fs::remove_dir_all(&dir);
}

fn repository_on(url: &str) -> Repository {
    Repository {
        id: "r1".into(),
        name: "app".into(),
        color: None,
        group: None,
        remotes: vec![RepositoryRemote { name: "origin".into(), url: url.into() }],
        auto_fetch_minutes: None,
        account: None,
        connect_through: None,
    }
}

#[tokio::test]
async fn a_submodule_has_its_own_forge_account_and_tags_and_a_worktree_shares_its_repositorys() {
    let dir = std::env::temp_dir().join(format!("fran-places-{}", uuid::Uuid::new_v4()));
    let (app, lib, tree) = (dir.join("app"), dir.join("app").join("vendor").join("lib"), dir.join("app-fix"));
    let manager = GitManager::new(dir.join("data"));
    let git = manager.git().await.unwrap();
    for (folder, url) in [(&app, "https://github.com/fran/app.git"), (&lib, "git@git.corp.example:team/lib.git")] {
        std::fs::create_dir_all(folder).unwrap();
        for args in [
            &["init", "--quiet"][..],
            &["remote", "add", "origin", url],
            &["-c", "user.name=Fran", "-c", "user.email=fran@corp.example", "commit", "--quiet", "--no-gpg-sign", "--allow-empty", "-m", "Start"],
            &["tag", "--no-sign", "v1"],
        ] {
            git.command(folder).args(args).run().await.unwrap();
        }
    }
    git.command(&app).args(["worktree", "add", "--quiet", "-b", "fix", "../app-fix"]).run().await.unwrap();

    let repositories = RepositoryStore::load(dir.join("repositories.json"));
    let saved = repository_on("https://github.com/fran/app.git");
    repositories
        .update(|file| {
            file.repositories.push(Repository { account: Some("home".into()), ..saved });
            Ok(())
        })
        .unwrap();
    let events = || Channel::new(|_| Ok(()));
    let lib_folder = lib.to_string_lossy().into_owned();
    let (_, parent) = open_checkout(&manager, app.clone(), "r1", None, events()).await.unwrap();
    let (lib_id, submodule) = open_checkout(&manager, app.clone(), "r1", Some(&lib_folder), events()).await.unwrap();
    let (_, worktree) = open_checkout(&manager, app.clone(), "r1", Some(&tree.to_string_lossy()), events()).await.unwrap();

    let accounts = account_file();
    let target = |place: &str| {
        let found = change_target_of(&accounts, &manager.repository_at(&repositories, place).unwrap()).unwrap();
        (found.host, found.repo.owner, found.repo.name, found.account.map(|account| account.id))
    };
    let parents = ("github.com".to_string(), "fran".to_string(), "app".to_string(), Some("home".to_string()));
    assert_eq!(target(&submodule.place), ("git.corp.example".into(), "team".into(), "lib".into(), Some("corp".into())));
    assert_eq!(target(&parent.place), parents);
    assert_eq!(target(&worktree.place), parents);

    let local = GitLocalStore::load(dir.join("git_local.json"));
    for repo in [&parent, &submodule] {
        *repo.remote_tags.lock().unwrap() = Some(["v1".to_string()].into());
    }
    delete_tag(&submodule, &local, "v1".into(), false).await.unwrap();
    git.command(&app).args(["tag", "--delete", "v1"]).run().await.unwrap();
    assert_eq!(pending_tags(&submodule, &local).await.unwrap().1, ["v1"]);
    assert!(pending_tags(&parent, &local).await.unwrap().1.is_empty(), "the parent's own v1 was deleted in a terminal, so only the submodule's push may take one off a remote");

    manager.close(&lib_id).await.unwrap();
    assert!(manager.repository_at(&repositories, &submodule.place).is_err(), "a submodule that isn't open");
    assert!(manager.repository_at(&repositories, &format!("r1|{}", dir.display())).is_err(), "a folder the window made up");
    manager.close_all();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commits_are_signed_by_an_override_then_the_accounts_key_then_a_backup() {
    let mut file = account_file();
    file.accounts[0].signing_key = Some("work-key".into());
    file.signing_keys = serde_json::from_value(json!([
        { "id": "b-all", "key": "laptop", "use": "backup", "groups": [] },
        { "id": "o-oss", "key": "yubikey", "use": "override", "groups": ["Open source"] },
    ]))
    .unwrap();
    let mut repository = repository_on("git@GitHub.com:fran/app.git");
    let key = |repository: &Repository| file.signing_key_for(repository, file.account_of(repository));
    assert_eq!(file.account_of(&repository).map(|account| account.id.as_str()), Some("work"), "the first account for an ssh remote's host");
    assert_eq!(key(&repository).as_deref(), Some("work-key"));
    repository.account = Some("home".into());
    assert_eq!(key(&repository).as_deref(), Some("laptop"), "the picked account has no key");
    repository.group = Some("Open source".into());
    assert_eq!(key(&repository).as_deref(), Some("yubikey"));
    assert_eq!(key(&repository_on("https://gitlab.com/fran/app.git")).as_deref(), Some("laptop"), "no account there");
}

#[test]
fn an_old_profiles_key_goes_to_its_hosts_account_or_becomes_a_key_of_its_own() {
    let mut file: AccountsFile = serde_json::from_value(json!({
        "version": 1,
        "accounts": [{ "id": "work", "kind": "github", "host": "github.com", "login": "fran-work", "tokenKind": "device" }],
        "profiles": [
            { "id": "p1", "authorName": "Fran", "email": "fran@example.com", "hosts": ["GitHub.com"], "groups": [], "signingKey": "k1" },
            { "id": "p2", "authorName": "Fran", "email": "fran@corp.example", "hosts": [], "groups": ["Work"], "signingKey": "k2" },
            { "id": "p3", "authorName": "Fran", "email": "fran@home.example", "hosts": ["gitlab.com"], "groups": [] },
        ],
    }))
    .unwrap();
    file.take_old_profiles();
    assert_eq!(file.accounts[0].signing_key.as_deref(), Some("k1"));
    let kept: Vec<(String, String, Vec<String>)> = file.signing_keys.iter().map(|rule| (rule.key.clone(), format!("{:?}", rule.use_as), rule.groups.clone())).collect();
    assert_eq!(kept, [("k2".to_string(), "Override".to_string(), vec!["Work".to_string()])]);
    assert!(serde_json::to_value(&file).unwrap().get("profiles").is_none(), "profiles aren't written back");
}

#[test]
fn an_account_commits_with_its_public_primary_email_else_its_noreply_address() {
    let user = json!({ "id": 583231, "login": "octocat" });
    let email = |visibility: Value| json!([{ "email": "octocat@github.com", "primary": true, "verified": true, "visibility": visibility }, { "email": "other@example.com", "primary": false, "verified": true, "visibility": null }]);
    assert_eq!(github::commit_email_of(&user, email(json!("public")).as_array().unwrap(), "github.com").as_deref(), Some("octocat@github.com"));
    assert_eq!(github::commit_email_of(&user, email(json!("private")).as_array().unwrap(), "github.com").as_deref(), Some("583231+octocat@users.noreply.github.com"));
    assert_eq!(github::commit_email_of(&user, &[], "git.corp.example").as_deref(), Some("583231+octocat@users.noreply.git.corp.example"), "a token that can't list emails");
}
