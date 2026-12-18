export type ForgeKind = "github";

export type TokenKind = "device" | "pasted";

// A sign-in on a forge. The token stays in the vault.
export type ForgeAccount = {
  id: string,
  kind: ForgeKind,
  host: string,
  login: string,
  name: string | null,
  avatarUrl: string | null,
  tokenKind: TokenKind,
  // What its commits are made with. Missing until it's read from the forge.
  email?: string | null,
  // A saved SSH key its commits and tags are signed with.
  signingKey?: string | null,
};

// A backup signs where the account has no key or there's no account, an override instead of the account's key.
export type KeyUse = "backup" | "override";

// A saved SSH key that signs commits apart from the accounts' own keys. No groups means every repository.
export type SigningRule = { id: string, key: string, use: KeyUse, groups: string[] };

export type SigningRuleDraft = Omit<SigningRule, "id"> & { id: string | null };

export type SigningKeyAdded = "added" | "alreadyThere";

export type AccountsView = {
  version: number,
  accounts: ForgeAccount[],
  signingKeys: SigningRule[],
  // Accounts whose token isn't on this computer.
  signedOut: string[],
  // Signing in through the browser is set up in this build.
  deviceSignIn: boolean,
};

export type DeviceStart = { id: string, userCode: string, verificationUri: string, expiresIn: number };

export type ForgeRepo = {
  owner: string,
  name: string,
  description: string | null,
  private: boolean,
  fork: boolean,
  cloneUrl: string,
  sshUrl: string,
  webUrl: string,
  pushedAt: number | null,
};

// `email` is what commits can name them by, only known in a repository's list of people.
export type ForgeUser = { login: string, name: string | null, avatarUrl: string | null, email: string | null };

export type ForgeIssue = { number: number, title: string, open: boolean, changeRequest: boolean };

export type BranchAccess = {
  canPush: boolean,
  protected: boolean,
  needsChangeRequest: boolean,
  parent: { owner: string, name: string } | null,
};

// A repository's place on a forge, from its first remote on one Fran knows.
export type ForgeInfo = {
  kind: ForgeKind,
  host: string,
  owner: string,
  name: string,
  remote: string,
  account: string | null,
  webUrl: string,
};

export type NewForgeRepo = { name: string, description: string, private: boolean, owner: string | null };

export type ForgeCapabilities = {
  deviceSignIn: boolean,
  forks: boolean,
  branchRules: boolean,
  avatars: boolean,
  changeRequests: boolean,
  autoMerge: boolean,
  checkLogs: boolean,
  runs: boolean,
};

// Where a repository's change requests are, once an account can read them.
export type ChangesInfo = { kind: ForgeKind, capabilities: ForgeCapabilities, remote: string, owner: string, name: string, host: string };

export type ChangeFilter = "open" | "mine" | "reviewRequested" | "closed";
export type ChangeState = "open" | "draft" | "closed" | "merged";
export type ReviewState = "approved" | "changesRequested" | "required";
export type ChecksState = "passed" | "failed" | "pending";
export type ForgeLabel = { name: string, color: string };

export type ChangeRequest = {
  number: number,
  title: string,
  state: ChangeState,
  author: ForgeUser | null,
  headBranch: string,
  // Set when the head is in a fork.
  headOwner: string | null,
  baseBranch: string,
  createdAt: number | null,
  updatedAt: number | null,
  comments: number,
  review: ReviewState | null,
  checks: ChecksState | null,
  labels: ForgeLabel[],
  webUrl: string,
};

export type MergeMethod = "merge" | "squash" | "rebase";
export type Mergeable = "clean" | "conflicts" | "behind" | "blocked" | "unstable" | "draft" | "unknown";
export type Reviewer = { name: string, team: boolean, state: ReviewState | null, requested: boolean, avatarUrl: string | null };
export type CommentKind = "conversation" | "line";

export type ForgeComment = {
  id: number,
  kind: CommentKind,
  author: ForgeUser | null,
  body: string,
  createdAt: number | null,
  edited: boolean,
  canEdit: boolean,
  canDelete: boolean,
  webUrl: string,
};

export type ReviewVerdict = "approved" | "changesRequested" | "commented" | "dismissed";
export type TimelineEventKind = "closed" | "reopened" | "merged" | "ready" | "draft" | "forcePushed" | "reviewRequested" | "branchDeleted";

export type TimelineItem =
  | { kind: "comment", comment: ForgeComment }
  | { kind: "review", author: ForgeUser | null, verdict: ReviewVerdict, body: string, at: number | null, webUrl: string }
  | { kind: "commit", id: string, subject: string, author: string | null, at: number | null }
  | { kind: "event", actor: string | null, what: TimelineEventKind, whom: string | null, at: number | null };

export type ChangeRequestDetail = ChangeRequest & {
  id: string,
  body: string,
  headCommit: string,
  baseCommit: string,
  headCloneUrl: string | null,
  headSshUrl: string | null,
  maintainersCanPush: boolean,
  mergeable: Mergeable,
  mergeMethods: MergeMethod[],
  autoMergeAllowed: boolean,
  autoMerge: MergeMethod | null,
  deleteBranchOnMerge: boolean,
  canEdit: boolean,
  reviewers: Reviewer[],
  timeline: TimelineItem[],
};

export type DiffLineSide = "old" | "new";

export type ReviewThread = {
  id: string,
  path: string,
  line: number | null,
  startLine: number | null,
  originalLine: number | null,
  side: DiffLineSide,
  resolved: boolean,
  outdated: boolean,
  canResolve: boolean,
  canReply: boolean,
  comments: ForgeComment[],
};

export type CheckStatus = "queued" | "running" | "passed" | "failed" | "cancelled" | "skipped" | "neutral" | "waiting";

export type Check = {
  name: string,
  group: string | null,
  status: CheckStatus,
  description: string | null,
  webUrl: string | null,
  job: number | null,
  run: number | null,
  startedAt: number | null,
  finishedAt: number | null,
};

export type Rerun = { kind: "job", id: number } | { kind: "failedJobs", id: number } | { kind: "run", id: number };

export type Workflow = { id: number, name: string, path: string };

export type RunState = "running" | "failed";

export type RunFilter = { workflow: number | null, branch: string | null, event: string | null, state: RunState | null };

export type WorkflowRun = {
  id: number,
  number: number,
  attempt: number,
  title: string,
  workflowId: number,
  workflow: string,
  path: string,
  event: string,
  branch: string | null,
  commit: string,
  actor: ForgeUser | null,
  status: CheckStatus,
  createdAt: number | null,
  startedAt: number | null,
  updatedAt: number | null,
  webUrl: string,
};

export type RunPage = { runs: WorkflowRun[], total: number };

export type RunStep = { number: number, name: string, status: CheckStatus, startedAt: number | null, finishedAt: number | null };

export type RunJob = {
  id: number,
  name: string,
  status: CheckStatus,
  startedAt: number | null,
  finishedAt: number | null,
  runner: string | null,
  webUrl: string,
  steps: RunStep[],
};

export type Artifact = { id: number, name: string, size: number, expired: boolean, expiresAt: number | null };

export type RunDetail = { run: WorkflowRun, jobs: RunJob[], artifacts: Artifact[] };

export type LineKind = "plain" | "group" | "endGroup" | "error" | "warning" | "notice" | "command" | "debug";

export type LogLine = { text: string, kind: LineKind, at: number | null };

export type StepLog = { lines: LogLine[], cut: boolean };

export type InputKind = "text" | "boolean" | "choice" | "number" | "environment";

export type WorkflowInput = { name: string, description: string | null, required: boolean, default: string | null, kind: InputKind, options: string[] };

export type WorkflowJob = { id: string, name: string | null, needs: string[], matrix: boolean };

export type WorkflowFile = { dispatch: boolean, inputs: WorkflowInput[], jobs: WorkflowJob[] };

export type ChangeDraft = {
  title: string,
  body: string,
  base: string,
  remote: string,
  branch: string,
  draft: boolean,
  reviewers: string[],
  labels: string[],
};

export type ChangeEdit = { title?: string, body?: string, state?: "open" | "closed", base?: string };

export type MergeRequest = { method: MergeMethod, title: string | null, message: string | null, head: string };

export type LineComment = { path: string, line: number, startLine: number | null, side: DiffLineSide, body: string };
export type SavedReview = { body: string, comments: LineComment[] };
export type ReviewEvent = "comment" | "approve" | "requestChanges";
export type ReviewDraft = { event: ReviewEvent, body: string, comments: LineComment[], commit: string };

export type NotificationReason = "reviewRequested" | "mention" | "comment" | "checksFailed" | "other";

export type ForgeNotification = {
  id: string,
  reason: NotificationReason,
  title: string,
  repo: { owner: string, name: string },
  number: number | null,
  updatedAt: number | null,
  account: string,
  repository: string | null,
};
