//! GitHub's pull requests: lists, a pull request's page and its review threads through GraphQL, actions through REST.

use std::collections::HashMap;
use std::time::Duration;

use reqwest::{Method, Url};
use serde_json::{Value, json};

use super::changes::{
    ChangeEdit, ChangeFilter, ChangeRequest, ChangeRequestDetail, ChangeState, Check, CheckStatus, ChecksState, CommentKind, EventKind, ForgeComment, Label, MergeMethod, MergeRequest, Mergeable,
    NewChangeRequest, OpenOrClosed, ReviewDraft, ReviewEvent, ReviewState, ReviewThread, ReviewVerdict, Reviewer, Side, TimelineItem,
};
use super::github::{GitHub, iso_millis, text};
use super::notifications::{ForgeNotification, LEAST_WAIT, NotificationPage, NotificationReason};
use super::{ForgeUser, RepoRef};
use crate::error::{AppError, AppResult};

/// How much of a job's log comes back, from its end.
const LOG_LIMIT: usize = 16 * 1024 * 1024;
const PICTURE_LIMIT: usize = 10 * 1024 * 1024;

const ROW: &str = "fragment Row on PullRequest {
  number title state isDraft url createdAt updatedAt
  author { login avatarUrl }
  headRefName baseRefName isCrossRepository headRepositoryOwner { login }
  repository { nameWithOwner }
  comments { totalCount }
  reviewDecision
  labels(first: 20) { nodes { name color } }
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
}";

const COMMENT: &str = "fragment Comment on Comment {
  author { login avatarUrl } body createdAt lastEditedAt
}";

/// On `IssueComment` and `PullRequestReviewComment`, but not on the `Comment` interface.
const COMMENT_TYPE_FIELDS: &str = "databaseId viewerCanUpdate viewerCanDelete url";

fn search_query() -> String {
    format!("query($q: String!) {{ search(query: $q, type: ISSUE, first: 100) {{ nodes {{ ... on PullRequest {{ ...Row }} }} }} }}\n{ROW}")
}

fn detail_query() -> String {
    format!(
        "query($owner: String!, $name: String!, $number: Int!) {{
  repository(owner: $owner, name: $name) {{
    mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed autoMergeAllowed deleteBranchOnMerge
    pullRequest(number: $number) {{
      ...Row
      id body headRefOid baseRefOid maintainerCanModify mergeable mergeStateStatus viewerCanUpdate
      headRepository {{ url sshUrl }}
      autoMergeRequest {{ mergeMethod }}
      reviewRequests(first: 30) {{ nodes {{ requestedReviewer {{ __typename ... on User {{ login avatarUrl }} ... on Team {{ slug organization {{ login }} }} }} }} }}
      latestOpinionatedReviews(first: 30) {{ nodes {{ author {{ login avatarUrl }} state }} }}
      timelineItems(last: 250, itemTypes: [ISSUE_COMMENT, PULL_REQUEST_REVIEW, PULL_REQUEST_COMMIT, CLOSED_EVENT, REOPENED_EVENT, MERGED_EVENT, READY_FOR_REVIEW_EVENT, CONVERT_TO_DRAFT_EVENT, HEAD_REF_FORCE_PUSHED_EVENT, REVIEW_REQUESTED_EVENT, HEAD_REF_DELETED_EVENT]) {{
        nodes {{
          __typename
          ... on IssueComment {{ {COMMENT_TYPE_FIELDS} ...Comment }}
          ... on PullRequestReview {{ author {{ login avatarUrl }} state body createdAt url }}
          ... on PullRequestCommit {{ commit {{ oid messageHeadline committedDate author {{ name }} }} }}
          ... on ClosedEvent {{ actor {{ login }} createdAt }}
          ... on ReopenedEvent {{ actor {{ login }} createdAt }}
          ... on MergedEvent {{ actor {{ login }} createdAt }}
          ... on ReadyForReviewEvent {{ actor {{ login }} createdAt }}
          ... on ConvertToDraftEvent {{ actor {{ login }} createdAt }}
          ... on HeadRefForcePushedEvent {{ actor {{ login }} createdAt }}
          ... on HeadRefDeletedEvent {{ actor {{ login }} createdAt }}
          ... on ReviewRequestedEvent {{ actor {{ login }} createdAt requestedReviewer {{ ... on User {{ login }} ... on Team {{ slug }} }} }}
        }}
      }}
    }}
  }}
}}
{ROW}
{COMMENT}"
    )
}

fn threads_query() -> String {
    format!(
        "query($owner: String!, $name: String!, $number: Int!) {{
  repository(owner: $owner, name: $name) {{
    pullRequest(number: $number) {{
      reviewThreads(first: 100) {{
        nodes {{
          id isResolved isOutdated path line startLine originalLine diffSide viewerCanResolve viewerCanUnresolve viewerCanReply
          comments(first: 100) {{ nodes {{ {COMMENT_TYPE_FIELDS} ...Comment }} }}
        }}
      }}
    }}
  }}
}}
{COMMENT}"
    )
}

fn nodes(value: &Value) -> impl Iterator<Item = &Value> {
    value.get("nodes").and_then(Value::as_array).into_iter().flatten().filter(|node| !node.is_null())
}

fn time(value: &Value, field: &str) -> Option<i64> {
    text(value, field).and_then(|at| iso_millis(&at))
}

fn graph_user(value: &Value) -> Option<ForgeUser> {
    Some(ForgeUser { login: text(value, "login")?, name: None, avatar_url: text(value, "avatarUrl") })
}

fn login(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(|actor| text(actor, "login"))
}

fn labels_of(value: &Value) -> Vec<Label> {
    value.get("labels").map(|labels| nodes(labels).filter_map(|label| Some(Label { name: text(label, "name")?, color: text(label, "color").unwrap_or_default() })).collect()).unwrap_or_default()
}

/// A row of a list, from the `Row` fragment.
fn graph_change(value: &Value) -> Option<ChangeRequest> {
    let state = match (text(value, "state")?.as_str(), value.get("isDraft").and_then(Value::as_bool).unwrap_or(false)) {
        ("MERGED", _) => ChangeState::Merged,
        ("CLOSED", _) => ChangeState::Closed,
        (_, true) => ChangeState::Draft,
        _ => ChangeState::Open,
    };
    let review = match text(value, "reviewDecision").as_deref() {
        Some("APPROVED") => Some(ReviewState::Approved),
        Some("CHANGES_REQUESTED") => Some(ReviewState::ChangesRequested),
        Some("REVIEW_REQUIRED") => Some(ReviewState::Required),
        _ => None,
    };
    let rollup = value.get("commits").and_then(|commits| nodes(commits).last()).and_then(|last| last.pointer("/commit/statusCheckRollup/state")).and_then(Value::as_str);
    let checks = match rollup {
        Some("SUCCESS") => Some(ChecksState::Passed),
        Some("FAILURE" | "ERROR") => Some(ChecksState::Failed),
        Some("PENDING" | "EXPECTED") => Some(ChecksState::Pending),
        _ => None,
    };
    let cross = value.get("isCrossRepository").and_then(Value::as_bool).unwrap_or(false);
    Some(ChangeRequest {
        number: value.get("number")?.as_u64()?,
        title: text(value, "title").unwrap_or_default(),
        state,
        author: value.get("author").and_then(graph_user),
        head_branch: text(value, "headRefName").unwrap_or_default(),
        head_owner: if cross { login(value, "headRepositoryOwner") } else { None },
        base_branch: text(value, "baseRefName").unwrap_or_default(),
        created_at: time(value, "createdAt"),
        updated_at: time(value, "updatedAt"),
        comments: value.pointer("/comments/totalCount").and_then(Value::as_u64).unwrap_or(0) as u32,
        review,
        checks,
        labels: labels_of(value),
        web_url: text(value, "url").unwrap_or_default(),
    })
}

fn graph_comment(value: &Value, kind: CommentKind) -> Option<ForgeComment> {
    Some(ForgeComment {
        id: value.get("databaseId")?.as_u64()?,
        kind,
        author: value.get("author").and_then(graph_user),
        body: text(value, "body").unwrap_or_default(),
        created_at: time(value, "createdAt"),
        edited: value.get("lastEditedAt").is_some_and(|at| !at.is_null()),
        can_edit: value.get("viewerCanUpdate").and_then(Value::as_bool).unwrap_or(false),
        can_delete: value.get("viewerCanDelete").and_then(Value::as_bool).unwrap_or(false),
        web_url: text(value, "url").unwrap_or_default(),
    })
}

/// A comment as REST gives it back after adding one, which is always the account's own.
pub(super) fn rest_comment(value: &Value, kind: CommentKind) -> Option<ForgeComment> {
    let created = text(value, "created_at");
    Some(ForgeComment {
        id: value.get("id")?.as_u64()?,
        kind,
        author: value.get("user").and_then(|user| Some(ForgeUser { login: text(user, "login")?, name: None, avatar_url: text(user, "avatar_url") })),
        body: text(value, "body").unwrap_or_default(),
        created_at: created.as_deref().and_then(iso_millis),
        edited: text(value, "updated_at").is_some_and(|updated| Some(&updated) != created.as_ref()),
        can_edit: true,
        can_delete: true,
        web_url: text(value, "html_url").unwrap_or_default(),
    })
}

fn rest_change(value: &Value) -> Option<ChangeRequest> {
    let merged = value.get("merged_at").is_some_and(|at| !at.is_null());
    let state = match (text(value, "state").as_deref(), merged, value.get("draft").and_then(Value::as_bool).unwrap_or(false)) {
        (_, true, _) => ChangeState::Merged,
        (Some("closed"), ..) => ChangeState::Closed,
        (_, _, true) => ChangeState::Draft,
        _ => ChangeState::Open,
    };
    let owner = |side: &str| value.pointer(&format!("/{side}/repo/owner/login")).and_then(Value::as_str).map(str::to_string);
    let head_owner = owner("head").filter(|head| Some(head) != owner("base").as_ref());
    Some(ChangeRequest {
        number: value.get("number")?.as_u64()?,
        title: text(value, "title").unwrap_or_default(),
        state,
        author: value.get("user").and_then(|user| Some(ForgeUser { login: text(user, "login")?, name: None, avatar_url: text(user, "avatar_url") })),
        head_branch: value.pointer("/head/ref").and_then(Value::as_str).unwrap_or_default().to_string(),
        head_owner,
        base_branch: value.pointer("/base/ref").and_then(Value::as_str).unwrap_or_default().to_string(),
        created_at: time(value, "created_at"),
        updated_at: time(value, "updated_at"),
        comments: value.get("comments").and_then(Value::as_u64).unwrap_or(0) as u32,
        review: None,
        checks: None,
        labels: value.get("labels").and_then(Value::as_array).into_iter().flatten().filter_map(|label| Some(Label { name: text(label, "name")?, color: text(label, "color").unwrap_or_default() })).collect(),
        web_url: text(value, "html_url").unwrap_or_default(),
    })
}

/// Words that would point the search at other repositories are left out, the rest is GitHub's own search.
fn search_words(repo: &RepoRef, filter: ChangeFilter, text: &str) -> String {
    let wanted = match filter {
        ChangeFilter::Open => "is:open",
        ChangeFilter::Mine => "is:open author:@me",
        ChangeFilter::ReviewRequested => "is:open review-requested:@me",
        ChangeFilter::Closed => "is:closed",
    };
    let own: Vec<&str> = text
        .split_whitespace()
        .filter(|word| {
            let lower = word.trim_start_matches('-').to_ascii_lowercase();
            !["repo:", "org:", "user:", "owner:", "is:", "type:"].iter().any(|qualifier| lower.starts_with(qualifier))
        })
        .collect();
    let mut query = format!("repo:{}/{} is:pr {wanted} sort:updated-desc", repo.owner, repo.name);
    if !own.is_empty() {
        query.push(' ');
        query.push_str(&own.join(" "));
    }
    query
}

fn same_repo(value: &Value, repo: &RepoRef) -> bool {
    value.pointer("/repository/nameWithOwner").and_then(Value::as_str).is_some_and(|name| name.eq_ignore_ascii_case(&format!("{}/{}", repo.owner, repo.name)))
}

fn verdict(state: &str) -> ReviewVerdict {
    match state {
        "APPROVED" => ReviewVerdict::Approved,
        "CHANGES_REQUESTED" => ReviewVerdict::ChangesRequested,
        "DISMISSED" => ReviewVerdict::Dismissed,
        _ => ReviewVerdict::Commented,
    }
}

fn timeline_item(node: &Value) -> Option<TimelineItem> {
    let event = |what: EventKind| Some(TimelineItem::Event { actor: login(node, "actor"), what, whom: None, at: time(node, "createdAt") });
    match text(node, "__typename")?.as_str() {
        "IssueComment" => Some(TimelineItem::Comment { comment: graph_comment(node, CommentKind::Conversation)? }),
        "PullRequestReview" => {
            let verdict = verdict(&text(node, "state").unwrap_or_default());
            let body = text(node, "body").unwrap_or_default();
            // A review left only to hold line comments says nothing on its own.
            if verdict == ReviewVerdict::Commented && body.trim().is_empty() {
                return None;
            }
            Some(TimelineItem::Review { author: node.get("author").and_then(graph_user), verdict, body, at: time(node, "createdAt"), web_url: text(node, "url").unwrap_or_default() })
        }
        "PullRequestCommit" => {
            let commit = node.get("commit")?;
            Some(TimelineItem::Commit {
                id: text(commit, "oid")?,
                subject: text(commit, "messageHeadline").unwrap_or_default(),
                author: commit.get("author").and_then(|author| text(author, "name")),
                at: time(commit, "committedDate"),
            })
        }
        "ClosedEvent" => event(EventKind::Closed),
        "ReopenedEvent" => event(EventKind::Reopened),
        "MergedEvent" => event(EventKind::Merged),
        "ReadyForReviewEvent" => event(EventKind::Ready),
        "ConvertToDraftEvent" => event(EventKind::Draft),
        "HeadRefForcePushedEvent" => event(EventKind::ForcePushed),
        "HeadRefDeletedEvent" => event(EventKind::BranchDeleted),
        "ReviewRequestedEvent" => {
            let whom = node.get("requestedReviewer").and_then(|reviewer| text(reviewer, "login").or_else(|| text(reviewer, "slug")));
            Some(TimelineItem::Event { actor: login(node, "actor"), what: EventKind::ReviewRequested, whom, at: time(node, "createdAt") })
        }
        _ => None,
    }
}

fn mergeable(pull: &Value) -> Mergeable {
    match text(pull, "mergeStateStatus").as_deref() {
        Some("CLEAN" | "HAS_HOOKS") => Mergeable::Clean,
        Some("DIRTY") => Mergeable::Conflicts,
        Some("BEHIND") => Mergeable::Behind,
        Some("BLOCKED") => Mergeable::Blocked,
        Some("UNSTABLE") => Mergeable::Unstable,
        Some("DRAFT") => Mergeable::Draft,
        _ if text(pull, "mergeable").as_deref() == Some("CONFLICTING") => Mergeable::Conflicts,
        _ => Mergeable::Unknown,
    }
}

fn method_of(name: &str) -> Option<MergeMethod> {
    match name {
        "MERGE" => Some(MergeMethod::Merge),
        "SQUASH" => Some(MergeMethod::Squash),
        "REBASE" => Some(MergeMethod::Rebase),
        _ => None,
    }
}

fn method_name(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => "merge",
        MergeMethod::Squash => "squash",
        MergeMethod::Rebase => "rebase",
    }
}

fn reviewers_of(pull: &Value) -> Vec<Reviewer> {
    let mut reviewers: Vec<Reviewer> = Vec::new();
    if let Some(reviews) = pull.get("latestOpinionatedReviews") {
        for review in nodes(reviews) {
            let Some(author) = review.get("author").and_then(graph_user) else { continue };
            let state = match text(review, "state").as_deref() {
                Some("APPROVED") => Some(ReviewState::Approved),
                Some("CHANGES_REQUESTED") => Some(ReviewState::ChangesRequested),
                _ => None,
            };
            reviewers.push(Reviewer { name: author.login, team: false, state, requested: false, avatar_url: author.avatar_url });
        }
    }
    if let Some(requests) = pull.get("reviewRequests") {
        for request in nodes(requests) {
            let Some(reviewer) = request.get("requestedReviewer") else { continue };
            let (name, team, avatar_url) = match text(reviewer, "__typename").as_deref() {
                Some("Team") => match (reviewer.pointer("/organization/login").and_then(Value::as_str), text(reviewer, "slug")) {
                    (Some(org), Some(slug)) => (format!("{org}/{slug}"), true, None),
                    _ => continue,
                },
                _ => match text(reviewer, "login") {
                    Some(login) => (login, false, text(reviewer, "avatarUrl")),
                    None => continue,
                },
            };
            // Asked again after reviewing: the earlier review's verdict stays with the request.
            match reviewers.iter_mut().find(|known| known.name.eq_ignore_ascii_case(&name)) {
                Some(known) => known.requested = true,
                None => reviewers.push(Reviewer { name, team, state: None, requested: true, avatar_url }),
            }
        }
    }
    reviewers
}

/// The Actions job and run a check run belongs to, from its address, like `.../actions/runs/12/job/34`.
fn job_and_run(url: &str) -> (Option<u64>, Option<u64>) {
    let parts: Vec<&str> = url.split('/').collect();
    let after = |name: &str| parts.iter().position(|part| *part == name).and_then(|at| parts.get(at + 1)).and_then(|id| id.parse().ok());
    (after("job"), after("runs"))
}

fn check_status(status: &str, conclusion: Option<&str>) -> CheckStatus {
    match (status, conclusion) {
        ("completed", Some("success")) => CheckStatus::Passed,
        ("completed", Some("failure" | "timed_out" | "startup_failure" | "action_required")) => CheckStatus::Failed,
        ("completed", Some("cancelled")) => CheckStatus::Cancelled,
        ("completed", Some("skipped")) => CheckStatus::Skipped,
        ("completed", Some("neutral" | "stale")) => CheckStatus::Neutral,
        ("in_progress", _) => CheckStatus::Running,
        ("waiting" | "pending", _) => CheckStatus::Waiting,
        _ => CheckStatus::Queued,
    }
}

/// Without each line's time and the terminal's color codes, which an Actions log carries.
pub(super) fn clean_log(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let line = line.trim_start_matches('\u{feff}');
        let line = match line.split_once(' ') {
            Some((stamp, rest)) if stamp.len() >= 20 && stamp.ends_with('Z') && stamp.as_bytes().get(4) == Some(&b'-') && stamp.contains('T') => rest,
            _ => line,
        };
        let mut chars = line.chars().peekable();
        while let Some(character) = chars.next() {
            if character == '\u{1b}' && chars.peek() == Some(&'[') {
                chars.next();
                for code in chars.by_ref() {
                    if code.is_ascii_alphabetic() {
                        break;
                    }
                }
                continue;
            }
            out.push(character);
        }
        out.push('\n');
    }
    out
}

fn notification_of(value: &Value) -> Option<ForgeNotification> {
    let subject = value.get("subject")?;
    let kind = text(subject, "type").unwrap_or_default();
    let reason = match (text(value, "reason").as_deref(), kind.as_str()) {
        (Some("review_requested"), _) => NotificationReason::ReviewRequested,
        (Some("mention" | "team_mention"), _) => NotificationReason::Mention,
        (Some("ci_activity"), _) => NotificationReason::ChecksFailed,
        (Some("comment" | "author"), "PullRequest" | "Issue") if subject.get("latest_comment_url").is_some_and(|url| !url.is_null()) => NotificationReason::Comment,
        _ => NotificationReason::Other,
    };
    let number = (kind == "PullRequest").then(|| text(subject, "url").and_then(|url| url.rsplit('/').next().and_then(|last| last.parse().ok()))).flatten();
    let repository = value.get("repository")?;
    Some(ForgeNotification {
        id: text(value, "id")?,
        reason,
        title: text(subject, "title").unwrap_or_default(),
        repo: RepoRef { owner: repository.pointer("/owner/login").and_then(Value::as_str)?.to_string(), name: text(repository, "name")? },
        number,
        updated_at: time(value, "updated_at"),
    })
}

impl GitHub {
    fn repo_vars(repo: &RepoRef, number: u64) -> Value {
        json!({ "owner": repo.owner, "name": repo.name, "number": number })
    }

    pub(super) async fn list_changes(&self, repo: &RepoRef, filter: ChangeFilter, text: &str) -> AppResult<Vec<ChangeRequest>> {
        let found = self.graphql(&search_query(), json!({ "q": search_words(repo, filter, text) })).await?;
        Ok(found.get("search").map(|search| nodes(search).filter(|node| same_repo(node, repo)).filter_map(graph_change).collect()).unwrap_or_default())
    }

    pub(super) async fn change_for_branch(&self, repo: &RepoRef, head_owner: &str, branch: &str) -> AppResult<Option<ChangeRequest>> {
        let words = format!("repo:{}/{} is:pr is:open head:{branch} sort:updated-desc", repo.owner, repo.name);
        let found = self.graphql(&search_query(), json!({ "q": words })).await?;
        let Some(search) = found.get("search") else { return Ok(None) };
        let pick = nodes(search).filter(|node| same_repo(node, repo)).find(|node| {
            let owner = if node.get("isCrossRepository").and_then(Value::as_bool).unwrap_or(false) { login(node, "headRepositoryOwner") } else { Some(repo.owner.clone()) };
            text(node, "headRefName").as_deref() == Some(branch) && owner.is_some_and(|owner| owner.eq_ignore_ascii_case(head_owner))
        });
        Ok(pick.and_then(graph_change))
    }

    pub(super) async fn change_detail(&self, repo: &RepoRef, number: u64) -> AppResult<ChangeRequestDetail> {
        let found = self.graphql(&detail_query(), Self::repo_vars(repo, number)).await?;
        let repository = found.get("repository").filter(|value| !value.is_null()).ok_or_else(|| AppError::not_found("GitHub doesn't know this repository"))?;
        let pull = repository.get("pullRequest").filter(|value| !value.is_null()).ok_or_else(|| AppError::not_found(format!("There's no pull request #{number} here")))?;
        let summary = graph_change(pull).ok_or_else(|| AppError::general("GitHub's answer for this pull request couldn't be read"))?;
        let allowed = |field: &str| repository.get(field).and_then(Value::as_bool).unwrap_or(false);
        let merge_methods = [("mergeCommitAllowed", MergeMethod::Merge), ("squashMergeAllowed", MergeMethod::Squash), ("rebaseMergeAllowed", MergeMethod::Rebase)]
            .into_iter()
            .filter(|(field, _)| allowed(field))
            .map(|(_, method)| method)
            .collect();
        let head_url = pull.pointer("/headRepository/url").and_then(Value::as_str);
        let timeline = pull.get("timelineItems").map(|items| nodes(items).filter_map(timeline_item).collect()).unwrap_or_default();
        Ok(ChangeRequestDetail {
            id: text(pull, "id").unwrap_or_default(),
            body: text(pull, "body").unwrap_or_default(),
            head_commit: text(pull, "headRefOid").unwrap_or_default(),
            base_commit: text(pull, "baseRefOid").unwrap_or_default(),
            head_clone_url: head_url.map(|url| format!("{url}.git")),
            head_ssh_url: pull.pointer("/headRepository/sshUrl").and_then(Value::as_str).map(str::to_string),
            maintainers_can_push: pull.get("maintainerCanModify").and_then(Value::as_bool).unwrap_or(false),
            mergeable: mergeable(pull),
            merge_methods,
            auto_merge_allowed: allowed("autoMergeAllowed"),
            auto_merge: pull.pointer("/autoMergeRequest/mergeMethod").and_then(Value::as_str).and_then(method_of),
            delete_branch_on_merge: allowed("deleteBranchOnMerge"),
            can_edit: pull.get("viewerCanUpdate").and_then(Value::as_bool).unwrap_or(false),
            reviewers: reviewers_of(pull),
            timeline,
            summary,
        })
    }

    pub(super) async fn threads(&self, repo: &RepoRef, number: u64) -> AppResult<Vec<ReviewThread>> {
        let found = self.graphql(&threads_query(), Self::repo_vars(repo, number)).await?;
        let Some(threads) = found.pointer("/repository/pullRequest/reviewThreads") else { return Ok(Vec::new()) };
        let line = |thread: &Value, field: &str| thread.get(field).and_then(Value::as_u64).map(|line| line as u32);
        Ok(nodes(threads)
            .filter_map(|thread| {
                let resolved = thread.get("isResolved").and_then(Value::as_bool).unwrap_or(false);
                let can = |field: &str| thread.get(field).and_then(Value::as_bool).unwrap_or(false);
                Some(ReviewThread {
                    id: text(thread, "id")?,
                    path: text(thread, "path")?,
                    line: line(thread, "line"),
                    start_line: line(thread, "startLine"),
                    original_line: line(thread, "originalLine"),
                    side: if text(thread, "diffSide").as_deref() == Some("LEFT") { Side::Old } else { Side::New },
                    resolved,
                    outdated: thread.get("isOutdated").and_then(Value::as_bool).unwrap_or(false),
                    can_resolve: if resolved { can("viewerCanUnresolve") } else { can("viewerCanResolve") },
                    can_reply: can("viewerCanReply"),
                    comments: thread.get("comments").map(|comments| nodes(comments).filter_map(|comment| graph_comment(comment, CommentKind::Line)).collect()).unwrap_or_default(),
                })
            })
            .collect())
    }

    pub(super) async fn commit_checks(&self, repo: &RepoRef, commit: &str) -> AppResult<Vec<Check>> {
        let base = Self::repo_path(repo);
        let runs = self.get(&format!("{base}/commits/{commit}/check-runs?per_page=100")).await?;
        // Workflow names come from the runs, which the check runs only point at.
        let workflows = self.get(&format!("{base}/actions/runs?head_sha={commit}&per_page=100")).await.unwrap_or(Value::Null);
        let names: HashMap<u64, String> = workflows
            .get("workflow_runs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|run| Some((run.get("id")?.as_u64()?, text(run, "name")?)))
            .collect();
        let mut checks: Vec<Check> = runs
            .get("check_runs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|run| {
                let url = text(run, "html_url").or_else(|| text(run, "details_url"));
                let actions = run.pointer("/app/slug").and_then(Value::as_str) == Some("github-actions");
                let (job, workflow_run) = if actions { url.as_deref().map(job_and_run).unwrap_or((None, None)) } else { (None, None) };
                let group = workflow_run.and_then(|id| names.get(&id).cloned()).or_else(|| run.pointer("/app/name").and_then(Value::as_str).map(str::to_string));
                Some(Check {
                    name: text(run, "name")?,
                    group,
                    status: check_status(&text(run, "status").unwrap_or_default(), text(run, "conclusion").as_deref()),
                    description: run.pointer("/output/title").and_then(Value::as_str).filter(|title| !title.is_empty()).map(str::to_string),
                    web_url: url,
                    job: job.or_else(|| actions.then(|| run.get("id").and_then(Value::as_u64)).flatten()),
                    run: workflow_run,
                    started_at: time(run, "started_at"),
                    finished_at: time(run, "completed_at"),
                })
            })
            .collect();
        let statuses = self.get(&format!("{base}/commits/{commit}/status")).await.unwrap_or(Value::Null);
        for status in statuses.get("statuses").and_then(Value::as_array).into_iter().flatten() {
            let Some(name) = text(status, "context") else { continue };
            let state = match text(status, "state").as_deref() {
                Some("success") => CheckStatus::Passed,
                Some("failure" | "error") => CheckStatus::Failed,
                _ => CheckStatus::Running,
            };
            checks.push(Check {
                name,
                group: None,
                status: state,
                description: text(status, "description"),
                web_url: text(status, "target_url"),
                job: None,
                run: None,
                started_at: time(status, "created_at"),
                finished_at: if state == CheckStatus::Running { None } else { time(status, "updated_at") },
            });
        }
        Ok(checks)
    }

    pub(super) async fn job_log(&self, repo: &RepoRef, job: u64) -> AppResult<String> {
        let url = self.api(&format!("{}/actions/jobs/{job}/logs", Self::repo_path(repo)));
        let (raw, cut) = self.client.text(&url, LOG_LIMIT).await.map_err(|failure| self.failed(failure))?;
        let log = clean_log(&raw);
        Ok(if cut { format!("(The start of this log is left out, it's longer than {} MB.)\n{log}", LOG_LIMIT / 1024 / 1024) } else { log })
    }

    pub(super) async fn create_change(&self, repo: &RepoRef, new: &NewChangeRequest) -> AppResult<ChangeRequest> {
        if new.title.trim().is_empty() {
            return Err(AppError::general("A pull request needs a title"));
        }
        let body = json!({ "title": new.title.trim(), "body": new.body, "head": new.head, "base": new.base, "draft": new.draft });
        let made = self.call(Method::POST, &format!("{}/pulls", Self::repo_path(repo)), Some(&body)).await?;
        rest_change(&made).ok_or_else(|| AppError::general("GitHub made the pull request but its answer couldn't be read"))
    }

    pub(super) async fn edit_change(&self, repo: &RepoRef, number: u64, edit: &ChangeEdit) -> AppResult<()> {
        let mut body = serde_json::Map::new();
        if let Some(title) = &edit.title {
            if title.trim().is_empty() {
                return Err(AppError::general("A pull request needs a title"));
            }
            body.insert("title".into(), json!(title.trim()));
        }
        if let Some(text) = &edit.body {
            body.insert("body".into(), json!(text));
        }
        if let Some(state) = edit.state {
            body.insert("state".into(), json!(if state == OpenOrClosed::Open { "open" } else { "closed" }));
        }
        if let Some(base) = &edit.base {
            body.insert("base".into(), json!(base));
        }
        self.call(Method::PATCH, &format!("{}/pulls/{number}", Self::repo_path(repo)), Some(&Value::Object(body))).await.map(|_| ())
    }

    pub(super) async fn draft(&self, id: &str, draft: bool) -> AppResult<()> {
        let query = if draft {
            "mutation($id: ID!) { convertPullRequestToDraft(input: { pullRequestId: $id }) { clientMutationId } }"
        } else {
            "mutation($id: ID!) { markPullRequestReadyForReview(input: { pullRequestId: $id }) { clientMutationId } }"
        };
        self.graphql(query, json!({ "id": id })).await.map(|_| ())
    }

    pub(super) async fn merge_change(&self, repo: &RepoRef, number: u64, merge: &MergeRequest) -> AppResult<()> {
        let mut body = json!({ "merge_method": method_name(merge.method), "sha": merge.head });
        if let Some(title) = merge.title.as_deref().map(str::trim).filter(|title| !title.is_empty()) {
            body["commit_title"] = json!(title);
        }
        // Left out when empty, so the forge writes its own, like the list of commits for a squash.
        if let Some(message) = merge.message.as_deref().filter(|message| !message.trim().is_empty()) {
            body["commit_message"] = json!(message);
        }
        self.call(Method::PUT, &format!("{}/pulls/{number}/merge", Self::repo_path(repo)), Some(&body)).await.map(|_| ())
    }

    pub(super) async fn auto_merge(&self, id: &str, method: Option<MergeMethod>) -> AppResult<()> {
        match method {
            Some(method) => {
                let query = "mutation($id: ID!, $method: PullRequestMergeMethod!) { enablePullRequestAutoMerge(input: { pullRequestId: $id, mergeMethod: $method }) { clientMutationId } }";
                self.graphql(query, json!({ "id": id, "method": method_name(method).to_ascii_uppercase() })).await.map(|_| ())
            }
            None => {
                let query = "mutation($id: ID!) { disablePullRequestAutoMerge(input: { pullRequestId: $id }) { clientMutationId } }";
                self.graphql(query, json!({ "id": id })).await.map(|_| ())
            }
        }
    }

    pub(super) async fn resolve(&self, id: &str, resolved: bool) -> AppResult<()> {
        let query = if resolved {
            "mutation($id: ID!) { resolveReviewThread(input: { threadId: $id }) { clientMutationId } }"
        } else {
            "mutation($id: ID!) { unresolveReviewThread(input: { threadId: $id }) { clientMutationId } }"
        };
        self.graphql(query, json!({ "id": id })).await.map(|_| ())
    }

    pub(super) async fn review(&self, repo: &RepoRef, number: u64, review: &ReviewDraft) -> AppResult<()> {
        let body = review.body.trim();
        match review.event {
            ReviewEvent::RequestChanges if body.is_empty() => return Err(AppError::general("Say what should change before asking for changes")),
            ReviewEvent::Comment if body.is_empty() && review.comments.is_empty() => return Err(AppError::general("Write a comment first")),
            _ => {}
        }
        let side = |side: Side| if side == Side::Old { "LEFT" } else { "RIGHT" };
        let comments: Vec<Value> = review
            .comments
            .iter()
            .map(|comment| {
                let mut value = json!({ "path": comment.path, "line": comment.line, "side": side(comment.side), "body": comment.body });
                if let Some(start) = comment.start_line.filter(|start| *start < comment.line) {
                    value["start_line"] = json!(start);
                    value["start_side"] = json!(side(comment.side));
                }
                value
            })
            .collect();
        let event = match review.event {
            ReviewEvent::Comment => "COMMENT",
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
        };
        let request = json!({ "commit_id": review.commit, "body": body, "event": event, "comments": comments });
        self.call(Method::POST, &format!("{}/pulls/{number}/reviews", Self::repo_path(repo)), Some(&request)).await.map(|_| ())
    }

    pub(super) async fn poll_notifications(&self, since: Option<&str>) -> AppResult<NotificationPage> {
        let polled = self.client.poll(&self.api("notifications?per_page=50"), since).await.map_err(|failure| self.failed(failure))?;
        let wait = polled.wait.unwrap_or(LEAST_WAIT).max(LEAST_WAIT).min(Duration::from_secs(3600));
        let items = polled.body.as_array().into_iter().flatten().filter_map(notification_of).collect();
        Ok(NotificationPage { unchanged: polled.unchanged, items, since: polled.last_modified, wait })
    }

    /// Only over https, from the account's own host (with the token, for pictures of private repositories) or from
    /// GitHub's picture hosts (without it).
    pub(super) async fn fetch_picture(&self, url: &str) -> AppResult<Option<(String, Vec<u8>)>> {
        let Ok(parsed) = Url::parse(url) else { return Ok(None) };
        let Some(host) = parsed.host_str().map(str::to_lowercase) else { return Ok(None) };
        if parsed.scheme() != "https" {
            return Ok(None);
        }
        let own = host == self.host();
        let pictures = host == "githubusercontent.com" || host.ends_with(".githubusercontent.com");
        if !own && !pictures {
            return Ok(None);
        }
        self.client.bytes(url, own, PICTURE_LIMIT).await.map_err(|failure| self.failed(failure))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_stays_inside_the_repository() {
        let repo = RepoRef { owner: "fran".into(), name: "app".into() };
        let query = search_words(&repo, ChangeFilter::Mine, "fix repo:evil/x label:bug -org:other IS:closed");
        assert_eq!(query, "repo:fran/app is:pr is:open author:@me sort:updated-desc fix label:bug");
    }

    #[test]
    fn an_actions_log_loses_its_times_and_colors() {
        let raw = "\u{feff}2024-05-06T07:08:09.1234567Z ##[group]Run cargo test\n2024-05-06T07:08:10.0000000Z \u{1b}[32mok\u{1b}[0m 3 passed\nplain line\n";
        assert_eq!(clean_log(raw), "##[group]Run cargo test\nok 3 passed\nplain line\n");
    }

    #[test]
    fn a_check_runs_address_names_its_job_and_run() {
        assert_eq!(job_and_run("https://github.com/fran/app/actions/runs/123/job/456"), (Some(456), Some(123)));
        assert_eq!(job_and_run("https://ci.example/build/9"), (None, None));
    }
}
