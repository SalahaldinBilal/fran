//! Change requests in words no forge owns: a pull request on GitHub, a merge request elsewhere.

use serde::{Deserialize, Serialize};

use super::ForgeUser;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeFilter {
    Open,
    Mine,
    ReviewRequested,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeState {
    Open,
    Draft,
    Closed,
    Merged,
}

/// Where the reviews stand, as the forge sums them up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    Required,
}

/// All checks of a commit together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChecksState {
    Passed,
    Failed,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Label {
    pub name: String,
    /// Six hex digits without `#`.
    pub color: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequest {
    pub number: u64,
    pub title: String,
    pub state: ChangeState,
    pub author: Option<ForgeUser>,
    pub head_branch: String,
    /// Who owns the repository the head is in, when it's another one than the base's.
    pub head_owner: Option<String>,
    pub base_branch: String,
    /// Milliseconds since 1970.
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub comments: u32,
    pub review: Option<ReviewState>,
    pub checks: Option<ChecksState>,
    pub labels: Vec<Label>,
    pub web_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

/// Whether it can be merged now, as the forge sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mergeable {
    Clean,
    /// Conflicts with its base.
    Conflicts,
    /// Its base moved on and the rules want it up to date.
    Behind,
    /// Reviews or checks the rules want aren't there yet.
    Blocked,
    /// Checks failed that the rules don't need.
    Unstable,
    Draft,
    /// The forge is still working it out.
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reviewer {
    /// A login, or a team's slug.
    pub name: String,
    pub team: bool,
    /// Their last review that approved or asked for changes. None while only requested.
    pub state: Option<ReviewState>,
    pub requested: bool,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommentKind {
    /// On the conversation.
    Conversation,
    /// On a line, in a review thread.
    Line,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeComment {
    /// The forge's own id, for editing and deleting.
    pub id: u64,
    pub kind: CommentKind,
    pub author: Option<ForgeUser>,
    pub body: String,
    pub created_at: Option<i64>,
    pub edited: bool,
    pub can_edit: bool,
    pub can_delete: bool,
    pub web_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TimelineItem {
    Comment {
        comment: ForgeComment,
    },
    #[serde(rename_all = "camelCase")]
    Review {
        author: Option<ForgeUser>,
        verdict: ReviewVerdict,
        body: String,
        at: Option<i64>,
        web_url: String,
    },
    #[serde(rename_all = "camelCase")]
    Commit {
        id: String,
        subject: String,
        author: Option<String>,
        at: Option<i64>,
    },
    /// Closed, reopened, merged, marked ready or draft, force pushed, a review asked for, the branch deleted.
    #[serde(rename_all = "camelCase")]
    Event {
        actor: Option<String>,
        what: EventKind,
        /// Who a review was asked of.
        whom: Option<String>,
        at: Option<i64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    Closed,
    Reopened,
    Merged,
    Ready,
    Draft,
    ForcePushed,
    ReviewRequested,
    BranchDeleted,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestDetail {
    #[serde(flatten)]
    pub summary: ChangeRequest,
    /// The forge's own id, which some actions take instead of the number.
    pub id: String,
    pub body: String,
    pub head_commit: String,
    pub base_commit: String,
    /// Where the head can be fetched from when it's in a fork. None when the fork is gone.
    pub head_clone_url: Option<String>,
    pub head_ssh_url: Option<String>,
    /// The author lets the base's maintainers push to the head.
    pub maintainers_can_push: bool,
    pub mergeable: Mergeable,
    pub merge_methods: Vec<MergeMethod>,
    pub auto_merge_allowed: bool,
    /// Auto merge is on, with this method.
    pub auto_merge: Option<MergeMethod>,
    pub delete_branch_on_merge: bool,
    pub can_edit: bool,
    pub reviewers: Vec<Reviewer>,
    pub timeline: Vec<TimelineItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    /// The base's version of the file.
    Old,
    New,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThread {
    pub id: String,
    pub path: String,
    /// The line it's on now. None when the change it was on is gone (outdated).
    pub line: Option<u32>,
    pub start_line: Option<u32>,
    /// Where it was put, kept for an outdated one.
    pub original_line: Option<u32>,
    pub side: Side,
    pub resolved: bool,
    pub outdated: bool,
    pub can_resolve: bool,
    pub can_reply: bool,
    pub comments: Vec<ForgeComment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckStatus {
    Queued,
    Running,
    Passed,
    Failed,
    Cancelled,
    Skipped,
    Neutral,
    /// Waiting for someone to approve it, or for a timeout.
    Waiting,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    /// The workflow or app it belongs to.
    pub group: Option<String>,
    pub status: CheckStatus,
    pub description: Option<String>,
    pub web_url: Option<String>,
    /// A job whose log can be read and which can be run again.
    pub job: Option<u64>,
    /// The run it's part of, whose failed jobs can be run again.
    pub run: Option<u64>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum Rerun {
    Job(u64),
    FailedJobs(u64),
    Run(u64),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewChangeRequest {
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// The branch, as `owner:branch` when it's in a fork.
    pub head: String,
    pub base: String,
    #[serde(default)]
    pub draft: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenOrClosed {
    Open,
    Closed,
}

/// What's left out stays as it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeEdit {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub state: Option<OpenOrClosed>,
    #[serde(default)]
    pub base: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeRequest {
    pub method: MergeMethod,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    /// Refused when the head moved from this commit, so what was looked at is what's merged.
    pub head: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewEvent {
    Comment,
    Approve,
    RequestChanges,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineComment {
    pub path: String,
    pub line: u32,
    /// The first line of a range.
    #[serde(default)]
    pub start_line: Option<u32>,
    pub side: Side,
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDraft {
    pub event: ReviewEvent,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub comments: Vec<LineComment>,
    /// The head the comments' lines were counted on.
    pub commit: String,
}
