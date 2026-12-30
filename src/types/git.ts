// "all" is the one list the window shows, every path that isn't as it is in the last commit.
export type GitSection = "conflicts" | "staged" | "changes" | "all";

export type DiffMode = "unified" | "split";

export type DiffWhitespace = "show" | "ignoreChanges" | "ignoreAll";

export type DiffSide = "old" | "new";

export type DiffOptions = {
  mode: DiffMode,
  // Unchanged lines around a change.
  context: number,
  tab: number,
  // Columns before a line wraps, in split mode for each half. Null doesn't wrap.
  wrap: number | null,
};

// Heights and places are in drawn lines, which differ from the file's lines once something wraps.
export type DiffShape = { height: number, columns: number };

export type DiffCell = {
  // Counted from 0.
  line: number,
  text: string,
  // Where drawing a character takes more columns than it has in the file, like a tab.
  shifts: [column: number, extra: number][],
  // What changed inside the line.
  marks: [from: number, to: number][],
  // Characters that can't be seen, drawn as their names.
  odd: [from: number, to: number][],
  breaks: number[],
  // Columns the rows after the first are drawn in by.
  indent: number,
  noNewline: boolean,
  carriageReturn: boolean,
  // The whole line's length in bytes, when only its start is here.
  cut: number | null,
};

export type DiffRowContent =
  | { kind: "gap", old: number, new: number, lines: number, heading: string | null }
  // `oldCell` is set in split mode when only whitespace differs.
  | { kind: "same", old: number, cell: DiffCell, oldCell: DiffCell | null }
  | { kind: "removed", cell: DiffCell }
  | { kind: "added", cell: DiffCell }
  | { kind: "pair", old: DiffCell | null, new: DiffCell | null };

export type DiffRow = { row: number, y: number, height: number, change: number | null, content: DiffRowContent };

export type DiffPoint = { row: number, column: number };

export type DiffReveal = { kind: "down", lines: number } | { kind: "up", lines: number } | { kind: "all" };

// Line ranges counted from 0, the end not included.
export type PickedLines = { old: [number, number][], new: [number, number][] };

export type OpenedTextDiff = {
  kind: "text",
  id: number,
  shape: DiffShape,
  rows: DiffRow[],
  added: number,
  removed: number,
  changes: number,
  oldLines: number,
  newLines: number,
  oldBytes: number,
  newBytes: number,
  // Whether lines of it can be picked.
  partial: boolean,
  // In the one list, the changed lines left out of the commit.
  off: PickedLines | null,
  // A line left out of an older version of the file was edited, so its new version is in.
  reset: boolean,
};

export type OpenedDiff =
  | OpenedTextDiff
  | { kind: "binary", old: number, new: number }
  | { kind: "tooLarge", old: number, new: number }
  | { kind: "submodule", old: string | null, new: string | null };

export type RepositoryRemote = { name: string, url: string };

export type Repository = {
  id: string,
  name: string,
  color: string | null,
  group: string | null,
  // As last seen in its folder, origin first. A repository from another computer is cloned from the first.
  remotes: RepositoryRemote[],
  // Minutes between background fetches, 0 for none. Null follows the git setting.
  autoFetchMinutes: number | null,
  // The forge account it signs in with. Missing takes the first one for its remote's host.
  account?: string | null,
  // What git's connections go through. A saved SSH host on an ssh remote's address logs in by itself.
  connectThrough?: ConnectThrough | null,
  // Null when it isn't on this computer.
  path: string | null,
};

// A commit's signature. SSH ones are checked, `key` is the saved key's name or null for a key Fran doesn't have.
export type SignatureCheck =
  | { kind: "good", key: string | null, fingerprint: string }
  | { kind: "bad", fingerprint: string | null }
  | { kind: "gpg" }
  | { kind: "other" };

export type ConnectThrough ={ kind: "sshHost", id: string } | { kind: "vpn", id: string };

export type RepositoryList = { repositories: Repository[], lastOpened: string | null };

export type BranchState = {
  // Null on a detached HEAD.
  name: string | null,
  // Null before the first commit.
  commit: string | null,
  upstream: string | null,
  ahead: number | null,
  behind: number | null,
  stashes: number,
  operation: GitOperation | null,
};

export type OperationKind = "merge" | "squash" | "rebase" | "cherryPick" | "revert" | "patches";

export type GitOperation = {
  kind: OperationKind,
  // Also set during a rebase, where HEAD is on no branch.
  branch: string | null,
  ours: string,
  theirs: string,
  message: string | null,
  // 0 when git doesn't say.
  done: number,
  total: number,
  stoppedAt: { commit: string, subject: string } | null,
  // Stopped by an `edit` in a rebase, not by a conflict.
  editing: boolean,
};

export type MergeHow = "merge" | "squash";

// What the merge dialog can do with the branch picked in it.
export type JoinHow = MergeHow | "rebase";

export type MergePreview = {
  incoming: number,
  outgoing: number,
  conflicts: string[],
  // Of the outgoing commits, how many the upstream already has.
  pushed: number,
};

export type ConflictBlock =
  | { kind: "same", text: string }
  // `base` only with `merge.conflictStyle` diff3 or zdiff3.
  | { kind: "conflict", ours: string, base: string | null, theirs: string };

export type ConflictKind = "bothChanged" | "bothAdded" | "deletedByUs" | "deletedByThem" | "bothDeleted" | "addedByUs" | "addedByThem";

export type ConflictView = {
  path: string,
  kind: ConflictKind,
  submodule: boolean,
  // Null when the file isn't text.
  blocks: ConflictBlock[] | null,
  version: string,
};

export type BlockChoice =
  | { kind: "ours" } | { kind: "theirs" } | { kind: "oursThenTheirs" } | { kind: "theirsThenOurs" } | { kind: "base" }
  | { kind: "text", text: string };

export type ConflictSide = "ours" | "theirs";

export type PlanAction = "pick" | "reword" | "edit" | "split" | "squash" | "fixup" | "drop";

export type PlannedCommit = { commit: string, subject: string, message: string, author: string, at: number, action: PlanAction };

// `message` is also the message of the commit its group makes when squashes or fixups follow it.
export type PlanStep = { commit: string, action: PlanAction, message: string | null };

export type OperationResult = { stopped: boolean };

export type StatusSummary = {
  version: number,
  branch: BranchState,
  conflicts: number,
  // Rows of the one list.
  all: number,
  // Rows that go into the next commit, wholly or in part.
  included: number,
  // The row, when only one goes in.
  lone: { path: string, original: string | null, change: "A" | "M" | "D" | "R" | "!" } | null,
  // Rows with only some of their lines in.
  partly: number,
  folded: boolean,
  // False while it's the list saved the last time, before git was asked.
  fresh: boolean,
  // What Undo would take back, like `commit "Fix the build"`.
  undo: string | null,
  // What Redo would do again, named the same way.
  redo: string | null,
  // How long git took for the last whole status, 0 before the first one.
  statusMillis: number,
};

// Git's own speed-ups for a slow status. `fileMonitor` is null where git has no daemon for this system.
export type Speedups = { untrackedCache: boolean, fileMonitor: boolean | null };

export type GitUndone = {
  // An undone commit's message, for the commit box.
  message: CommitMessage | null,
  // A commit made again, whose message leaves the commit box if it's still there.
  committed: CommitMessage | null,
};

export type GitEvent =
  | { kind: "status", status: StatusSummary }
  | { kind: "edited" }
  | { kind: "refreshFailed", message: string | null }
  // `polled` when the folder sends no change events at all, like one in WSL.
  | { kind: "watchLimited", polled: boolean };

// `open` is the folders open in the changes tree the last time. Every other folder starts closed.
export type OpenedCheckout = { id: string, root: string, status: StatusSummary, open: string[] };

export type GitRemote = { name: string, url: string };

export type RemotesInfo = {
  remotes: GitRemote[],
  // What fetch and a first push go to.
  default: string | null,
  // Milliseconds since 1970.
  lastFetched: number | null,
};

export type RemoteProgress = { phase: string, percent: number };

export type RemoteAskKind = "secret" | "text" | "yesNo";

export type RemoteEvent =
  | { kind: "progress", progress: RemoteProgress }
  | { kind: "ask", id: number, prompt: string, ask: RemoteAskKind };

// `withSubmodules` pushes the submodule commits the branch points at first.
export type PushOptions = { remote: string | null, force: boolean, withSubmodules?: boolean };

export type StatusRow = {
  path: string,
  original: string | null,
  // Git's letters, "." for none.
  staged: string,
  unstaged: string,
  kind: "tracked" | "renamed" | "conflict" | "untracked",
  submodule: boolean,
  // A submodule on its recorded commit with only work of its own, which a commit here can't take.
  workOnly: boolean,
  // What changed since the last commit. "!" is a conflict.
  change: "A" | "M" | "D" | "R" | "!",
  // Whether it goes into the next commit. "some" when only some of its lines do.
  included: Included,
  // All of it a commit can take is in, so its box leaves it out. A submodule with work inside is never all in.
  full: boolean,
  // How deep in the tree, 0 in the flat list.
  depth: number,
};

export type FolderRow = {
  // Ends with "/".
  path: string,
  // Can be several folders, like "components/Diff", when the ones above hold nothing else.
  name: string,
  depth: number,
  files: number,
  // Files with a conflict among them.
  conflicts: number,
  included: Included,
  full: boolean,
  open: boolean,
};

// How the one list is shown.
export type ListShown = { filter: string | null, order: ChangesOrder | null, conflictsOnly: boolean };

// `folders` are the ones it's in, and `index` its row once they're open.
export type NextConflict = { path: string, folders: string[], index: number };

export type ListRow = (StatusRow & { row: "file" }) | (FolderRow & { row: "folder" });

export type Included = "all" | "none" | "some";

// `total` counts folders in the tree, `files` only files.
export type StatusPage = { version: number, total: number, files: number, rows: ListRow[] };

// The files picked rows stand for, and the rows still in the list.
export type PickedRows = { paths: string[], conflicts: string[], untracked: string[], files: string[], folders: string[] };

// An editor found on this computer. `program` tells two with one name apart.
export type EditorView = { id: string, name: string, program: string, opensFolders: boolean };

// `arguments` fill in {path} and {line}. Without {path} the file goes last.
export type CustomEditor = { id: string, name: string, program: string, arguments: string };

export type CustomEditorDraft = { id: string | null, name: string, program: string, arguments: string };

// `chosen` is the one picked in Settings, null for the first one found. `repositories` maps a repository id to its own.
export type EditorList = { found: EditorView[], custom: CustomEditor[], chosen: string | null, repositories: Record<string, string> };

export type TerminalView = { id: string, name: string, program: string };

// `arguments` fill in {path}. Every terminal also starts in the folder.
export type CustomTerminal = { id: string, name: string, program: string, arguments: string };

export type CustomTerminalDraft = { id: string | null, name: string, program: string, arguments: string };

export type TerminalList = { found: TerminalView[], custom: CustomTerminal[], chosen: string | null, repositories: Record<string, string> };

// The author fields are the repository's own config, null when the global one applies.
export type RepositorySettings = {
  remotes: GitRemote[],
  ignore: string,
  authorName: string | null,
  authorEmail: string | null,
  globalName: string | null,
  globalEmail: string | null,
};

// `remote` is origin's address, else the first remote's, null without remotes.
export type FoundRepository = { path: string, name: string, added: boolean, remote: string | null };

// `cutShort` when the look stopped before seeing every folder.
export type FoundRepositories = { repositories: FoundRepository[], cutShort: boolean };

export type AddedRepositories = { added: Repository[], failed: { path: string, message: string, untrusted: boolean }[] };

// How the changed files are listed: by path, by file name, or by kind of change.
export type ChangesOrder = "path" | "name" | "change";

export type ChangesView = "list" | "tree";

// A copy Fran kept of discarded work. A file it holds no copy of wasn't on disk then.
export type KeptWork = { name: string, made: number, files: { path: string, copied: boolean }[], bytes: number };

export type LineCounts = { added: number, removed: number };

export type LinesAction = "stage" | "unstage" | "discard";

export type CommitOptions = {
  message: string,
  coAuthors: Person[],
  amend: boolean,
  signOff: boolean,
  skipHooks: boolean,
};

export type BranchInfo = {
  // Like "main" or "origin/main".
  name: string,
  remote: boolean,
  upstream: string | null,
  current: boolean,
  // A remote's default branch, or the local one of that name.
  isDefault: boolean,
  commit: string,
  committedAt: number,
  subject: string,
};

// A row under a repository in the picker: one of its worktrees or a submodule.
export type RepositoryChild = {
  kind: "worktree" | "submodule",
  // The folder, which `git_open` takes as `inside`.
  path: string,
  label: string,
  branch: string | null,
  // The commit it has checked out, for one on no branch.
  commit: string | null,
  changes: number | null,
  ahead: number | null,
  behind: number | null,
  setUp: boolean,
  // A submodule not on the commit its parent records.
  moved: boolean,
  locked: boolean,
  // A worktree whose folder is gone.
  gone: boolean,
  hasChildren: boolean,
};

export type WorktreeStart =
  | { kind: "newBranch", name: string, start: string | null }
  | { kind: "branch", name: string }
  | { kind: "detached", commit: string };

export type SubmoduleChanges = {
  // The submodule opened for reading. Its diffs open with `git_commit_diff_open` and `range` as the commit.
  inner: string | null,
  // Like `gitState.placeOf`, for its authors' pictures.
  place: string,
  range: string,
  commits: CommitSummary[],
  // It went back, so `commits` were dropped.
  back: boolean,
  files: CommitFileRow[],
  // Commits it lacks, which a fetch there brings.
  missing: string[],
  onRemote: boolean,
  uncommitted: { path: string, change: string }[],
  setUp: boolean,
};

export type StashInfo = {
  id: string,
  // Empty for one GitHub Desktop made.
  message: string,
  branch: string | null,
  createdAt: number,
  files: number,
  untracked: boolean,
  byDesktop: boolean,
};

export type StashScope = { kind: "everything" } | { kind: "checked" } | { kind: "paths", paths: string[] };

export type StashRequest = { message: string | null, scope: StashScope, untracked: boolean, ignored: boolean };

// What applying a stash would run into.
export type StashCheck = { conflicts: string[], overwritten: string[], existing: string[] };

export type TagInfo = {
  name: string,
  // The commit it ends at. Null for a tag of something else.
  commit: string | null,
  annotated: boolean,
  // The tag's message for an annotated tag, the commit's subject otherwise.
  subject: string,
  createdAt: number,
  // Whether the default remote has a tag of this name. Null when that isn't known.
  onRemote: boolean | null,
  // Its changes stay on this computer, never pushed or deleted on the remote.
  keptLocal: boolean,
};

// `deleting` is the tags deleted here that the next push takes off the remote.
export type TagList = { tags: TagInfo[], signByDefault: boolean, deleting: string[] };

// A message makes it annotated, and signing needs one.
export type NewTag = { name: string, commit: string, message: string | null, sign: boolean };

export type Person = { name: string, email: string };

// `text` is without the co-authors.
export type CommitMessage = { text: string, coAuthors: Person[] };

export type CommitSummary = {
  id: string,
  parents: string[],
  author: string,
  email: string,
  // Each once, never the author.
  coAuthors: Person[],
  authoredAt: number,
  subject: string,
};

// Lines are [from, to, color]: through the top half from a column at the row's top edge to one at its middle, through
// the bottom half from the middle to the bottom edge.
export type GraphRow = { node: number, color: number, up: [number, number, number][], down: [number, number, number][] };

export type HistoryRow = CommitSummary & {
  branches: string[],
  head: boolean,
  graph: GraphRow | null,
};

export type CodeSearch = { text: string, regex: boolean };

// Lines of a file as they are in `commit`, from 1, both ends included.
export type LineRange = { path: string, from: number, to: number, commit: string };

// What History lists. Empty is the current branch. Dates are the author's, seconds since 1970.
export type HistoryQuery = {
  allBranches: boolean,
  // Another branch or a tag by its full name, like "refs/heads/main".
  branch: string | null,
  author: string | null,
  since: number | null,
  until: number | null,
  path: string | null,
  message: string | null,
  code: CodeSearch | null,
  lines: LineRange | null,
};

// One move of HEAD. `action` is what moved it, like "commit", "checkout", "reset" or "rebase (finish)", and `note` the
// rest of git's note, like "moving from main to feature".
export type ReflogEntry = CommitSummary & { movedAt: number, action: string, note: string };

// Lines `start` to `start + count`, from 0, came from the commit at `commit` in the list of commits sent so far, where
// they started at line `source`.
export type BlameRun = { start: number, count: number, commit: number, source: number };

// `id` is all zeros for lines not committed yet. `previous` is the commit before that had the file, with its path there.
// `path` is the file's path in this commit.
export type BlameCommit = { id: string, author: string, email: string, authoredAt: number, subject: string, previous: [string, string] | null, path: string };

export type BlameEvent =
  | { kind: "text", text: string }
  | { kind: "runs", runs: BlameRun[], commits: BlameCommit[] }
  | { kind: "done" }
  | { kind: "failed", message: string };

// Two branches, tags or commits side by side. `files` opens through `git_commit_diff_open` with `key` as the commit.
export type RefComparison = {
  baseId: string,
  otherId: string,
  mergeBase: string | null,
  ahead: CommitSummary[],
  aheadTotal: number,
  behind: CommitSummary[],
  behindTotal: number,
  files: CommitFileRow[],
  // Too many files were added and deleted for git to compare them, so only files moved unchanged show as renamed.
  renamesSkipped: boolean,
  key: string,
};

// `lanes` is how many columns the widest row of the graph read so far takes.
export type HistoryPage = { rows: HistoryRow[], done: boolean, stopped: boolean, loaded: number, lanes: number };

export type CommitFileRow = { path: string, original: string | null, status: string };

// "limited" stops comparing changed files past git's `diff.renameLimit` and says so in `renamesSkipped`.
export type RenameSearch = "none" | "limited" | "all";

export type CommitFileList = { files: CommitFileRow[], renamesSkipped: boolean };

// `holders` is empty when the git that made it stopped before it was done.
export type LockInfo = { path: string, ageSeconds: number, holders: { pid: number, name: string }[] };

// `folder` as git names it. `owner` is null when it can't be told.
export type UntrustedFolder = { folder: string, owner: string | null };
