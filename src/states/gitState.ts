import { createEffect, createRoot, createSignal, createStore, flush, reconcile, snapshot } from "solid-js";
import { Channel } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { immediateWrite } from "@core/helpers/immediateWrite";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage, isAppError } from "@core/helpers/errors";
import { formatAgo, generateId, plural } from "@core/helpers";
import { remoteChannel } from "@core/helpers/git/remoteAsks";
import { shownFolder, sshFolder, sshPath } from "@core/helpers/git/sshFolder";
import { GITHUB_HOST, RepositoryForge, forgeOf } from "@core/helpers/git/forge";
import { branchNameFrom, branchNameProblem } from "@core/helpers/git/branchName";
import { createClosedSections } from "@core/helpers/git/repositorySections";
import { copyText } from "@core/helpers/clipboard";
import { terminalToText } from "@core/helpers/terminalText";
import { IS_WINDOWS, skipsConfirm } from "@core/helpers/platform";
import { BranchInfo, ChangesOrder, ChangesView, ListShown, CommitMessage, Person, SignatureCheck, CustomEditorDraft,CustomTerminalDraft, EditorList, FoundRepositories, TerminalList, PickedRows, CommitFileList, CommitFileRow, CommitSummary, GitEvent, HistoryQuery, HistoryRow, LineRange, ReflogEntry, RefComparison, GitOperation, GitSection, JoinHow, NewForgeRepo, OperationResult, PlanStep, BlockChoice, ConflictSide, ConflictView, KeptWork, RemoteProgress, RemotesInfo, NewTag, Repository, RepositoryChild, Speedups, WorktreeStart, StashInfo, StashRequest, StatusSummary, TagInfo } from "@core/types";
import useWorkspaceState, { registerTabCloser } from "./workspaceState";
import usePromptState, { TextCheck } from "./promptState";
import useSettingsState, { HistoryOrder } from "./settingsState";
import useToastState from "./toastState";
import useForgeState from "./forgeState";

export type GitSelection = { section: GitSection, path: string };

export type GitBusy =
  | { kind: "branch", label: string }
  // `line` is the last one git or a hook printed.
  | { kind: "commit", label: string, since: number, line: string | null }
  | { kind: "undo", label: string }
  | { kind: "operation", label: string }
  // Files leaving this section.
  | { kind: "files", section: GitSection, label: string };

export type GitSyncKind = "fetch" | "pull" | "push";

// A fetch, pull or push that's running, shown on the sync button.
export type GitSyncing = {
  kind: GitSyncKind,
  label: string,
  progress: RemoteProgress | null,
  background: boolean,
  // Rust's handle on it, for `git_cancel`.
  operation: string,
  stopping: boolean,
  // A pull's merge or rebase started. It writes the index, so it runs to its end.
  integrating: boolean,
};

export function canStop(syncing: GitSyncing): boolean {
  return !syncing.stopping && !syncing.integrating;
}

// Switching, making or deleting one. The list is read again when it's done, so nothing else needs to ask meanwhile.
function onBranches(tab: GitTab): boolean {
  return tab.busy?.kind === "branch";
}

export type GitTab = {
  id: string,
  repositoryId: string | null,
  // One of the repository's worktrees or a submodule open instead of the repository, by its folder, and how the
  // breadcrumb names it, like "vendor/lib".
  inside: string | null,
  insideLabel: string | null,
  insideKind: "worktree" | "submodule" | null,
  // The open checkout's id in Rust.
  checkout: string | null,
  root: string | null,
  status: StatusSummary | null,
  opening: boolean,
  openError: string | null,
  // Git refused to open it because another user owns the folder.
  openUntrusted: boolean,
  refreshError: string | null,
  // The system's limit on watched folders was reached, so edits only show after a refresh.
  watchLimited: boolean,
  // The folder sends no change events at all (WSL), so it's read again every few seconds while its tab shows.
  watchPolled: boolean,
  // Git's speed-ups offered after a slow status, until turned on or turned down.
  speedups: Speedups | null,
  turningOnSpeedups: boolean,
  // The file whose diff shows. Null while several rows or a folder are picked.
  selected: GitSelection | null,
  // Rows picked in the changes list, by `fileKey` and `folderKey`.
  picked: Record<string, true>,
  pickedCount: number,
  // The row the arrow keys move from, and where a Shift+click range starts.
  focus: string | null,
  anchor: string | null,
  // Folders open in the tree, ending with "/". Every other folder is closed.
  opened: string[],
  filter: string,
  // The list leaves out files without a conflict. Turns off with the last conflict.
  conflictsOnly: boolean,
  // A row the list scrolls to once it shows it.
  reveal: number | null,
  summary: string,
  description: string,
  coAuthors: Person[],
  amend: boolean,
  // Something that changes the repository is running. Shown on the control it belongs to.
  busy: GitBusy | null,
  // A look for changes the user asked for.
  refreshing: boolean,
  // Goes up when files on disk may have changed, so an open diff of them looks again.
  edits: number,
  // Goes up when what's checked changed, so the list reads its rows again.
  picks: number,
  // Goes up when whole files were checked or unchecked, so an open diff shows its lines in or out.
  checks: number,
  // Loaded ahead, so the branch picker opens at once. Null until the first list arrives.
  branches: BranchInfo[] | null,
  // Newest first, loaded ahead like branches.
  tags: TagInfo[] | null,
  // `tag.gpgSign`, what a new tag starts with.
  signTags: boolean,
  // Tags deleted here that the next push takes off the remote.
  tagDeletions: string[],
  // Ids of the commits the next push sends.
  unpushed: Record<string, true>,
  // Newest first. Null until the first list arrives.
  stashes: StashInfo[] | null,
  stash: string | null,
  stashFiles: CommitFileRow[] | null,
  stashFile: string | null,
  remotes: RemotesInfo | null,
  syncing: GitSyncing | null,
  // Why the last fetch nobody started by hand failed.
  fetchError: string | null,
  view: GitView,
  // What History lists besides the search text: other branches, author, dates, a path, the message, changed code, lines.
  historyFilter: HistoryQuery,
  // Newest first, loaded ahead in pages. Null until the first page arrives.
  commits: HistoryRow[] | null,
  // No older commits to load.
  commitsEnd: boolean,
  // Columns the widest row of the graph loaded so far takes, so rows line up without each reading all the others.
  historyLanes: number,
  // Git is still reading the list, which for changed code takes a while. Stopped keeps what it found.
  historyReading: boolean,
  historyStopped: boolean,
  historyError: string | null,
  commit: string | null,
  // The selected commit itself, since it may come from the search and not be among the loaded commits.
  commitInfo: CommitSummary | null,
  // The message after the subject. Null until it's read.
  commitBody: string | null,
  // Null for an unsigned commit, and until it's read.
  commitSignature: SignatureCheck | null,
  commitFiles: CommitFileRow[] | null,
  // Goes up each time `commitFiles` is replaced by a list that looked harder for renames. The list comes first
  // without them.
  commitRenames: number,
  // The commit added and deleted too many files for git to compare them, so only unchanged moves were found.
  commitRenamesSkipped: boolean,
  // Looking for every rename the user asked for.
  commitRenamesLooking: boolean,
  // The look for renames failed, so the plain list stays.
  commitRenamesFailed: boolean,
  commitFile: string | null,
  historyQuery: string,
  // What the search found in the whole branch, loaded in pages. Null until Rust answers, the list then matches the
  // loaded commits.
  found: HistoryRow[] | null,
  foundTotal: number,
  // History shows where HEAD has been, or two branches compared, in place of the commits.
  historyMode: "commits" | "reflog" | "compare",
  reflog: ReflogEntry[] | null,
  reflogEnd: boolean,
  compare: CompareState | null,
  // What one branch would bring into another, shown in the merge and new change request dialogs.
  incoming: CompareState | null,
  // A file blamed in place of the right side of `view`: as it is in `commit`, or on disk when that's null.
  blame: { path: string, commit: string | null, view: GitView } | null,
  // The files of the change request picked in its view, kept by Rust under `requestKey`.
  requestKey: string | null,
  requestFiles: CommitFileRow[] | null,
  requestFile: string | null,
};

// Two branches, tags or commits compared. `showing` is what the right side has: the files that differ, or a commit
// picked from the list.
export type CompareState = {
  base: string,
  other: string,
  direct: boolean,
  result: RefComparison | null,
  loading: boolean,
  error: string | null,
  showing: "range" | "commit",
  file: string | null,
};

type CompareNames = Pick<CompareState, "base" | "other" | "direct">;

// Which of the tab's two comparisons.
export type CompareSlot = "compare" | "incoming";

export function emptyHistoryQuery(): HistoryQuery {
  return { allBranches: false, branch: null, author: null, since: null, until: null, path: null, message: null, code: null, lines: null };
}

// Only the current branch, uncut, is the list a drag can rearrange.
export function plainHistory(query: HistoryQuery): boolean {
  return !query.allBranches && !query.branch && !historyCut(query) && !query.path;
}

// A list cut by anything but a path or other branches has no graph, since its lines would end in nothing.
export function historyCut(query: HistoryQuery): boolean {
  return Boolean(query.author?.trim() || query.since !== null || query.until !== null || query.message?.trim() || query.code?.text || query.lines);
}

export type GitView = "changes" | "history" | "stashes" | "requests" | "runs";

// A worktree or submodule opened in place of its repository.
export type Inside = { path: string, label: string, kind: "worktree" | "submodule" };

// The commit picked in History, the stash picked in Stashes or two branches compared, whose files the right side shows.
export type FilesOf = "history" | "stash" | "request" | CompareSlot;

export function filesOf(state: GitTab, of: FilesOf): { id: string | null, file: string | null, files: CommitFileRow[] | null, version: number } {
  if (of === "history") return { id: state.commit, file: state.commitFile, files: state.commitFiles, version: state.commitRenames };
  if (of === "compare" || of === "incoming") return { id: state[of]?.result?.key ?? null, file: state[of]?.file ?? null, files: state[of]?.result?.files ?? null, version: 0 };
  if (of === "request") return { id: state.requestKey, file: state.requestFile, files: state.requestFiles, version: 0 };
  return { id: state.stash, file: state.stashFile, files: state.stashFiles, version: 0 };
}

// The name of a stash made when switching away, which is offered back on return.
function leftOn(branch: string): string {
  return `Changes left on ${branch}`;
}

export function operationName(going: GitOperation): string {
  const names: Record<GitOperation["kind"], string> = { merge: "merge", squash: "squash merge", rebase: "rebase", cherryPick: "cherry-pick", revert: "revert", patches: "patches being applied" };
  return names[going.kind];
}

export function stashTitle(stash: StashInfo): string {
  if (stash.byDesktop) return `Changes on ${stash.branch ?? "a detached HEAD"}`;
  return stash.message || "Stashed changes";
}

const HISTORY_PAGE = 200;
const RECENT_REPOSITORIES = 5;
const SEARCH_SETTLE_MS = 120;

const EDITS_SETTLE_MS = 150;
// How often open repositories are checked for a fetch that's due.
const FETCH_CHECK_MS = 60 * 1000;
const POLL_MS = 5000;

function emptyTab(id: string, repositoryId: string | null): GitTab {
  return {
    id,
    repositoryId,
    inside: null,
    insideLabel: null,
    insideKind: null,
    checkout: null,
    root: null,
    status: null,
    opening: false,
    openError: null,
    openUntrusted: false,
    refreshError: null,
    watchLimited: false,
    watchPolled: false,
    speedups: null,
    turningOnSpeedups: false,
    selected: null,
    picked: {},
    pickedCount: 0,
    focus: null,
    anchor: null,
    opened: [],
    filter: "",
    conflictsOnly: false,
    reveal: null,
    summary: "",
    description: "",
    coAuthors: [],
    amend: false,
    busy: null,
    refreshing: false,
    edits: 0,
    picks: 0,
    checks: 0,
    branches: null,
    tags: null,
    signTags: false,
    tagDeletions: [],
    unpushed: {},
    stashes: null,
    stash: null,
    stashFiles: null,
    stashFile: null,
    remotes: null,
    syncing: null,
    fetchError: null,
    view: "changes",
    historyFilter: emptyHistoryQuery(),
    commits: null,
    commitsEnd: false,
    historyLanes: 0,
    historyReading: false,
    historyStopped: false,
    historyError: null,
    commit: null,
    commitInfo: null,
    commitBody: null,
    commitSignature: null,
    commitFiles: null,
    commitRenames: 0,
    commitRenamesSkipped: false,
    commitRenamesLooking: false,
    commitRenamesFailed: false,
    commitFile: null,
    historyQuery: "",
    found: null,
    foundTotal: 0,
    historyMode: "commits",
    reflog: null,
    reflogEnd: false,
    compare: null,
    incoming: null,
    blame: null,
    requestKey: null,
    requestFiles: null,
    requestFile: null,
  };
}

// Rows of the changes list are told apart by kind, since a folded untracked folder is a file row ending with "/" too.
export function fileKey(path: string): string {
  return `f:${path}`;
}

export function folderKey(path: string): string {
  return `d:${path}`;
}

export function splitKeys(keys: Iterable<string>): { files: string[], folders: string[] } {
  const files: string[] = [];
  const folders: string[] = [];
  for (const key of keys) {
    if (key.startsWith("d:")) folders.push(key.slice(2));
    else files.push(key.slice(2));
  }
  return { files, folders };
}

function clearPicks(state: GitTab) {
  state.selected = null;
  state.picked = {};
  state.pickedCount = 0;
  state.focus = null;
  state.anchor = null;
}

// A lone picked file shows its diff.
function putPicks(state: GitTab, keys: string[], focus: string | null, anchor: string | null) {
  const wanted = new Set(keys);
  for (const key of Object.keys(state.picked)) {
    if (!wanted.has(key)) delete state.picked[key];
  }
  for (const key of wanted) {
    if (!state.picked[key]) state.picked[key] = true;
  }
  state.pickedCount = wanted.size;
  state.focus = focus;
  state.anchor = anchor;
  const only = state.pickedCount === 1 && keys[0].startsWith("f:") ? keys[0].slice(2) : null;
  if (only === null) state.selected = null;
  else if (state.selected) Object.assign(state.selected, { section: "all", path: only });
  else state.selected = { section: "all", path: only };
}

function gitProblem(error: unknown): string | null {
  return isAppError(error) && error.detail.kind === "git" ? error.detail.problem : null;
}

// What the branch list shows changes when one of these does.
function branchKey(status: StatusSummary | null): string {
  const branch = status?.branch;
  return branch ? `${branch.name}|${branch.commit}|${branch.upstream}` : "";
}

// A list loaded again keeps the rows that didn't change, so what reads them doesn't run again. `key` tells rows apart.
function putList<T extends object>(current: T[] | null, fresh: T[], key: string): T[] {
  if (!current) return fresh;
  reconcile(fresh, key)(current);
  return current;
}

function putRemotes(state: GitTab, remotes: RemotesInfo) {
  if (state.remotes) reconcile(remotes, "name")(state.remotes);
  else state.remotes = remotes;
}

// Only the fields that moved change, so what reads the others doesn't run again.
function putStatus(state: GitTab, status: StatusSummary) {
  if (status.conflicts === 0) state.conflictsOnly = false;
  if (!state.status) {
    state.status = status;
    return;
  }
  const { branch, ...rest } = status;
  const { operation, ...branchRest } = branch;
  Object.assign(state.status, rest);
  Object.assign(state.status.branch, branchRest);
  putOperation(state.status.branch, operation);
}

function putOperation(branch: StatusSummary["branch"], operation: GitOperation | null) {
  const current = branch.operation;
  if (!operation || !current) {
    branch.operation = operation;
    return;
  }
  const { stoppedAt, ...fields } = operation;
  Object.assign(current, fields);
  if (stoppedAt && current.stoppedAt) Object.assign(current.stoppedAt, stoppedAt);
  else current.stoppedAt = stoppedAt;
}

function isTooLarge(error: unknown): boolean {
  return gitProblem(error) === "tooLarge";
}

function useGitStateInner() {
  const workspace = useWorkspaceState;
  const { pushError, pushToast } = useToastState;
  const [store, writeStore] = createStore<{ tabs: Record<string, GitTab> }>({ tabs: {} });
  const setStore = immediateWrite(writeStore);
  const [repositories, setRepositories] = createSignal<Repository[]>([]);
  const [lastOpened, setLastOpened] = createSignal<string | null>(null);
  const [loaded, setLoaded] = createSignal(false);
  const editTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const queues = new Map<string, Promise<void>>();

  function tab(id: string): GitTab | undefined {
    return store.tabs[id];
  }

  function setTab(tabId: string, change: (state: GitTab) => void) {
    setStore(state => {
      const current = state.tabs[tabId];
      if (current) change(current);
    });
  }

  // What the forge commands know the tab's repository by. A submodule has its own place, a worktree is at its
  // repository's. Must match Rust's `OpenRepo.place`.
  function placeOf(tabId: string): string | null {
    const current = tab(tabId);
    if (!current?.repositoryId) return null;
    return current.insideKind === "submodule" ? `${current.repositoryId}|${current.inside}` : current.repositoryId;
  }

  // From the remotes of what the tab has open, so a submodule's own.
  function forgeOfTab(tabId: string): RepositoryForge | null {
    const remotes = tab(tabId)?.remotes?.remotes;
    return remotes ? forgeOf({ remotes }, useForgeState.accounts()) : null;
  }

  function repository(id: string | null): Repository | undefined {
    return id ? repositories().find(item => item.id === id) : undefined;
  }

  // The last opened ones, newest first.
  function recentRepositories(): Repository[] {
    return useSettingsState.settings.recentConnections
      .flatMap(item => (item.kind === "git" ? [repository(item.id)] : []))
      .filter((found): found is Repository => Boolean(found))
      .slice(0, RECENT_REPOSITORIES);
  }

  const [editors, setEditors] = createSignal<EditorList | null>(null);
  let loadingEditors: Promise<EditorList | null> | null = null;

  // Looked for again on every call, since an editor can be installed while Fran runs.
  function loadEditors(): Promise<EditorList | null> {
    loadingEditors ??= safeInvoke("git_editors")
      .then(list => {
        setEditors(list);
        return list;
      })
      .catch(error => {
        pushError(error);
        return null;
      })
      .finally(() => {
        loadingEditors = null;
      });
    return loadingEditors;
  }

  // A repository's own editor, then the one picked in Settings, then the first one found. One that's gone is passed
  // over, like Rust does when it opens a file.
  function editorFor(repositoryId: string | null): { id: string, name: string, opensFolders: boolean } | null {
    const list = editors();
    if (!list) return null;
    function known(id: string | null | undefined) {
      if (!id) return null;
      const custom = list!.custom.find(editor => editor.id === id);
      return list!.found.find(editor => editor.id === id) ?? (custom ? { ...custom, opensFolders: true } : null);
    }
    return known(repositoryId ? list.repositories[repositoryId] : null) ?? known(list.chosen) ?? list.found[0] ?? null;
  }

  async function openRepositoryInEditor(repositoryId: string) {
    try {
      await safeInvoke("git_open_repository_in_editor", { repository: repositoryId });
    } catch (error) {
      pushError(error);
    }
  }

  // `line` counts from 1.
  async function openInEditor(tabId: string, path: string, line?: number) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return;
    try {
      await safeInvoke("git_open_in_editor", { checkout, repository: current.repositoryId, path, line: line ?? null });
    } catch (error) {
      pushError(error);
    }
  }

  async function setEditor(editor: string | null) {
    try {
      await safeInvoke("git_set_editor", { editor });
    } catch (error) {
      pushError(error);
    }
    await loadEditors();
  }

  async function setRepositoryEditor(repositoryId: string, editor: string | null) {
    try {
      await safeInvoke("git_set_repository_editor", { repository: repositoryId, editor });
    } catch (error) {
      pushError(error);
    }
    await loadEditors();
  }

  async function saveCustomEditor(draft: CustomEditorDraft): Promise<boolean> {
    try {
      await safeInvoke("git_save_custom_editor", { editor: draft });
      await loadEditors();
      return true;
    } catch (error) {
      pushError(error);
      return false;
    }
  }

  async function removeCustomEditor(id: string) {
    const editor = editors()?.custom.find(item => item.id === id);
    const confirmed = await usePromptState.confirm({
      title: `Remove ${editor?.name ?? "this editor"}?`,
      message: "Repositories that open files in it go back to the editor picked here.",
      confirmLabel: "Remove",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await safeInvoke("git_remove_custom_editor", { id });
    } catch (error) {
      pushError(error);
    }
    await loadEditors();
  }

  const [terminals, setTerminals] = createSignal<TerminalList | null>(null);
  let loadingTerminals: Promise<TerminalList | null> | null = null;

  // Looked for again on every call, like editors.
  function loadTerminals(): Promise<TerminalList | null> {
    loadingTerminals ??= safeInvoke("git_terminals")
      .then(list => {
        setTerminals(list);
        return list;
      })
      .catch(error => {
        pushError(error);
        return null;
      })
      .finally(() => {
        loadingTerminals = null;
      });
    return loadingTerminals;
  }

  // The same order Rust follows: the repository's own, the one picked in Settings, the first one found.
  function terminalFor(repositoryId: string | null): { id: string, name: string } | null {
    const list = terminals();
    if (!list) return null;
    function known(id: string | null | undefined) {
      if (!id) return null;
      return list!.found.find(terminal => terminal.id === id) ?? list!.custom.find(terminal => terminal.id === id) ?? null;
    }
    return known(repositoryId ? list.repositories[repositoryId] : null) ?? known(list.chosen) ?? list.found[0] ?? null;
  }

  // In the folder the tab has open, a worktree or submodule too, else the repository's own. A folder on an SSH host
  // opens Fran's own terminal on that host, in the folder.
  async function openTerminal(repositoryId: string, tabId: string | null = null) {
    const checkout = tabId && tab(tabId)?.repositoryId === repositoryId ? tab(tabId)?.checkout ?? null : null;
    const remote = sshFolder(folderPath(repositoryId, checkout ? tabId : null));
    if (remote) {
      const terminals = (await import("./terminalState")).default;
      terminals.open(remote.hostId, remote.folder);
      return;
    }
    try {
      await safeInvoke("git_open_terminal", { repository: repositoryId, checkout });
    } catch (error) {
      pushError(error);
    }
  }

  async function setTerminal(terminal: string | null) {
    try {
      await safeInvoke("git_set_terminal", { terminal });
    } catch (error) {
      pushError(error);
    }
    await loadTerminals();
  }

  async function setRepositoryTerminal(repositoryId: string, terminal: string | null) {
    try {
      await safeInvoke("git_set_repository_terminal", { repository: repositoryId, terminal });
    } catch (error) {
      pushError(error);
    }
    await loadTerminals();
  }

  async function saveCustomTerminal(draft: CustomTerminalDraft): Promise<boolean> {
    try {
      await safeInvoke("git_save_custom_terminal", { terminal: draft });
      await loadTerminals();
      return true;
    } catch (error) {
      pushError(error);
      return false;
    }
  }

  async function removeCustomTerminal(id: string) {
    const terminal = terminals()?.custom.find(item => item.id === id);
    const confirmed = await usePromptState.confirm({
      title: `Remove ${terminal?.name ?? "this terminal"}?`,
      message: "Repositories that open in it go back to the terminal picked here.",
      confirmLabel: "Remove",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await safeInvoke("git_remove_custom_terminal", { id });
    } catch (error) {
      pushError(error);
    }
    await loadTerminals();
  }

  let loadingRepositories = false;

  // For what lists repositories outside the Git tab, like Home.
  function ensureLoaded() {
    if (!loaded() && !loadingRepositories) void loadRepositories();
  }

  async function loadRepositories() {
    loadingRepositories = true;
    try {
      const list = await safeInvoke("git_list_repositories");
      setRepositories(list.repositories);
      setLastOpened(list.lastOpened);
      // Accounts too, and what each repository's forge is, since its remotes or account may have changed.
      void useForgeState.load();
      void loadAllChildren();
      void loadRepositoryChanges();
      if (!editors()) void loadEditors();
      if (!terminals()) void loadTerminals();
    } catch (error) {
      pushError(error);
    } finally {
      loadingRepositories = false;
      setLoaded(true);
    }
  }

  const gitTabIds = () => workspace.store.globalTabs.flatMap(globalTab => (globalTab.kind === "git" ? [globalTab.id] : []));
  let lastShownTab: string | null = null;

  // With `repositoryId`, the tab that has it or a worktree of it open, else a new tab for it. Without, the Git tab shown
  // last, else a new one. Returns the tab.
  async function openGit(repositoryId?: string): Promise<string> {
    if (!loaded()) await loadRepositories();
    const open = gitTabIds();
    if (repositoryId) {
      const showing = open.find(id => tab(id)?.repositoryId === repositoryId && !tab(id)?.inside) ?? open.find(id => placeOf(id) === repositoryId);
      if (!showing) return openInNewTab(repositoryId);
      workspace.activateGlobalTab(showing);
      return showing;
    }
    const last = lastShownTab && open.includes(lastShownTab) ? lastShownTab : open.at(-1);
    if (last) {
      workspace.activateGlobalTab(last);
      return last;
    }
    // Only one asked for by name asks how to get it here. Otherwise the tab starts with one that's on this computer.
    const here = (id: string | null) => (id && repository(id)?.path ? id : null);
    return openInNewTab(here(lastOpened()) ?? repositories().find(item => item.path)?.id ?? null);
  }

  // A Git tab next to the open ones, starting with a repository that no other tab has open.
  async function openNewGitTab() {
    if (!loaded()) await loadRepositories();
    const taken = new Set(gitTabIds().map(id => tab(id)?.repositoryId));
    const here = (id: string | null) => (id && repository(id)?.path && !taken.has(id) ? id : null);
    await openInNewTab(here(lastOpened()) ?? repositories().find(item => item.path && !taken.has(item.id))?.id ?? null);
  }

  async function openInNewTab(repositoryId: string | null): Promise<string> {
    const id = generateId();
    setStore(state => {
      state.tabs[id] = emptyTab(id, null);
    });
    workspace.addGlobalTab({ id, kind: "git" });
    if (repositoryId && repository(repositoryId)) await selectRepository(id, repositoryId);
    return id;
  }

  async function closeCheckout(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    setTab(tabId, state => {
      state.checkout = null;
      state.status = null;
      state.watchLimited = false;
      state.watchPolled = false;
      clearPicks(state);
    });
    await safeInvoke("git_close", { checkout }).catch(() => undefined);
  }

  // `inside` opens one of the repository's worktrees or a submodule instead.
  async function selectRepository(tabId: string, repositoryId: string, inside: Inside | null = null) {
    const saved = repository(repositoryId);
    if (saved && !saved.path) {
      await placeRepository(tabId, repositoryId);
      return;
    }
    if (tab(tabId)?.busy) {
      pushToast("Wait for the running change to finish first");
      return;
    }
    await closeCheckout(tabId);
    setTab(tabId, state => {
      // The filter's fields are set in place, since a new object would make every reader of it run again.
      const { historyFilter, ...fresh } = emptyTab(tabId, repositoryId);
      Object.assign(state, fresh);
      Object.assign(state.historyFilter, historyFilter);
      state.inside = inside?.path ?? null;
      state.insideLabel = inside?.label ?? null;
      state.insideKind = inside?.kind ?? null;
      state.opening = true;
    });

    // Events can arrive before the open call returns, and belong to the checkout it returns.
    let checkout: string | null = null;
    const early: GitEvent[] = [];
    const events = new Channel<GitEvent>();
    events.onmessage = event => {
      if (checkout === null) early.push(event);
      else onEvent(tabId, checkout, event);
    };

    try {
      const remote = sshFolder(saved?.path);
      if (remote) hostsTurnedDown.delete(remote.hostId);
      if (remote && !await connectHost(remote.hostId)) {
        setTab(tabId, state => {
          state.opening = false;
          state.openError = "Fran couldn't log in to the repository's SSH host";
        });
        return;
      }
      const opened = await safeInvoke("git_open", { repository: repositoryId, inside: inside?.path ?? null, events });
      if (tab(tabId)?.repositoryId !== repositoryId || tab(tabId)?.inside !== (inside?.path ?? null)) {
        await safeInvoke("git_close", { checkout: opened.id }).catch(() => undefined);
        return;
      }
      checkout = opened.id;
      setTab(tabId, state => {
        state.checkout = opened.id;
        state.root = opened.root;
        state.status = opened.status;
        state.opened = opened.open;
        state.opening = false;
      });
      setLastOpened(repositoryId);
      workspace.rememberRecent(repositoryId, "git");
      void loadBranches(tabId);
      void loadTags(tabId);
      void loadStashes(tabId);
      void loadUnpushed(tabId);
      void loadRemotes(tabId).then(() => {
        void fetchIfStale(tabId);
        void loadRemoteTags(tabId);
      });
      void loadHistory(tabId, true);
      for (const event of early.splice(0)) onEvent(tabId, opened.id, event);
    } catch (error) {
      setTab(tabId, state => {
        state.opening = false;
        state.openError = errorMessage(error);
        state.openUntrusted = gitProblem(error) === "untrustedFolder";
      });
    }
  }

  function onEvent(tabId: string, checkout: string, event: GitEvent) {
    if (tab(tabId)?.checkout !== checkout) return;
    if (event.kind === "status") {
      const status = event.status;
      const before = branchKey(tab(tabId)?.status ?? null);
      const aheadBefore = tab(tabId)?.status?.branch.ahead;
      const stashesBefore = tab(tabId)?.status?.branch.stashes;
      setTab(tabId, state => {
        if (!state.status || status.version >= state.status.version) putStatus(state, status);
      });
      void prunePicks(tabId);
      if (status.fresh) void pruneOpenFolders(tabId, checkout);
      if (status.branch.stashes !== stashesBefore) void loadStashes(tabId);
      if (branchKey(status) !== before || status.branch.ahead !== aheadBefore) void loadUnpushed(tabId);
      if (branchKey(status) !== before) {
        void loadBranches(tabId);
        void loadRemotes(tabId);
        void reloadHistory(tabId);
        if (tab(tabId)?.historyMode === "reflog") void loadReflog(tabId, true);
        if (tab(tabId)?.historyMode === "compare") void loadCompare(tabId, "compare");
      }
    } else if (event.kind === "refreshFailed") {
      setTab(tabId, state => {
        state.refreshError = event.message;
      });
    } else if (event.kind === "watchLimited") {
      setTab(tabId, state => {
        state.watchLimited = true;
        state.watchPolled = event.polled;
      });
    } else {
      clearTimeout(editTimers.get(tabId));
      editTimers.set(tabId, setTimeout(() => {
        editTimers.delete(tabId);
        setTab(tabId, state => {
          state.edits += 1;
        });
      }, EDITS_SETTLE_MS));
    }
  }

  async function turnOnSpeedups(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    setTab(tabId, state => {
      state.turningOnSpeedups = true;
    });
    try {
      await safeInvoke("git_turn_on_speedups", { checkout });
      pushToast("Git's speed-ups are on for this repository");
      setTab(tabId, state => {
        state.speedups = null;
      });
    } catch (error) {
      reportError(tabId, error);
    } finally {
      setTab(tabId, state => {
        state.turningOnSpeedups = false;
      });
    }
  }

  // `forGood` doesn't ask again for this repository.
  async function declineSpeedups(tabId: string, forGood: boolean) {
    const repositoryId = tab(tabId)?.repositoryId;
    setTab(tabId, state => {
      state.speedups = null;
    });
    if (!forGood || !repositoryId) return;
    try {
      await safeInvoke("git_decline_speedups", { repository: repositoryId });
    } catch (error) {
      pushError(error);
    }
  }

  // Several calls at once only keep the answer to the last one.
  const branchRequests = new Map<string, number>();

  async function loadBranches(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    const request = (branchRequests.get(tabId) ?? 0) + 1;
    branchRequests.set(tabId, request);
    try {
      const branches = await safeInvoke("git_branches", { checkout });
      if (branchRequests.get(tabId) !== request || tab(tabId)?.checkout !== checkout) return;
      const tips = (list: BranchInfo[] | null) => (list ?? []).map(branch => `${branch.name}:${branch.commit}`).join("\n");
      const moved = tab(tabId)?.branches !== null && tips(tab(tabId)?.branches ?? null) !== tips(branches);
      // A new list each time, since the branch picker reads it once as plain data and only follows the list itself.
      setTab(tabId, state => {
        state.branches = branches;
      });

      const filter = tab(tabId)?.historyFilter;
      const checkedOut = branches.find(branch => branch.current)?.name;
      const nowCheckedOut = Boolean(checkedOut) && filter?.branch === `refs/heads/${checkedOut}`;
      if (nowCheckedOut) {
        setHistoryFilter(tabId, { branch: null });
        return;
      }

      // History showing other branches follows them too, like ones a fetch moved.
      const showsOthers = filter?.allBranches || filter?.branch;
      if (moved && showsOthers) void reloadHistory(tabId);
    } catch {
      // The picker shows what it had, and the next change asks again.
    }
  }

  const tagRequests = new Map<string, number>();

  async function loadTags(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    const request = (tagRequests.get(tabId) ?? 0) + 1;
    tagRequests.set(tabId, request);
    try {
      const list = await safeInvoke("git_tags", { checkout });
      if (tagRequests.get(tabId) !== request || tab(tabId)?.checkout !== checkout) return;
      setTab(tabId, state => {
        state.tags = list.tags;
        state.signTags = list.signByDefault;
        state.tagDeletions = list.deleting;
      });
    } catch {
      // The list keeps what it had, and the next change asks again.
    }
  }

  // The tag dialog, for which tab and commit.
  const [tagFor, setTagFor] = createSignal<{ tabId: string, commit: CommitSummary } | null>(null);

  function openNewTag(tabId: string, commit: CommitSummary) {
    setTagFor({ tabId, commit });
  }

  function closeNewTag() {
    setTagFor(null);
  }

  // True once it's made. `keptLocal` keeps it off the remote when pushing.
  async function createTag(tabId: string, tag: NewTag, keptLocal: boolean): Promise<boolean> {
    const done = await run(tabId, { kind: "branch", label: `Tagging ${tag.name}` }, async checkout => {
      await safeInvoke("git_create_tag", { checkout, tag });
      if (keptLocal) await safeInvoke("git_keep_tag_local", { checkout, name: tag.name, kept: true });
      return true;
    });
    void loadTags(tabId);
    return done === true;
  }

  async function keepTagLocal(tabId: string, name: string, kept: boolean) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    try {
      await safeInvoke("git_keep_tag_local", { checkout, name, kept });
    } catch (error) {
      pushError(error);
    }
    void loadTags(tabId);
  }

  async function checkoutTag(tabId: string, tag: TagInfo) {
    if (!tag.commit) return;
    const confirmed = await usePromptState.confirm({
      title: `Check out ${tag.name}?`,
      message: "You'll be on its commit with no branch. Commits made here belong to no branch until you create one.",
      confirmLabel: "Check out",
    });
    if (!confirmed) return;
    const commit = tag.commit;
    await switchTo(tabId, `Checking out ${tag.name}`, checkout => safeInvoke("git_checkout_commit", { checkout, commit }));
  }

  // Then puts the submodules the switch left behind on the commits the new HEAD records. Says whether it switched.
  async function switchTo(tabId: string, label: string, call: (checkout: string) => Promise<string[]>): Promise<boolean> {
    const stale = await run(tabId, { kind: "branch", label }, call);
    if (stale === undefined) return false;
    if (stale.length > 0) await updateSubmodules(tabId, stale);
    return true;
  }

  // A tag the remote has goes from it with the next push too, unless it's kept local or "Only delete it here" is
  // ticked. Undo brings back the local one.
  async function deleteTag(tabId: string, name: string) {
    const current = tab(tabId);
    const remote = current?.remotes?.default;
    const tag = current?.tags?.find(item => item.name === name);
    const pushed = Boolean(remote) && tag?.onRemote === true && !tag.keptLocal;
    const undo = "Undo brings it back while git still has what it pointed at.";
    const title = `Delete tag ${name}?`;
    const answer = pushed && useSettingsState.settings.git.pushTags
      ? await usePromptState.confirmWithOption({
        title,
        message: `It's deleted on ${remote} too with your next push. ${undo}`,
        confirmLabel: "Delete",
        danger: true,
        option: "Only delete it here",
      })
      : await usePromptState.confirm({
        title,
        message: pushed ? `It stays on ${remote}, since pushes don't change tags (Settings > Git). ${undo}` : undo,
        confirmLabel: "Delete",
        danger: true,
      }).then(confirmed => (confirmed ? { option: false } : null));
    if (!answer) return;
    const onlyHere = answer.option;
    await run(tabId, { kind: "branch", label: `Deleting tag ${name}` }, checkout => safeInvoke("git_delete_tag", { checkout, name, onlyHere }));
    void loadTags(tabId);
  }

  // `name` null pushes every tag.
  async function pushTags(tabId: string, name: string | null) {
    const label = name ? `Pushing ${name}` : "Pushing tags";
    try {
      await talkToRemote(tabId, "push", label, false, async (checkout, operation, events) => {
        await safeInvoke("git_push_tags", { checkout, name, operation, events });
        return safeInvoke("git_remotes", { checkout });
      });
    } catch (error) {
      failed(tabId, name ? `Couldn't push ${name}` : "Couldn't push the tags", error);
    }
    void loadTags(tabId);
  }

  // Which tags the remote has, asked once a repository is open. Fetches, pulls and tag pushes ask again in Rust.
  async function loadUnpushed(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    const branch = tab(tabId)?.status?.branch;
    const ids = checkout && branch?.name && (!branch.upstream || (branch.ahead ?? 0) > 0) ? await safeInvoke("git_unpushed_commits", { checkout }).catch(() => []) : [];
    if (tab(tabId)?.checkout !== checkout) return;
    setTab(tabId, state => {
      state.unpushed = Object.fromEntries(ids.map(id => [id, true]));
    });
  }

  async function loadRemoteTags(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout || !tab(tabId)?.remotes?.default) return;
    await safeInvoke("git_refresh_remote_tags", { checkout }).catch(() => undefined);
    if (tab(tabId)?.checkout === checkout) void loadTags(tabId);
  }


  const stashRequests = new Map<string, number>();

  // The picked stash stays picked while it's still there, else the newest is picked.
  async function loadStashes(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    const request = (stashRequests.get(tabId) ?? 0) + 1;
    stashRequests.set(tabId, request);
    try {
      const list = await safeInvoke("git_stashes", { checkout });
      if (stashRequests.get(tabId) !== request || tab(tabId)?.checkout !== checkout) return;
      setTab(tabId, state => {
        state.stashes = putList(state.stashes, list, "id");
      });
      const picked = tab(tabId)?.stash;
      if (!picked || !list.some(stash => stash.id === picked)) void selectStash(tabId, list[0]?.id ?? null);
    } catch {
      // The list keeps what it had, and the next change asks again.
    }
  }

  async function selectStash(tabId: string, id: string | null) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout || tab(tabId)?.stash === id) return;
    setTab(tabId, state => {
      state.stash = id;
      state.stashFiles = null;
      state.stashFile = null;
    });
    if (!id) return;
    try {
      const files = await safeInvoke("git_stash_files", { checkout, id });
      setTab(tabId, state => {
        if (state.checkout !== checkout || state.stash !== id) return;
        state.stashFiles = files;
        state.stashFile = files[0]?.path ?? null;
      });
    } catch (error) {
      pushError(error);
    }
  }

  function selectStashFile(tabId: string, path: string) {
    setTab(tabId, state => {
      state.stashFile = path;
    });
  }

  // The dialog that makes a stash, for which tab and which picked files.
  const [stashFor, setStashFor] = createSignal<{ tabId: string, paths: string[] } | null>(null);

  function openNewStash(tabId: string, paths: string[] = []) {
    setStashFor({ tabId, paths });
  }

  function closeNewStash() {
    setStashFor(null);
  }

  // True once it's made.
  async function createStash(tabId: string, request: StashRequest): Promise<boolean> {
    const made = await run(tabId, { kind: "files", section: "all", label: "Stashing" }, checkout => safeInvoke("git_stash", { checkout, request }));
    if (made === undefined) return false;
    if (made === null) {
      pushToast("There was nothing to stash");
      return false;
    }
    await loadStashes(tabId);
    void selectStash(tabId, made);
    return true;
  }

  // Asks when the stash was made on another branch or will conflict, in one question when both are true.
  async function stashConfirmed(tabId: string, stash: StashInfo, verb: "Pop" | "Apply", conflict: string | null): Promise<boolean> {
    const here = tab(tabId)?.status?.branch.name;
    const elsewhere = stash.branch && stash.branch !== here ? `This stash was made on ${stash.branch}. Its changes go onto ${here ?? "a commit with no branch"}.` : null;
    if (!elsewhere && !conflict) return true;
    return usePromptState.confirm({
      title: conflict ? `${verb} "${stashTitle(stash)}" with conflicts?` : `${verb} onto ${here ?? "this commit"}?`,
      message: [elsewhere, conflict].filter(Boolean).join("\n\n"),
      confirmLabel: verb,
    });
  }

  // Says first what applying would run into: files git refuses to write over stop it, conflicts ask.
  async function applyStash(tabId: string, stash: StashInfo, drop: boolean) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    let check;
    try {
      check = await safeInvoke("git_stash_check", { checkout, id: stash.id });
    } catch (error) {
      pushError(error);
      return;
    }
    const inTheWay = [...check.overwritten, ...check.existing];
    if (inTheWay.length > 0) {
      const named = inTheWay.length === 1 ? inTheWay[0] : `${inTheWay.length} files, like ${inTheWay[0]},`;
      pushToast(`${named} would be written over. Commit, stash or discard ${inTheWay.length === 1 ? "it" : "them"} first.`, "error", 8000);
      return;
    }
    const named = check.conflicts.length === 1 ? check.conflicts[0] : `${check.conflicts.length} files: ${check.conflicts.slice(0, 5).join(", ")}${check.conflicts.length > 5 ? "…" : ""}`;
    const conflict = check.conflicts.length > 0 ? `It conflicts with the last commit in ${named}. Those get conflict markers to resolve, and the stash is kept.` : null;
    if (!await stashConfirmed(tabId, stash, drop ? "Pop" : "Apply", conflict)) return;
    await run(tabId, { kind: "files", section: "all", label: drop ? "Popping" : "Applying" }, opened => safeInvoke("git_apply_stash", { checkout: opened, id: stash.id, drop }));
    void loadStashes(tabId);
  }

  async function applyStashFiles(tabId: string, stash: StashInfo, paths: string[]) {
    if (!await stashConfirmed(tabId, stash, "Apply", null)) return;
    const done = await run(tabId, { kind: "files", section: "all", label: "Applying" }, async checkout => {
      await safeInvoke("git_apply_stash_files", { checkout, id: stash.id, paths });
      return true;
    });
    if (done) pushToast(paths.length === 1 ? `Applied ${paths[0]} from the stash` : `Applied ${plural(paths.length, "file")} from the stash`);
  }

  async function dropStash(tabId: string, stash: StashInfo) {
    const confirmed = await usePromptState.confirm({
      title: `Drop "${stashTitle(stash)}"?`,
      message: "Undo brings it back while git still has it.",
      confirmLabel: "Drop",
      danger: true,
    });
    if (!confirmed) return;
    await run(tabId, { kind: "files", section: "all", label: "Dropping the stash" }, checkout => safeInvoke("git_drop_stash", { checkout, id: stash.id }));
    void loadStashes(tabId);
  }

  async function renameStash(tabId: string, stash: StashInfo) {
    const message = await usePromptState.askForText({ title: "Rename stash", label: "Name", initial: stash.message, confirmLabel: "Rename" });
    if (!message?.trim() || message.trim() === stash.message) return;
    await run(tabId, { kind: "files", section: "all", label: "Renaming the stash" }, checkout => safeInvoke("git_rename_stash", { checkout, id: stash.id, message: message.trim() }));
    void loadStashes(tabId);
  }

  async function stashToBranch(tabId: string, stash: StashInfo) {
    const name = await askForBranchName(tabId, { title: "New branch from the stash", label: "Name", confirmLabel: "Create" });
    if (!name) return;
    await run(tabId, { kind: "branch", label: `Creating ${name}` }, checkout => safeInvoke("git_stash_branch", { checkout, id: stash.id, name }));
    void loadStashes(tabId);
    void loadBranches(tabId);
  }

  async function copyStashPatch(tabId: string, id: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    try {
      await copyText(await safeInvoke("git_stash_patch", { checkout, id }));
      pushToast("Copied the stash as a patch");
    } catch (error) {
      pushError(error);
    }
  }

  // Changes on the branch being left: brought along, stashed there, or asked about, as Settings > Git says. False
  // when the switch shouldn't go on.
  async function settleChanges(tabId: string, to: string): Promise<boolean> {
    const current = tab(tabId);
    const changed = current?.status?.all ?? 0;
    const from = current?.status?.branch.name;
    if (!current || changed === 0 || !from) return true;
    let how = useSettingsState.settings.git.switchWithChanges;
    if (how === "ask") {
      const answer = await usePromptState.choose({
        title: `Switch to ${to} with your changes?`,
        message: `You have ${plural(changed, "changed file")}. Bring them to ${to}, or stash them on ${from} and get them back when you return.`,
        confirmLabel: "Bring them",
        otherLabel: "Stash them",
        option: "Do this every time",
      });
      if (!answer) return false;
      how = answer.choice === "confirm" ? "bring" : "stash";
      if (answer.option) void useSettingsState.updateGit({ switchWithChanges: how });
    }
    if (how === "bring") return true;
    const request: StashRequest = { message: leftOn(from), scope: { kind: "everything" }, untracked: true, ignored: false };
    const made = await run(tabId, { kind: "branch", label: "Stashing" }, checkout => safeInvoke("git_stash", { checkout, request }));
    return made !== undefined;
  }

  // Back on a branch whose changes were stashed when leaving it, they're offered back.
  async function offerStashBack(tabId: string, branch: string) {
    await loadStashes(tabId);
    const waiting = tab(tabId)?.stashes?.find(stash => stash.branch === branch && (stash.byDesktop || stash.message === leftOn(branch)));
    if (!waiting) return;
    const back = await usePromptState.confirm({
      title: `Bring back your changes on ${branch}?`,
      message: `${plural(waiting.files, "file")} were stashed when you left ${branch}, ${formatAgo(waiting.createdAt * 1000)}.`,
      confirmLabel: "Bring them back",
    });
    if (back) await applyStash(tabId, waiting, true);
  }

  // The picker's rows under each repository or submodule, by `childrenKey`, and which ones are open.
  const [childStore, writeChildStore] = createStore<{ lists: Record<string, RepositoryChild[]>, open: Record<string, true> }>({ lists: {}, open: {} });
  const setChildStore = immediateWrite(writeChildStore);

  function childrenKey(repositoryId: string, inside: string | null): string {
    return `${repositoryId}\n${inside ?? ""}`;
  }

  function childrenOf(repositoryId: string, inside: string | null): RepositoryChild[] | null {
    return childStore.lists[childrenKey(repositoryId, inside)] ?? null;
  }

  function childrenOpen(repositoryId: string, inside: string | null): boolean {
    return Boolean(childStore.open[childrenKey(repositoryId, inside)]);
  }

  // Repositories with worktrees or submodules, so only they get an arrow before their tree was read.
  const [withChildren, setWithChildren] = createSignal<ReadonlySet<string>>(new Set());

  // Every tree is read ahead, so opening one shows it at once.
  async function loadAllChildren() {
    try {
      const found = new Set(await safeInvoke("git_repositories_with_children"));
      setWithChildren(found);
      for (const repositoryId of found) void loadChildren(repositoryId, null);
    } catch {
      // The arrows stay as they were, and the next look asks again.
    }
  }

  function hasChildren(repositoryId: string): boolean {
    return withChildren().has(repositoryId);
  }

  async function loadChildren(repositoryId: string, inside: string | null) {
    try {
      const found = await safeInvoke("git_repository_children", { repository: repositoryId, inside });
      setChildStore(state => {
        state.lists[childrenKey(repositoryId, inside)] = found;
      });
      for (const child of found) {
        if (child.hasChildren) void loadChildren(repositoryId, child.path);
      }
      if (inside === null && found.length > 0 !== withChildren().has(repositoryId)) {
        const next = new Set(withChildren());
        if (found.length > 0) next.add(repositoryId);
        else next.delete(repositoryId);
        setWithChildren(next);
      }
    } catch (error) {
      pushError(error);
    }
  }

  // Opening shows what was read last at once and reads it again behind it.
  function toggleChildren(repositoryId: string, inside: string | null) {
    const key = childrenKey(repositoryId, inside);
    const opening = !childStore.open[key];
    setChildStore(state => {
      if (opening) state.open[key] = true;
      else delete state.open[key];
    });
    if (opening) void loadChildren(repositoryId, inside);
  }

  // Changed files per repository as last read, for the dot in the picker.
  const [changedCounts, setChangedCounts] = createSignal<Record<string, number>>({});
  let readingChanges = false;
  // Said once, so a read that keeps failing doesn't say so every time the picker opens.
  let lastChangesProblem: string | null = null;

  async function loadRepositoryChanges() {
    if (readingChanges) return;
    readingChanges = true;
    try {
      setChangedCounts(await safeInvoke("git_repository_changes"));
      lastChangesProblem = null;
    } catch (error) {
      const problem = errorMessage(error);
      if (problem !== lastChangesProblem) pushToast(`Couldn't check the repositories for changes. ${problem}`, "error", 7000);
      lastChangesProblem = problem;
    } finally {
      readingChanges = false;
    }
  }

  // A tab that has the repository itself open knows at once, the rest come from the last read.
  function hasChanges(repositoryId: string): boolean {
    const open = Object.values(store.tabs).find(shown => shown.repositoryId === repositoryId && !shown.inside && shown.status);
    if (open?.status) return open.status.all > 0;
    return (changedCounts()[repositoryId] ?? 0) > 0;
  }

  // When the picker opens, since a terminal may have changed what's in them.
  function reloadChildren() {
    void loadAllChildren();
    void loadRepositoryChanges();
  }

  // The worktree dialog, for which tab, and the stash or existing branch it starts from when there's one.
  const [worktreeFor, setWorktreeFor] = createSignal<{ tabId: string, stash: StashInfo | null, branch: string | null } | null>(null);

  function openNewWorktree(tabId: string, stash: StashInfo | null = null, branch: string | null = null) {
    setWorktreeFor({ tabId, stash, branch });
    // A branch made just now isn't in the list the dialog picks from yet.
    if (branch) void loadBranches(tabId);
  }

  function closeNewWorktree() {
    setWorktreeFor(null);
  }

  // Opens the new worktree in the tab once it's there. True once it's made.
  async function createWorktree(tabId: string, path: string, start: WorktreeStart | { kind: "stash", branch: string, stash: string }): Promise<boolean> {
    const repositoryId = tab(tabId)?.repositoryId;
    const done = await run(tabId, { kind: "branch", label: "Making a worktree" }, async checkout => {
      if (start.kind === "stash") await safeInvoke("git_worktree_from_stash", { checkout, path, branch: start.branch, stash: start.stash });
      else await safeInvoke("git_add_worktree", { checkout, path, start });
      return true;
    });
    if (!done || !repositoryId) return false;
    void loadChildren(repositoryId, null);
    void loadBranches(tabId);
    await selectRepository(tabId, repositoryId, { path, label: path.split(/[\\/]/).filter(Boolean).pop() ?? path, kind: "worktree" });
    return true;
  }

  async function removeWorktree(repositoryId: string, child: RepositoryChild) {
    const confirmed = await usePromptState.confirm({
      title: `Remove the worktree ${child.label}?`,
      message: `Its folder ${child.path} is deleted. The branch${child.branch ? ` ${child.branch}` : ""} and its commits stay.`,
      confirmLabel: "Remove",
      danger: true,
    });
    if (!confirmed) return;
    for (const open of Object.values(store.tabs)) {
      if (open.repositoryId === repositoryId && open.inside === child.path) await selectRepository(open.id, repositoryId);
    }
    try {
      await safeInvoke("git_remove_worktree", { repository: repositoryId, path: child.path, force: false });
    } catch (error) {
      const force = await usePromptState.confirm({
        title: `Remove ${child.label} anyway?`,
        message: `${errorMessage(error)}\n\nIts changes and new files are lost with the folder.`,
        confirmLabel: "Remove anyway",
        danger: true,
      });
      if (!force) return;
      try {
        await safeInvoke("git_remove_worktree", { repository: repositoryId, path: child.path, force: true });
      } catch (forced) {
        pushError(forced);
      }
    }
    void loadChildren(repositoryId, null);
  }

  async function lockWorktree(repositoryId: string, child: RepositoryChild) {
    try {
      if (child.locked) {
        await safeInvoke("git_unlock_worktree", { repository: repositoryId, path: child.path });
      } else {
        const reason = await usePromptState.askForText({ title: `Lock ${child.label}`, label: "Why, optional. Git keeps a locked worktree when its folder is missing, like on a disk that's out.", initial: "", confirmLabel: "Lock" });
        if (reason === null) return;
        await safeInvoke("git_lock_worktree", { repository: repositoryId, path: child.path, reason: reason.trim() || null });
      }
    } catch (error) {
      pushError(error);
    }
    void loadChildren(repositoryId, null);
  }

  async function moveWorktree(repositoryId: string, child: RepositoryChild) {
    const to = await usePromptState.askForText({ title: `Move ${child.label}`, label: "New folder", initial: child.path, confirmLabel: "Move" });
    if (!to?.trim() || to.trim() === child.path) return;
    if (Object.values(store.tabs).some(open => open.inside === child.path)) {
      pushToast("Open another folder in the Git tab first, since Fran is using this one");
      return;
    }
    try {
      await safeInvoke("git_move_worktree", { repository: repositoryId, path: child.path, to: to.trim() });
    } catch (error) {
      pushError(error);
    }
    void loadChildren(repositoryId, null);
  }

  async function pruneWorktrees(repositoryId: string) {
    try {
      await safeInvoke("git_prune_worktrees", { repository: repositoryId });
      pushToast("Forgot the worktrees whose folder is gone");
    } catch (error) {
      pushError(error);
    }
    void loadChildren(repositoryId, null);
  }

  // A submodule of what the tab has open, by its path there. The breadcrumb grows by it.
  async function openSubmodule(tabId: string, path: string) {
    const current = tab(tabId);
    if (!current?.repositoryId || !current.root) return;
    const remote = sshFolder(current.root);
    const folder = remote ? sshPath(remote.hostId, fullPath(tabId, path)) : fullPath(tabId, path);
    const label = current.insideLabel ? `${current.insideLabel} / ${path}` : path;
    await selectRepository(tabId, current.repositoryId, { path: folder, label, kind: "submodule" });
  }

  // Submodule changes need their parent open in the tab.
  function refreshSubmodules(tabId: string) {
    const current = tab(tabId);
    if (current?.repositoryId) void loadChildren(current.repositoryId, current.inside);
  }

  // Sets up these submodules, or all of them, at the commits the repository records. Fetches what's missing.
  async function updateSubmodules(tabId: string, paths: string[]) {
    const label = paths.length === 1 ? `Updating ${paths[0]}` : "Updating submodules";
    try {
      await talkToRemote(tabId, "fetch", label, false, (checkout, operation, events) => safeInvoke("git_update_submodules", { checkout, paths, operation, events }));
    } catch (error) {
      failed(tabId, "Couldn't update the submodules", error);
    }
    refreshSubmodules(tabId);
  }

  // After a pull, merge, rebase or undo, also one that stopped at a conflict.
  async function updateSubmodulesLeftBehind(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;

    const paths = await safeInvoke("git_submodules_left_behind", { checkout }).catch(() => []);
    if (paths.length === 0) return;

    const syncing = tab(tabId)?.syncing;
    if (syncing) await remoteWork.get(syncing.operation);

    const sameCheckout = tab(tabId)?.checkout === checkout;
    if (sameCheckout) await updateSubmodules(tabId, paths);
  }

  async function checkOutRecordedCommit(tabId: string, path: string, event?: MouseEvent) {
    if (!skipsConfirm(event)) {
      const confirmed = await usePromptState.confirm({
        title: `Check out the commit this repository has for ${path}?`,
        message: "It leaves the commit it's on now. Commits made there stay on their branch, or only in its reflog when they're on none.",
        confirmLabel: "Check out",
      });
      if (!confirmed) return;
    }
    await updateSubmodules(tabId, [path]);
  }

  async function addSubmodule(tabId: string) {
    const url = await usePromptState.askForText({ title: "Add a submodule", label: "Address of its repository", initial: "", confirmLabel: "Next" });
    if (!url?.trim()) return;
    const suggested = await safeInvoke("git_clone_start", { url: url.trim() }).then(start => start.name ?? "").catch(() => "");
    const path = await usePromptState.askForText({ title: "Add a submodule", label: "Folder in this repository", initial: suggested, confirmLabel: "Add" });
    if (!path?.trim()) return;
    try {
      await talkToRemote(tabId, "fetch", `Adding ${path.trim()}`, false, (checkout, operation, events) => safeInvoke("git_add_submodule", { checkout, url: url.trim(), path: path.trim(), operation, events }));
    } catch (error) {
      failed(tabId, "Couldn't add the submodule", error);
    }
    refreshSubmodules(tabId);
  }

  async function removeSubmodule(tabId: string, path: string) {
    const confirmed = await usePromptState.confirm({
      title: `Remove the submodule ${path}?`,
      message: "Its folder is deleted and the removal is staged, ready to commit. Work in it that isn't pushed is lost.",
      confirmLabel: "Remove",
      danger: true,
    });
    if (!confirmed) return;
    await run(tabId, { kind: "files", section: "all", label: `Removing ${path}` }, checkout => safeInvoke("git_remove_submodule", { checkout, path }));
    refreshSubmodules(tabId);
  }

  async function setSubmoduleUrl(tabId: string, path: string, current: string | null) {
    const url = await usePromptState.askForText({ title: `Address of ${path}`, label: "Address", initial: current ?? "", confirmLabel: "Save" });
    if (!url?.trim() || url.trim() === current) return;
    await run(tabId, { kind: "files", section: "all", label: `Changing ${path}` }, checkout => safeInvoke("git_set_submodule_url", { checkout, path, url: url.trim() }));
    refreshSubmodules(tabId);
  }

  async function setSubmoduleBranch(tabId: string, path: string, current: string | null) {
    const branch = await usePromptState.askForText({ title: `Branch ${path} follows`, label: "Branch, empty for the remote's default", initial: current ?? "", confirmLabel: "Save" });
    if (branch === null || branch.trim() === (current ?? "")) return;
    await run(tabId, { kind: "files", section: "all", label: `Changing ${path}` }, checkout => safeInvoke("git_set_submodule_branch", { checkout, path, branch: branch.trim() || null }));
  }

  async function syncSubmodules(tabId: string) {
    await run(tabId, { kind: "files", section: "all", label: "Syncing submodule addresses" }, checkout => safeInvoke("git_sync_submodules", { checkout }));
  }

  // A load from the start wins over one still running. Loading more waits for nothing else to run.
  const historyRequests = new Map<string, number>();
  const historyLoading = new Set<string>();

  // `fromStart` reads the list again, for a branch that moved or other filters. A page that comes back short while git
  // is still reading asks again, so a slow list like a search through changed code fills in as git finds commits.
  async function loadHistory(tabId: string, fromStart: boolean) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return;
    if (!fromStart && (current.commitsEnd || historyLoading.has(tabId))) return;
    const request = (historyRequests.get(tabId) ?? 0) + 1;
    historyRequests.set(tabId, request);
    historyLoading.add(tabId);
    const from = fromStart ? 0 : current.commits?.length ?? 0;
    const query: HistoryQuery = { ...current.historyFilter };
    let more = false;
    try {
      const page = await safeInvoke("git_history_rows", { checkout, query, from, count: HISTORY_PAGE, fresh: fromStart });
      if (historyRequests.get(tabId) !== request || tab(tabId)?.checkout !== checkout) return;
      setTab(tabId, state => {
        if (fromStart) state.commits = putList(state.commits, page.rows, "id");
        else if (state.commits) state.commits.push(...page.rows);
        else state.commits = page.rows;
        state.commitsEnd = page.done && from + page.rows.length >= page.loaded;
        state.historyLanes = page.lanes;
        state.historyReading = !page.done;
        state.historyStopped = page.stopped;
        state.historyError = null;
      });
      more = !page.done && page.rows.length < HISTORY_PAGE;
      // The newest commit is picked when nothing is.
      if (!tab(tabId)?.commit && page.rows[0]) void selectCommit(tabId, page.rows[0]);
    } catch (error) {
      if (historyRequests.get(tabId) !== request) return;
      // A list that can't be read, like a pattern git refuses, says why. Otherwise the next change asks again.
      setTab(tabId, state => {
        state.historyReading = false;
        if (historyCut(state.historyFilter) || state.historyFilter.branch) {
          state.historyError = errorMessage(error);
          state.commits = [];
          state.commitsEnd = true;
        }
      });
    } finally {
      if (historyRequests.get(tabId) === request) historyLoading.delete(tabId);
    }
    if (more) void loadHistory(tabId, false);
  }

  // The list again from the start, then the search over it, which has to rank the new list and not the old one.
  async function reloadHistory(tabId: string) {
    await loadHistory(tabId, true);
    void searchHistory(tabId, true);
  }

  function setHistoryFilter(tabId: string, change: Partial<HistoryQuery>) {
    setTab(tabId, state => {
      Object.assign(state.historyFilter, change);
      state.commits = null;
      state.commitsEnd = false;
      state.historyStopped = false;
      state.historyError = null;
      state.found = null;
      state.foundTotal = 0;
    });
    void reloadHistory(tabId);
  }

  function clearHistoryFilter(tabId: string) {
    setHistoryFilter(tabId, { ...emptyHistoryQuery(), allBranches: tab(tabId)?.historyFilter.allBranches ?? false });
  }

  async function stopHistory(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    await safeInvoke("git_history_stop", { checkout }).catch(() => undefined);
    // The page waiting on git comes back as stopped, which takes the stop button away.
    if (!historyLoading.has(tabId)) void loadHistory(tabId, false);
  }

  const reflogRequests = new Map<string, number>();
  const reflogLoading = new Set<string>();

  async function loadReflog(tabId: string, fromStart: boolean) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return;
    if (!fromStart && (current.reflogEnd || reflogLoading.has(tabId))) return;
    const request = (reflogRequests.get(tabId) ?? 0) + 1;
    reflogRequests.set(tabId, request);
    reflogLoading.add(tabId);
    const skip = fromStart ? 0 : current.reflog?.length ?? 0;
    try {
      const page = await safeInvoke("git_reflog", { checkout, skip, count: HISTORY_PAGE });
      if (reflogRequests.get(tabId) !== request || tab(tabId)?.checkout !== checkout) return;
      setTab(tabId, state => {
        // Entries aren't unique by commit, so a fresh list replaces the old one whole.
        if (fromStart || !state.reflog) state.reflog = page;
        else state.reflog.push(...page);
        state.reflogEnd = page.length < HISTORY_PAGE;
      });
    } catch (error) {
      if (reflogRequests.get(tabId) === request) pushError(error);
    } finally {
      if (reflogRequests.get(tabId) === request) reflogLoading.delete(tabId);
    }
  }

  // Where HEAD has been, in History's place, to go back to a commit nothing else points at anymore.
  function showReflog(tabId: string) {
    setView(tabId, "history");
    setTab(tabId, state => {
      state.historyMode = "reflog";
    });
    void loadReflog(tabId, true);
  }

  function closeReflog(tabId: string) {
    setTab(tabId, state => {
      state.historyMode = "commits";
    });
  }

  // Two branches, tags or commits side by side, in History's place. An empty side waits for a name.
  function openCompare(tabId: string, base: string, other: string) {
    setView(tabId, "history");
    setTab(tabId, state => {
      state.historyMode = "compare";
    });
    startCompare(tabId, "compare", { base, other, direct: tab(tabId)?.compare?.direct ?? false });
  }

  function startCompare(tabId: string, slot: CompareSlot, names: CompareNames) {
    setTab(tabId, state => {
      state[slot] = { ...names, result: null, loading: false, error: null, showing: "range", file: null };
    });
    void loadCompare(tabId, slot, names);
  }

  // What `other` would bring into `base`, for a dialog.
  function showIncoming(tabId: string, base: string, other: string) {
    startCompare(tabId, "incoming", { base, other, direct: false });
  }

  function clearIncoming(tabId: string) {
    setTab(tabId, state => {
      state.incoming = null;
    });
  }

  function setCompare(tabId: string, change: Partial<CompareNames>) {
    const current = tab(tabId)?.compare;
    setTab(tabId, state => {
      if (state.compare) Object.assign(state.compare, change);
    });
    if (current) void loadCompare(tabId, "compare", { base: current.base, other: current.other, direct: current.direct, ...change });
  }

  const compareRequests = new Map<string, number>();

  // `wanted` is passed in, since a write from inside an effect isn't readable back until it ends.
  async function loadCompare(tabId: string, slot: CompareSlot, wanted: CompareNames | null | undefined = tab(tabId)?.[slot]) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout || !wanted) return;
    const key = `${tabId} ${slot}`;
    const request = (compareRequests.get(key) ?? 0) + 1;
    compareRequests.set(key, request);
    const { base, other, direct } = wanted;
    const mine = (change: (compare: CompareState) => void) => setTab(tabId, state => {
      const compare = state[slot];
      if (compareRequests.get(key) === request && state.checkout === checkout && compare) change(compare);
    });
    if (!base.trim() || !other.trim()) {
      mine(compare => {
        compare.result = null;
        compare.error = null;
        compare.loading = false;
      });
      return;
    }
    mine(compare => {
      compare.loading = true;
    });
    try {
      const result = await safeInvoke("git_compare", { checkout, base, other, direct });
      mine(compare => {
        // Merged into the one on screen, so rows that stayed the same don't draw again.
        if (compare.result) reconcile(result, "id")(compare.result);
        else compare.result = result;
        compare.error = null;
        compare.loading = false;
        if (!result.files.some(file => file.path === compare.file)) compare.file = result.files[0]?.path ?? null;
      });
    } catch (error) {
      mine(compare => {
        compare.result = null;
        compare.error = errorMessage(error);
        compare.loading = false;
      });
    }
  }

  function closeCompare(tabId: string) {
    setTab(tabId, state => {
      state.historyMode = "commits";
    });
  }

  function showCompareRange(tabId: string) {
    setTab(tabId, state => {
      if (state.compare) state.compare.showing = "range";
      if (state.blame?.view === "history") state.blame = null;
    });
  }

  function showCompareCommit(tabId: string, commit: CommitSummary) {
    setTab(tabId, state => {
      if (state.compare) state.compare.showing = "commit";
      if (state.blame?.view === "history") state.blame = null;
    });
    void selectCommit(tabId, commit);
  }

  function openBlame(tabId: string, path: string, commit: string | null) {
    setTab(tabId, state => {
      state.blame = { path, commit, view: state.view };
    });
  }

  function closeBlame(tabId: string) {
    setTab(tabId, state => {
      state.blame = null;
    });
  }

  // A commit picked from blame or elsewhere, shown in History among the branch's commits.
  function showCommit(tabId: string, commit: CommitSummary) {
    setView(tabId, "history");
    closeReflog(tabId);
    closeBlame(tabId);
    void selectCommit(tabId, commit);
  }

  function selectCompareFile(tabId: string, slot: CompareSlot, path: string) {
    setTab(tabId, state => {
      const compare = state[slot];
      if (compare) compare.file = path;
    });
  }

  // The picked change request's files, or none while it's loading or nothing is picked.
  function setRequestFiles(tabId: string, key: string | null, files: CommitFileRow[] | null) {
    setTab(tabId, state => {
      state.requestKey = key;
      state.requestFiles = files;
      if (!files?.some(file => file.path === state.requestFile)) state.requestFile = files?.[0]?.path ?? null;
    });
  }

  function selectRequestFile(tabId: string, path: string) {
    setTab(tabId, state => {
      state.requestFile = path;
    });
  }

  // Another branch's or a tag's commits, by its full name, like "refs/heads/main". The newest one is picked.
  function showBranchHistory(tabId: string, branch: string) {
    setView(tabId, "history");
    closeReflog(tabId);
    closeBlame(tabId);
    setHistoryQuery(tabId, "");
    setTab(tabId, state => {
      state.commit = null;
      state.commitInfo = null;
    });
    setHistoryFilter(tabId, { ...emptyHistoryQuery(), branch });
  }

  // Commits that touched the file or folder, on whatever branches History shows.
  // Blame open over History would hide the commits picked from the new list.
  function showFileHistory(tabId: string, path: string) {
    const current = tab(tabId);
    // A file picked outside History is one of the checked out branch.
    const branch = current?.view === "history" ? current.historyFilter.branch : null;

    setView(tabId, "history");
    closeReflog(tabId);
    closeBlame(tabId);
    setHistoryFilter(tabId, { path, lines: null, branch });
  }

  function showLineHistory(tabId: string, lines: LineRange) {
    setView(tabId, "history");
    closeReflog(tabId);
    closeBlame(tabId);
    setHistoryFilter(tabId, { lines, path: null, branch: null });
  }

  function historyOrder(): HistoryOrder {
    return useSettingsState.settings.git.historyOrder;
  }

  function historyGraph(): boolean {
    return useSettingsState.settings.git.historyGraph;
  }

  function setHistoryGraph(shown: boolean) {
    return useSettingsState.updateGit({ historyGraph: shown });
  }

  // Settings are written at once, so the searches below already see the new order.
  async function setHistoryOrder(order: HistoryOrder) {
    const saving = useSettingsState.updateGit({ historyOrder: order });
    for (const open of Object.values(store.tabs)) {
      if (open.historyQuery.trim()) void searchHistory(open.id, true);
    }
    await saving;
  }

  const searchRequests = new Map<string, number>();
  const searchLoading = new Set<string>();
  const searchTimers = new Map<string, ReturnType<typeof setTimeout>>();

  function setHistoryQuery(tabId: string, text: string) {
    setTab(tabId, state => {
      state.historyQuery = text;
      state.found = null;
      state.foundTotal = 0;
    });
    clearTimeout(searchTimers.get(tabId));
    if (!text.trim()) {
      searchRequests.set(tabId, (searchRequests.get(tabId) ?? 0) + 1);
      return;
    }
    searchTimers.set(tabId, setTimeout(() => {
      searchTimers.delete(tabId);
      void searchHistory(tabId, true);
    }, SEARCH_SETTLE_MS));
  }

  // The newest search wins. A selection that doesn't match anymore moves to the first match.
  async function searchHistory(tabId: string, fromStart: boolean) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    const text = current?.historyQuery.trim() ?? "";
    if (!checkout || !text) return;
    const loaded = current.found?.length ?? 0;
    if (!fromStart && (current.found === null || loaded >= current.foundTotal || searchLoading.has(tabId))) return;
    const request = (searchRequests.get(tabId) ?? 0) + 1;
    searchRequests.set(tabId, request);
    searchLoading.add(tabId);
    try {
      const query: HistoryQuery = { ...current.historyFilter };
      const page = await safeInvoke("git_history_search", { checkout, query, text, bestFirst: historyOrder() === "best", from: fromStart ? 0 : loaded, count: HISTORY_PAGE, keep: current.commit });
      if (searchRequests.get(tabId) !== request || tab(tabId)?.checkout !== checkout) return;
      setTab(tabId, state => {
        if (fromStart) state.found = putList(state.found, page.rows, "id");
        else if (state.found) state.found.push(...page.rows);
        else state.found = page.rows;
        state.foundTotal = page.total;
      });
      if (fromStart && page.keptAt === null && page.rows[0]) void selectCommit(tabId, page.rows[0]);
    } catch (error) {
      if (searchRequests.get(tabId) === request) pushError(error);
    } finally {
      if (searchRequests.get(tabId) === request) searchLoading.delete(tabId);
    }
  }

  function setView(tabId: string, view: GitView) {
    setTab(tabId, state => {
      state.view = view;
    });
  }

  async function selectCommit(tabId: string, picked: CommitSummary) {
    const id = picked.id;
    const checkout = tab(tabId)?.checkout;
    if (!checkout || tab(tabId)?.commit === id) return;
    // A copy, since `picked` can be a row of the loaded commits, which the merge below would change in place.
    const info: CommitSummary = { id, parents: [...picked.parents], author: picked.author, email: picked.email, coAuthors: picked.coAuthors.map(person => ({ ...person })), authoredAt: picked.authoredAt, subject: picked.subject };
    setTab(tabId, state => {
      state.commit = id;
      if (state.commitInfo) reconcile(info, null)(state.commitInfo);
      else state.commitInfo = info;
      state.commitBody = null;
      state.commitSignature = null;
      state.commitFiles = null;
      state.commitRenames = 0;
      state.commitRenamesSkipped = false;
      state.commitRenamesLooking = false;
      state.commitRenamesFailed = false;
      state.commitFile = null;
    });
    const setMine = commitSetter(tabId, checkout, id);
    void safeInvoke("git_commit_body", { checkout, commit: id }).then(body => setMine(state => {
      state.commitBody = body.text;
      // A commit picked from blame doesn't come with them.
      if (state.commitInfo?.coAuthors.length === 0) state.commitInfo.coAuthors = body.coAuthors.filter(person => person.email.toLowerCase() !== info.email.toLowerCase());
    }), () => setMine(state => {
      state.commitBody = "";
    }));
    void safeInvoke("git_commit_signature", { checkout, commit: id }).then(signature => setMine(state => {
      state.commitSignature = signature;
    }), () => undefined);
    // Both start at once. Renames take long on a large commit, so the plain list shows first.
    const quick = safeInvoke("git_commit_files", { checkout, commit: id, renames: "none" });
    // Caught here, since it can fail before the plain list is in. The plain list then stays.
    const withRenames = safeInvoke("git_commit_files", { checkout, commit: id, renames: "limited" }).catch(() => null);
    try {
      const list = await quick;
      setMine(state => {
        if (state.commitRenames) return;
        state.commitFiles = list.files;
        state.commitFile = list.files[0]?.path ?? null;
      });
    } catch (error) {
      pushError(error);
    }
    const list = await withRenames;
    setMine(state => {
      if (list) showRenames(state, list);
      else state.commitRenamesFailed = true;
    });
  }

  // Changes the tab only while it still shows that commit of that checkout.
  function commitSetter(tabId: string, checkout: string, id: string) {
    return (change: (state: GitTab) => void) => setTab(tabId, state => {
      if (state.checkout === checkout && state.commit === id) change(state);
    });
  }

  function showRenames(state: GitTab, list: CommitFileList) {
    state.commitFiles = list.files;
    state.commitRenames += 1;
    state.commitRenamesSkipped = list.renamesSkipped;
    // A file picked as deleted may now be the old name of a renamed one.
    if (!list.files.some(file => file.path === state.commitFile)) {
      state.commitFile = list.files.find(file => file.original === state.commitFile)?.path ?? list.files[0]?.path ?? null;
    }
  }

  // Compares every added file with every deleted one, however long that takes.
  async function lookForAllRenames(tabId: string) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    const id = current?.commit;
    if (!checkout || !id || current.commitRenamesLooking) return;
    const setMine = commitSetter(tabId, checkout, id);
    setMine(state => {
      state.commitRenamesLooking = true;
    });
    try {
      const list = await safeInvoke("git_commit_files", { checkout, commit: id, renames: "all" });
      setMine(state => showRenames(state, list));
    } catch (error) {
      pushError(error);
    } finally {
      setMine(state => {
        state.commitRenamesLooking = false;
      });
    }
  }

  function selectCommitFile(tabId: string, path: string) {
    setTab(tabId, state => {
      state.commitFile = path;
    });
  }

  function failed(tabId: string, what: string, error: unknown) {
    if (gitProblem(error) === "locked") void explainLock(tabId, error);
    else if (signInRefused(tabId, error)) void offerSignInAgain(tabId, what);
    else pushToast(`${what}. ${errorMessage(error)}`, "error", 7000);
  }

  // The remote turned down the token of the account Fran signed in with, which was revoked or expired.
  function signInRefused(tabId: string, error: unknown): boolean {
    if (!/authentication failed|returned error: 401|invalid username or (password|token)/i.test(errorMessage(error))) return false;
    const online = forgeOfTab(tabId);
    return Boolean(online && useForgeState.accounts().some(account => account.host === online.host));
  }

  async function offerSignInAgain(tabId: string, what: string) {
    const online = forgeOfTab(tabId);
    if (!online) return;
    const again = await usePromptState.confirm({
      title: `${what}`,
      message: `${online.label} turned down the token of your account there. It may have been revoked or have expired. Sign in again, then try once more.`,
      confirmLabel: "Sign in again",
    });
    if (!again) return;
    if (online.host === GITHUB_HOST) void useForgeState.signIn();
    else useForgeState.openTokenSignIn(online.host);
  }

  // A failed change. A lock another git left says how old it is and who has it open, and offers to remove it once
  // nothing does.
  function reportError(tabId: string, error: unknown) {
    if (gitProblem(error) === "locked") void explainLock(tabId, error);
    else pushError(error);
  }

  async function explainLock(tabId: string, error: unknown) {
    const checkout = tab(tabId)?.checkout;
    const lock = checkout ? await safeInvoke("git_lock_info", { checkout, message: errorMessage(error) }).catch(() => null) : null;
    if (!checkout || !lock) {
      pushError(error);
      return;
    }
    const name = lock.path.split(/[\\/]/).pop() ?? lock.path;
    const made = formatAgo(Date.now() - lock.ageSeconds * 1000);
    const holder = lock.holders[0];
    if (holder) {
      pushToast(`Another git is using this repository. ${holder.name || "A program"} (process ${holder.pid}) has ${name} open, made ${made}. Try again once it's done.`, "error", 9000);
      return;
    }
    const remove = await usePromptState.confirm({
      title: `Remove ${name}?`,
      message: `Git couldn't go on because ${lock.path} is there, made ${made}. No program has it open, so it was most likely left by a git that stopped before it was done. Remove it, then try again.`,
      confirmLabel: "Remove",
      danger: true,
    });
    if (!remove) return;
    try {
      await safeInvoke("git_remove_lock", { checkout, path: lock.path });
      pushToast(`Removed ${name}. Try again.`);
    } catch (removeError) {
      pushError(removeError);
    }
  }

  async function loadRemotes(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    try {
      const remotes = await safeInvoke("git_remotes", { checkout });
      if (tab(tabId)?.checkout !== checkout) return;
      setTab(tabId, state => putRemotes(state, remotes));
    } catch {
      // The sync button keeps what it had.
    }
  }

  // One fetch, pull or push at a time per tab. Its progress and questions come over `events`.
  async function talkToRemote(
    tabId: string,
    kind: GitSyncKind,
    label: string,
    background: boolean,
    work: (checkout: string, operation: string, events: ReturnType<typeof remoteChannel>["events"]) => Promise<RemotesInfo>,
  ): Promise<boolean> {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return false;
    if (current.syncing) {
      if (!background) pushToast(`Wait for ${current.syncing.label.toLowerCase()} to finish first`);
      return false;
    }
    const operation = generateId();
    setTab(tabId, state => {
      state.syncing = { kind, label, progress: null, background, operation, stopping: false, integrating: false };
    });
    const finished = trackRemoteWork(operation);
    // The tab may have moved to another repository by the time git is done.
    function setMine(change: (state: GitTab) => void) {
      setTab(tabId, state => {
        if (state.checkout === checkout) change(state);
      });
    }
    const channel = remoteChannel(progress => setMine(state => {
      if (!state.syncing) return;
      if (state.syncing.progress) Object.assign(state.syncing.progress, progress);
      else state.syncing.progress = progress;
      // Rust names these two steps when a pull's fetch is done.
      if (progress.phase === "Merging" || progress.phase === "Rebasing") state.syncing.integrating = true;
    }));
    try {
      const remotes = await work(checkout, operation, channel.events);
      setMine(state => {
        putRemotes(state, remotes);
        state.fetchError = null;
      });
      // Remote branches can come, go or move without the current branch changing. A fetch or pull brings tags along.
      void loadBranches(tabId);
      if (kind !== "push") void loadTags(tabId);
      return true;
    } catch (error) {
      // Stopped by the user, which needs no message.
      if (gitProblem(error) === "cancelled") return false;
      if (background) {
        setMine(state => {
          state.fetchError = errorMessage(error);
        });
        return false;
      }
      throw error;
    } finally {
      channel.finish();
      setMine(state => {
        state.syncing = null;
      });
      finished();
    }
  }

  // Fetches, pulls, pushes and clones that are running, by operation, so quitting can wait for them.
  const remoteWork = new Map<string, Promise<void>>();

  // Returns what to call once the work is over.
  function trackRemoteWork(operation: string): () => void {
    let finish: () => void = () => {};
    remoteWork.set(operation, new Promise<void>(resolve => {
      finish = resolve;
    }));
    return () => {
      remoteWork.delete(operation);
      finish();
    };
  }

  function cancelSync(tabId: string) {
    const running = tab(tabId)?.syncing;
    if (!running || !canStop(running)) return;
    setTab(tabId, state => {
      if (state.syncing) state.syncing.stopping = true;
    });
    void safeInvoke("git_cancel", { operation: running.operation }).catch(pushError);
  }

  async function fetch(tabId: string, background = false) {
    const remote = tab(tabId)?.remotes?.default ?? "the remote";
    try {
      await talkToRemote(tabId, "fetch", "Fetching", background, (checkout, operation, events) => safeInvoke("git_fetch", { checkout, background, operation, events }));
    } catch (error) {
      failed(tabId, `Couldn't fetch from ${remote}`, error);
    }
  }

  // The repository's own choice, else the git setting. 0 is off.
  function autoFetchMinutes(tabId: string): number {
    return repository(tab(tabId)?.repositoryId ?? null)?.autoFetchMinutes ?? useSettingsState.settings.git.autoFetchMinutes;
  }

  // When each checkout last tried a fetch nobody asked for, so a failing one waits a whole interval too.
  const autoFetchTried = new Map<string, number>();

  // Fetches in the background once the interval passed since the last fetch or try. Nothing is asked, no window
  // opens, and on a metered connection it waits.
  async function fetchIfStale(tabId: string) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    const minutes = autoFetchMinutes(tabId);
    if (!checkout || !minutes || !current.remotes?.default || current.syncing || onBranches(current)) return;
    const last = Math.max(current.remotes.lastFetched ?? 0, autoFetchTried.get(checkout) ?? 0);
    if (Date.now() - last < minutes * 60_000) return;
    if (await safeInvoke("git_network_metered").catch(() => false)) return;
    if (tab(tabId)?.checkout !== checkout) return;
    autoFetchTried.set(checkout, Date.now());
    await fetch(tabId, true);
  }

  async function setAutoFetch(repositoryId: string, minutes: number | null) {
    try {
      await safeInvoke("git_set_auto_fetch", { id: repositoryId, minutes });
      await loadRepositories();
    } catch (error) {
      pushError(error);
    }
  }

  async function pull(tabId: string) {
    try {
      await talkToRemote(tabId, "pull", "Pulling", false, (checkout, operation, events) => safeInvoke("git_pull", { checkout, operation, events }));
    } catch (error) {
      failed(tabId, "Couldn't pull", error);
    }
    await updateSubmodulesLeftBehind(tabId);
  }

  async function push(tabId: string, force = false) {
    const current = tab(tabId);
    const upstream = current?.status?.branch.upstream;
    if (force) {
      const behind = current?.status?.branch.behind ?? 0;
      const replaced = behind > 0 ? `${plural(behind, "commit")} on ${upstream} that this branch doesn't have are replaced` : `Commits on ${upstream} that this branch doesn't have are replaced`;
      const confirmed = await usePromptState.confirm({
        title: `Force push to ${upstream}?`,
        message: `${replaced} with yours. Commits someone else pushed since your last fetch are never replaced.`,
        confirmLabel: "Force push",
        danger: true,
      });
      if (!confirmed) return;
    }
    let withSubmodules = false;
    const checkout = current?.checkout;
    const unpushed = checkout ? await safeInvoke("git_unpushed_submodules", { checkout }).catch(() => []) : [];
    if (unpushed.length > 0) {
      const named = unpushed.length === 1 ? unpushed[0] : `${unpushed.length} submodules`;
      const answer = await usePromptState.choose({
        title: `Push ${named} too?`,
        message: `This branch points at a commit of ${named} that isn't on its remote yet, so nobody else could fetch it. Git can push that first.`,
        confirmLabel: "Push it too",
        otherLabel: "Push without it",
      });
      if (!answer) return;
      withSubmodules = answer.choice === "confirm";
    }
    const withTags = useSettingsState.settings.git.pushTags;
    try {
      await talkToRemote(tabId, "push", upstream ? "Pushing" : "Publishing", false, (checkout, operation, events) => safeInvoke("git_push", { checkout, options: { remote: null, force, withSubmodules }, withTags, operation, events }));
    } catch (error) {
      void loadTags(tabId);
      if (await offerFork(tabId, error)) return;
      if (gitProblem(error) !== "rejected" || force) {
        failed(tabId, "Couldn't push", error);
        return;
      }
      const pullFirst = await usePromptState.confirm({
        title: "The remote has commits you don't have",
        message: `${upstream ?? "The remote branch"} has commits this branch doesn't. Pull them in first, then push again.`,
        confirmLabel: "Pull",
      });
      if (pullFirst) await pull(tabId);
      return;
    }
    void loadTags(tabId);
  }

  // A push the forge refused for lack of access offers a fork to push to instead. True when it was offered.
  async function offerFork(tabId: string, error: unknown): Promise<boolean> {
    const said = errorMessage(error);
    if (!/permission to .* denied|returned error: 403/i.test(said)) return false;
    const place = placeOf(tabId);
    const checkout = tab(tabId)?.checkout ?? null;
    const online = forgeOfTab(tabId);
    const signedIn = online && useForgeState.accounts().some(account => account.host === online.host && !useForgeState.signedOut(account.id));
    if (!place || !checkout || !online || !signedIn) return false;
    const fork = await usePromptState.confirm({
      title: `You can't push to ${online.owner}/${online.name}`,
      message: `Fork it to make your own copy on ${online.label} and push there. Here, origin becomes your copy and the original becomes upstream.`,
      confirmLabel: "Fork",
    });
    if (fork && await useForgeState.fork(place, checkout)) {
      remotesChanged(place);
      await loadRepositories();
      await push(tabId);
    }
    return true;
  }

  // The tab whose repository the publish dialog is for.
  const [publishFor, setPublishFor] = createSignal<string | null>(null);

  function openPublish(tabId: string) {
    setPublishFor(tabId);
  }

  function closePublish() {
    setPublishFor(null);
  }

  // Makes the repository on the account's forge and pushes the branch to it. Throws, so the dialog keeps what was typed.
  async function publish(tabId: string, account: string, made: NewForgeRepo) {
    const place = placeOf(tabId);
    const done = await talkToRemote(tabId, "push", "Publishing", false, (checkout, operation, events) => safeInvoke("git_publish", { checkout, request: { account, repository: made, operation }, events }));
    if (place) useForgeState.forgetInfo(place);
    await loadRepositories();
    if (done) {
      setPublishFor(null);
      pushToast(`Published ${made.name}`, "success");
    }
  }

  // Git refuses a repository another user owns. Says whose it is and adds that one folder to `safe.directory` when
  // the user agrees. True once it's trusted.
  async function offerTrust(path: string): Promise<boolean> {
    try {
      const untrusted = await safeInvoke("git_untrusted_folder", { path });
      if (!untrusted) return true;
      const owner = untrusted.owner ? ` belongs to ${untrusted.owner}, not to you` : " belongs to another user";
      const confirmed = await usePromptState.confirm({
        title: "Trust this folder?",
        message: `${untrusted.folder}${owner}. Git won't open it until it's trusted, since hooks and settings in a repository can run programs. Only trust folders you know. Fran adds just this one to safe.directory in your git config.`,
        confirmLabel: "Trust",
        danger: true,
      });
      if (!confirmed) return false;
      await safeInvoke("git_trust_folder", { path });
      return true;
    } catch (error) {
      pushError(error);
      return false;
    }
  }

  async function trustFolder(tabId: string) {
    const current = tab(tabId);
    const path = repository(current?.repositoryId ?? null)?.path;
    if (!current?.repositoryId || !path) return;
    if (await offerTrust(path)) await selectRepository(tabId, current.repositoryId);
  }

  // A folder that isn't a repository is looked through for the ones under it, which a list then offers.
  async function addRepository(tabId: string | null) {
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: "Add a repository, or a folder that has some" });
      if (typeof picked !== "string") return;
      const added = await safeInvoke("git_add_repository", { path: picked }).catch(async error => {
        if (gitProblem(error) === "notARepository") return null;
        if (gitProblem(error) !== "untrustedFolder" || !await offerTrust(picked)) throw error;
        return safeInvoke("git_add_repository", { path: picked });
      });
      if (added === null) {
        await findRepositories(tabId, picked);
        return;
      }
      await loadRepositories();
      if (tabId) await selectRepository(tabId, added.id);
      else await openGit(added.id);
    } catch (error) {
      pushError(error);
    }
  }

  // Logs in to a saved SSH host, asking for passwords and host keys like a fetch. Resolves with its home folder, or
  // null after showing why it couldn't.
  async function connectHost(hostId: string): Promise<string | null> {
    const channel = remoteChannel(() => undefined);
    try {
      return (await safeInvoke("git_connect_ssh_host", { hostId, events: channel.events })).home;
    } catch (error) {
      pushError(error);
      return null;
    } finally {
      channel.finish();
    }
  }

  // "Open on an SSH host": the dialog's host and folder, by the tab it opens in.
  const [onHostFor, setOnHostFor] = createSignal<{ tabId: string | null } | null>(null);

  function openOnHost(tabId: string | null) {
    setOnHostFor({ tabId });
  }

  function closeOnHost(hostId: string | null = null) {
    setOnHostFor(null);
    if (hostId) void safeInvoke("git_release_ssh_host", { hostId }).catch(() => undefined);
  }

  // Adds the folder on the host and opens it. A folder that isn't a repository yet can be made one. False keeps the
  // dialog open.
  async function addOnHost(hostId: string, folder: string): Promise<boolean> {
    const tabId = onHostFor()?.tabId ?? null;
    const path = sshPath(hostId, folder.trim());
    try {
      let added: Repository;
      try {
        added = await safeInvoke("git_add_repository", { path });
      } catch (error) {
        if (gitProblem(error) !== "notARepository") throw error;
        const create = await usePromptState.confirm({ title: "Not a repository", message: `${folder.trim()} isn't a git repository. Make a new one there?`, confirmLabel: "Make one" });
        if (!create) return false;
        added = await safeInvoke("git_create_repository", { path });
      }
      setOnHostFor(null);
      await loadRepositories();
      if (tabId && tab(tabId)) await selectRepository(tabId, added.id);
      else await openGit(added.id);
      return true;
    } catch (error) {
      pushError(error);
      return false;
    }
  }

  // The repositories found under a folder, shown with a box each. `looking` while Rust walks the folder.
  // `stay` adds them without opening the Git tab, for the welcome screen.
  const [addMany, setAddMany] = createSignal<{ tabId: string | null, folder: string, found: FoundRepositories | null, stay: boolean } | null>(null);

  async function findRepositories(tabId: string | null, folder: string, stay = false) {
    setAddMany({ tabId, folder, found: null, stay });
    try {
      const found = await safeInvoke("git_find_repositories", { path: folder });
      if (addMany()?.folder !== folder) return;
      if (found.repositories.length === 0) {
        setAddMany(null);
        pushToast(`No repositories in ${folder}`, "error");
        return;
      }
      setAddMany({ tabId, folder, found, stay });
    } catch (error) {
      setAddMany(null);
      pushError(error);
    }
  }

  function closeAddMany() {
    setAddMany(null);
  }

  // Adds the picked folders in one go. A folder git refuses for its owner offers trust, then is added again.
  async function addRepositories(paths: string[]): Promise<boolean> {
    const tabId = addMany()?.tabId ?? null;
    const stay = addMany()?.stay ?? false;
    try {
      const result = await safeInvoke("git_add_repositories", { paths });
      const added = [...result.added];
      const failed = [];
      for (const refused of result.failed) {
        if (refused.untrusted && await offerTrust(refused.path)) {
          const again = await safeInvoke("git_add_repositories", { paths: [refused.path] });
          added.push(...again.added);
          failed.push(...again.failed);
        } else {
          failed.push(refused);
        }
      }
      await loadRepositories();
      setAddMany(null);
      if (failed.length > 0) pushToast(`${plural(failed.length, "folder")} couldn't be added. ${failed[0].message}`, "error", 7000);
      if (added.length === 0) return true;
      const shown = tabId ? tab(tabId) : undefined;
      if (shown && !shown.checkout) await selectRepository(shown.id, added[0].id);
      else if (!tabId && !stay) await openGit(added[0].id);
      if (added.length > 1 || stay) pushToast(`Added ${plural(added.length, "repository", "repositories")}`);
      return true;
    } catch (error) {
      pushError(error);
      return false;
    }
  }

  // The folder the tab has open (a worktree or submodule too), else the repository's own.
  function folderPath(repositoryId: string, tabId: string | null = null): string | null {
    const shown = tabId ? tab(tabId) : undefined;
    if (shown?.repositoryId === repositoryId && shown.root) return shown.root;
    return repository(repositoryId)?.path ?? null;
  }

  async function revealFolder(repositoryId: string, tabId: string | null = null) {
    const checkout = tabId && tab(tabId)?.repositoryId === repositoryId ? tab(tabId)?.checkout ?? null : null;
    try {
      await safeInvoke("git_reveal_folder", { repository: repositoryId, checkout });
    } catch (error) {
      pushError(error);
    }
  }

  // The repository settings dialog, by repository.
  const [settingsFor, setSettingsFor] = createSignal<string | null>(null);

  function openSettings(repositoryId: string) {
    setSettingsFor(repositoryId);
  }

  function closeSettings() {
    setSettingsFor(null);
  }

  // Tabs at the place (`placeOf`) show the new remotes at once.
  function remotesChanged(place: string) {
    for (const open of Object.values(store.tabs)) {
      if (placeOf(open.id) === place && open.checkout) {
        void loadRemotes(open.id).then(() => loadRemoteTags(open.id));
        void loadBranches(open.id);
        // Another remote can put its change requests on another forge.
        void import("./changeRequestState").then(module => module.default.forget(open.id));
      }
    }
  }

  // The clone dialog: open, and for which tab. Null tab opens the result in the Git tab. `repositoryId` is a repository
  // from another computer that isn't on this one, which the clone becomes.
  const [cloneFor, setCloneFor] = createSignal<{ tabId: string | null, repositoryId: string | null } | null>(null);
  const [cloning, setCloning] = createSignal<{ operation: string, progress: RemoteProgress | null, stopping: boolean } | null>(null);

  function openClone(tabId: string | null, repositoryId: string | null = null) {
    setCloneFor({ tabId, repositoryId });
  }

  function closeClone() {
    if (!cloning()) setCloneFor(null);
  }

  // Resolves once the clone is saved and open, or with false when it failed or was stopped.
  // `account` is the one whose list the repository was picked from. It signs in for the clone and stays its pick.
  async function clone(url: string, into: string, account: string | null = null): Promise<boolean> {
    if (cloning()) return false;
    const operation = generateId();
    flush(() => setCloning({ operation, progress: null, stopping: false }));
    const finished = trackRemoteWork(operation);
    const channel = remoteChannel(progress => setCloning(current => (current?.operation === operation ? { ...current, progress } : current)));
    try {
      const repositoryId = cloneFor()?.repositoryId ?? null;
      const cloned = await safeInvoke("git_clone", { request: { url, into, operation, repository: repositoryId, account }, events: channel.events });
      const tabId = cloneFor()?.tabId ?? null;
      flush(() => {
        setCloning(null);
        setCloneFor(null);
      });
      await loadRepositories();
      if (tabId && tab(tabId)) await selectRepository(tabId, cloned.id);
      else await openGit(cloned.id);
      return true;
    } catch (error) {
      if (gitProblem(error) !== "cancelled") pushToast(`Couldn't clone. ${errorMessage(error)}`, "error", 7000);
      return false;
    } finally {
      channel.finish();
      setCloning(current => (current?.operation === operation ? null : current));
      finished();
    }
  }

  function cancelClone() {
    const running = cloning();
    if (!running || running.stopping) return;
    setCloning({ ...running, stopping: true });
    void safeInvoke("git_cancel", { operation: running.operation }).catch(pushError);
  }

  function inFolder(parent: string, name: string): string {
    return `${parent.replace(/[\\/]+$/, "")}${IS_WINDOWS ? "\\" : "/"}${name}`;
  }

  async function createRepository(tabId: string | null) {
    const name = (await usePromptState.askForText({ title: "New repository", label: "Name", initial: "", confirmLabel: "Create" }))?.trim();
    if (!name) return;
    try {
      if (/^\.{1,2}$|[\\/]/.test(name)) throw new Error("A repository's name can't have / or \\ in it, or be . or ..");
      const parent = useSettingsState.settings.git.cloneFolder
        || (await safeInvoke("git_clone_start", { url: "" })).defaultFolder
        || (await openDialog({ directory: true, multiple: false, title: `Folder to make ${name} in` }));
      if (typeof parent !== "string") return;
      const created = await safeInvoke("git_create_repository", { path: inFolder(parent, name) });
      await loadRepositories();
      if (tabId) await selectRepository(tabId, created.id);
      else await openGit(created.id);
    } catch (error) {
      pushError(error);
    }
  }

  async function renameRepository(id: string) {
    const current = repository(id);
    if (!current) return;
    const name = await usePromptState.askForText({ title: "Rename repository", label: "Name", initial: current.name, confirmLabel: "Rename" });
    if (name === null || name.trim() === current.name) return;
    try {
      await safeInvoke("git_rename_repository", { id, name });
      await loadRepositories();
    } catch (error) {
      pushError(error);
    }
  }

  // Where a deleted folder goes. A host or WSL has no bin, so there it's gone for good.
  function deletedTo(path: string): string {
    if (sshFolder(path) || /^\\\\wsl(\.localhost|\$)\\/i.test(path)) return "It's deleted for good, since there's no bin there.";
    return IS_WINDOWS ? "It goes to the Recycle Bin." : "It goes to the Trash.";
  }

  async function removeRepository(id: string) {
    const current = repository(id);
    if (!current) return;
    const answer = await usePromptState.choose({
      title: `Delete ${current.name}?`,
      message: current.path
        ? `Fran forgets this repository. Turn on the switch to delete its folder too: ${deletedTo(current.path)}`
        : "Fran forgets this repository. It isn't on this computer, so there's no folder to delete.",
      confirmLabel: "Delete",
      danger: true,
      option: current.path ? `Also delete ${shownFolder(current.path)}` : undefined,
    });
    if (!answer) return;
    const deleteFolder = answer.option && Boolean(current.path);
    for (const open of Object.values(store.tabs)) {
      if (open.repositoryId === id) {
        await closeCheckout(open.id);
        setTab(open.id, state => {
          Object.assign(state, emptyTab(open.id, null));
        });
      }
    }
    try {
      await safeInvoke("git_remove_repository", { id, deleteFolder });
      await loadRepositories();
    } catch (error) {
      pushError(error);
    }
  }

  // A repository from another computer: clone it here, or point at a clone that's already here.
  async function placeRepository(tabId: string | null, id: string) {
    const current = repository(id);
    if (!current) return;
    const title = `${current.name} isn't on this computer`;
    const address = current.remotes[0]?.url;
    if (!address) {
      const confirmed = await usePromptState.confirm({ title, message: "It has no remote to clone from. Pick the folder where it already is.", confirmLabel: "Pick its folder" });
      if (confirmed) await locateRepository(tabId, id);
      return;
    }
    const answer = await usePromptState.choose({
      title,
      message: `Clone it from ${address}, or pick the folder where it already is.`,
      confirmLabel: "Clone",
      otherLabel: "Pick its folder",
    });
    if (answer?.choice === "confirm") openClone(tabId, id);
    else if (answer?.choice === "other") await locateRepository(tabId, id);
  }

  async function locateRepository(tabId: string | null, id: string) {
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: `Where ${repository(id)?.name ?? "the repository"} is` });
      if (typeof picked !== "string") return;
      await safeInvoke("git_locate_repository", { id, path: picked });
      await loadRepositories();
      if (tabId && tab(tabId)) await selectRepository(tabId, id);
      else await openGit(id);
    } catch (error) {
      pushError(error);
    }
  }

  // The groups repositories are in, by name.
  function repositoryGroups(): string[] {
    const names = new Set(repositories().map(item => item.group).filter((group): group is string => Boolean(group)));
    return [...names].sort((a, b) => a.localeCompare(b));
  }

  async function setRepositoryGroup(ids: string[], group: string | null) {
    try {
      await safeInvoke("git_set_repository_group", { ids, group });
      await loadRepositories();
    } catch (error) {
      pushError(error);
    }
  }

  async function newRepositoryGroup(ids: string[]) {
    const name = await usePromptState.askForText({ title: "New group", label: "Name", initial: "", confirmLabel: "Move" });
    if (name !== null && name.trim()) await setRepositoryGroup(ids, name.trim());
  }

  // Clones every repository of a group that isn't on this computer, each in its own folder under one picked folder.
  async function cloneGroup(group: string) {
    const missing = repositories().filter(item => item.group === group && !item.path && item.remotes.length > 0);
    if (missing.length === 0) return;
    try {
      const start = useSettingsState.settings.git.cloneFolder || (await safeInvoke("git_clone_start", { url: "" })).defaultFolder || undefined;
      const parent = await openDialog({ directory: true, multiple: false, title: `Folder for the ${plural(missing.length, "repository", "repositories")} of ${group}`, defaultPath: start });
      if (typeof parent !== "string") return;
      const failed: string[] = [];
      for (const [index, item] of missing.entries()) {
        const url = item.remotes[0].url;
        const name = (await safeInvoke("git_clone_start", { url })).name ?? item.name;
        const operation = generateId();
        const finished = trackRemoteWork(operation);
        const channel = remoteChannel(() => undefined);
        pushToast(`Cloning ${item.name}, ${index + 1} of ${missing.length}`);
        try {
          await safeInvoke("git_clone", { request: { url, into: inFolder(parent, name), operation, repository: item.id }, events: channel.events });
        } catch (error) {
          failed.push(`${item.name}: ${errorMessage(error)}`);
        } finally {
          channel.finish();
          finished();
        }
      }
      await loadRepositories();
      if (failed.length > 0) pushToast(`Couldn't clone ${failed.join(". ")}`, "error", 9000);
      else pushToast(`Cloned ${plural(missing.length, "repository", "repositories")} of ${group}`);
    } catch (error) {
      pushError(error);
    }
  }

  // Changes run one after another per tab, so quick clicks wait their turn instead of being dropped.
  async function run<T>(tabId: string, busy: GitBusy, work: (checkout: string) => Promise<T>): Promise<T | undefined> {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return undefined;
    const before = queues.get(tabId) ?? Promise.resolve();
    const turn = before.then(async () => {
      if (tab(tabId)?.checkout !== checkout) return undefined;
      setTab(tabId, state => {
        state.busy = busy;
      });
      try {
        return await work(checkout);
      } catch (error) {
        reportError(tabId, error);
        return undefined;
      }
    });
    const settled = turn.then(() => undefined);
    queues.set(tabId, settled);
    const result = await turn;
    if (queues.get(tabId) === settled) {
      queues.delete(tabId);
      setTab(tabId, state => {
        state.busy = null;
      });
    }
    return result;
  }

  // Picks rows of the changes list. `anchor` is where a Shift+click range starts.
  function pick(tabId: string, keys: string[], focus: string | null, anchor: string | null = focus) {
    setTab(tabId, state => putPicks(state, keys, focus, anchor));
  }

  // Ctrl+click: adds the row or takes it out.
  function togglePick(tabId: string, key: string) {
    const current = tab(tabId);
    if (!current) return;
    const keys = Object.keys(current.picked);
    pick(tabId, current.picked[key] ? keys.filter(picked => picked !== key) : [...keys, key], key);
  }

  function listShown(current: GitTab): ListShown {
    return { filter: current.filter || null, order: changesOrder(), conflictsOnly: current.conflictsOnly };
  }

  // The files the picked rows stand for, a folder for every file under it the list shows. `keys` are other rows.
  async function pickedRows(tabId: string, keys?: string[]): Promise<PickedRows | null> {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return null;
    const { files, folders } = splitKeys(keys ?? Object.keys(current.picked));
    try {
      return await safeInvoke("git_picked_rows", { checkout, files, folders, ...listShown(current) });
    } catch (error) {
      pushError(error);
      return null;
    }
  }

  // A new list can lose picked rows. A lone picked file needs nothing, its diff says it's gone.
  async function prunePicks(tabId: string) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return;
    const keys = Object.keys(current.picked);
    if (keys.length < 2 && !keys.some(key => key.startsWith("d:"))) return;
    const before = keys.join("\n");
    const { files, folders } = splitKeys(keys);
    const found = await safeInvoke("git_picked_rows", { checkout, files, folders, ...listShown(current) }).catch(() => null);
    const now = tab(tabId);
    if (!found || now?.checkout !== checkout || Object.keys(now.picked).join("\n") !== before) return;
    const kept = [...found.files.map(fileKey), ...found.folders.map(folderKey)];
    if (kept.length === keys.length) return;
    const focus = now.focus && kept.includes(now.focus) ? now.focus : kept[0] ?? null;
    pick(tabId, kept, focus);
  }

  // Opens or closes a folder of the tree, remembered for the repository. Rows picked inside one that closes aren't
  // picked anymore.
  function toggleFolder(tabId: string, path: string) {
    setTab(tabId, state => {
      const at = state.opened.indexOf(path);
      if (at < 0) {
        state.opened.push(path);
        return;
      }
      state.opened.splice(at, 1);
      const inside = (key: string) => key !== folderKey(path) && key.slice(2).startsWith(path);
      const keys = Object.keys(state.picked);
      const focusInside = state.focus !== null && inside(state.focus);
      if (!focusInside && !keys.some(inside)) return;
      const kept = keys.filter(key => !inside(key));
      const focus = focusInside ? folderKey(path) : state.focus;
      putPicks(state, kept.length > 0 ? kept : [folderKey(path)], focus, focus);
    });
    saveOpenFolders(tabId);
  }

  function saveOpenFolders(tabId: string) {
    const current = tab(tabId);
    if (!current?.repositoryId) return;
    const folders = [...current.opened];
    void safeInvoke("git_set_open_folders", { repository: current.repositoryId, inside: current.inside, folders }).catch(pushError);
  }

  // A folder left without changes closes, so changes that come to it later start closed.
  async function pruneOpenFolders(tabId: string, checkout: string) {
    const folders = [...(tab(tabId)?.opened ?? [])];
    if (folders.length === 0) return;
    const kept = await safeInvoke("git_folders_with_changes", { checkout, folders }).catch(() => null);
    const now = tab(tabId);
    if (!kept || kept.length === folders.length || now?.checkout !== checkout || now.opened.join("\n") !== folders.join("\n")) return;
    setTab(tabId, state => {
      state.opened.splice(0, state.opened.length, ...kept);
    });
    saveOpenFolders(tabId);
  }

  // Several picked rows or a folder would be hidden by this, so only a lone file stays picked.
  function narrowList(tabId: string, patch: Partial<Pick<GitTab, "filter" | "conflictsOnly">>) {
    setTab(tabId, state => {
      Object.assign(state, patch);
      if (state.pickedCount > 1 || state.selected === null) putPicks(state, [], null, null);
    });
  }

  // Shows the first conflict after the selected file, in the changes list. A filter that hides every conflict is
  // cleared.
  async function nextConflict(tabId: string) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return;
    setView(tabId, "changes");
    const asked = { checkout, after: current.selected?.path ?? null, tree: changesView() === "tree" ? [...current.opened] : null, ...listShown(current) };
    try {
      let next = await safeInvoke("git_next_conflict", asked);
      if (!next && asked.filter) {
        next = await safeInvoke("git_next_conflict", { ...asked, filter: null });
        if (next) narrowList(tabId, { filter: "" });
      }
      const now = tab(tabId);
      if (!next || now?.checkout !== checkout) return;
      const { path, folders, index } = next;
      const closed = folders.filter(folder => !now.opened.includes(folder));
      setTab(tabId, state => {
        state.opened.push(...closed);
        putPicks(state, [fileKey(path)], fileKey(path), fileKey(path));
        state.reveal = index;
      });
      if (closed.length > 0) saveOpenFolders(tabId);
    } catch (error) {
      pushError(error);
    }
  }

  function revealed(tabId: string) {
    setTab(tabId, state => {
      state.reveal = null;
    });
  }

  function setDraft(tabId: string, patch: Partial<Pick<GitTab, "summary" | "description" | "coAuthors" | "amend">>) {
    setTab(tabId, state => {
      Object.assign(state, patch);
    });
  }

  function stage(tabId: string, paths: string[]) {
    return run(tabId, { kind: "files", section: "all", label: "Staging" }, checkout => safeInvoke("git_stage", { checkout, paths }));
  }

  function unstage(tabId: string, paths: string[]) {
    return run(tabId, { kind: "files", section: "all", label: "Unstaging" }, checkout => safeInvoke("git_unstage", { checkout, paths }));
  }

  // The counts that come back from changing what's checked belong to the list the window has, so they replace it.
  function applyCounts(tabId: string, checkout: string, status: StatusSummary, wholeFiles = false) {
    setTab(tabId, state => {
      if (state.checkout === checkout && (!state.status || status.version >= state.status.version)) {
        putStatus(state, status);
        state.picks += 1;
        if (wholeFiles) state.checks += 1;
      }
    });
  }

  // Checking a file decides whether it goes into the next commit. Nothing is written to git until then.
  async function setIncluded(tabId: string, paths: string[], included: boolean) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout || paths.length === 0) return;
    try {
      applyCounts(tabId, checkout, await safeInvoke("git_set_included", { checkout, paths, included }), true);
    } catch (error) {
      pushError(error);
    }
  }

  // Every file, or the ones a narrowed list shows.
  async function setAllIncluded(tabId: string, included: boolean) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    if (!checkout) return;
    try {
      applyCounts(tabId, checkout, await safeInvoke("git_set_all_included", { checkout, included, filter: current.filter || null, conflictsOnly: current.conflictsOnly }), true);
    } catch (error) {
      pushError(error);
    }
  }

  function ignore(tabId: string, paths: string[]) {
    return run(tabId, { kind: "files", section: "all", label: "Ignoring" }, checkout => safeInvoke("git_ignore", { checkout, paths }));
  }

  // Back to the last commit, staged or not. Copies of what's thrown away are kept for 30 days. Past the size limit, it
  // asks before going on without one.
  async function discard(tabId: string, paths: string[]) {
    if (paths.length === 0) return;
    const what = paths.length === 1 ? paths[0] : plural(paths.length, "file");
    const checkout = tab(tabId)?.checkout;
    const withWork = checkout ? (await safeInvoke("git_submodules_with_work", { checkout }).catch(() => [] as string[])).filter(path => paths.includes(path)) : [];
    const inside = withWork.length === 0 ? "" : ` The changes inside ${withWork.length === 1 ? withWork[0] : plural(withWork.length, "submodule")} go too.`;
    const confirmed = await usePromptState.confirm({
      title: `Discard changes to ${what}?`,
      message: `They go back to how they are in the last commit.${inside} Fran keeps a copy for 30 days.`,
      confirmLabel: "Discard",
      danger: true,
    });
    if (!confirmed) return;
    const stagedToo = true;
    const left = await run(tabId, { kind: "files", section: "all", label: "Discarding" }, async checkout => {
      try {
        return await safeInvoke("git_discard", { checkout, paths, stagedToo, withoutCopy: false });
      } catch (error) {
        if (!isTooLarge(error)) throw error;
        const goOn = await usePromptState.confirm({
          title: "Discard without a copy?",
          message: `${errorMessage(error)}. Discarding now keeps no copy of these changes.`,
          confirmLabel: "Discard",
          danger: true,
        });
        return goOn ? await safeInvoke("git_discard", { checkout, paths, stagedToo, withoutCopy: true }) : undefined;
      }
    });
    if (!left) return;
    if (left.toUpdate.length > 0) await updateSubmodules(tabId, left.toUpdate);
  }

  // The dialog that lists discarded work, and for which tab.
  const [discardedFor, setDiscardedFor] = createSignal<string | null>(null);

  function openDiscarded(tabId: string) {
    setDiscardedFor(tabId);
  }

  function closeDiscarded() {
    setDiscardedFor(null);
  }

  function listDiscarded(checkout: string): Promise<KeptWork[]> {
    return safeInvoke("git_discarded_list", { checkout });
  }

  // Puts the copy's files back over what's there now. That's copied first, so Undo puts it back. Past the size limit,
  // it asks before going on without that copy. True once it's back.
  async function restoreDiscarded(tabId: string, work: KeptWork): Promise<boolean> {
    const what = work.files.length === 1 ? work.files[0].path : plural(work.files.length, "file");
    const confirmed = await usePromptState.confirm({
      title: `Restore ${what}?`,
      message: "They replace what's there now. Fran keeps a copy of that, and Undo puts it back.",
      confirmLabel: "Restore",
    });
    if (!confirmed) return false;
    const done = await run(tabId, { kind: "files", section: "all", label: "Restoring" }, async checkout => {
      try {
        await safeInvoke("git_restore_discarded", { checkout, name: work.name, withoutCopy: false });
        return true;
      } catch (error) {
        if (!isTooLarge(error)) throw error;
        const goOn = await usePromptState.confirm({
          title: "Restore without a copy?",
          message: `${errorMessage(error)}. Restoring now keeps no copy of what's there, so Undo can't put it back.`,
          confirmLabel: "Restore",
          danger: true,
        });
        if (!goOn) return false;
        await safeInvoke("git_restore_discarded", { checkout, name: work.name, withoutCopy: true });
        return true;
      }
    });
    return done === true;
  }

  function changesOrder(): ChangesOrder {
    return useSettingsState.settings.git.changesOrder;
  }

  function setChangesOrder(order: ChangesOrder) {
    return useSettingsState.updateGit({ changesOrder: order });
  }

  function changesView(): ChangesView {
    return useSettingsState.settings.git.changesView;
  }

  // The flat list has no folders, so picked ones go.
  function setChangesView(view: ChangesView) {
    if (view === "list") {
      for (const open of Object.values(store.tabs)) {
        const files = Object.keys(open.picked).filter(key => key.startsWith("f:"));
        if (files.length === open.pickedCount) continue;
        const focus = open.focus && files.includes(open.focus) ? open.focus : files[0] ?? null;
        pick(open.id, files, focus);
      }
    }
    return useSettingsState.updateGit({ changesView: view });
  }

  // What git is doing in each tab that would stop if Fran quit, for the quit confirm and the tray. A fetch nobody
  // started by hand isn't listed.
  // `operation` is set for the ones that can be stopped.
  function running(): { text: string, operation: string | null }[] {
    const found = Object.values(store.tabs).flatMap(open => {
      const name = repository(open.repositoryId)?.name ?? "A repository";
      const busy = open.busy ? [{ text: `${name}: ${open.busy.label}`, operation: null }] : [];
      const syncing = open.syncing && !open.syncing.background
        ? [{ text: `${name}: ${open.syncing.label}`, operation: canStop(open.syncing) ? open.syncing.operation : null }]
        : [];
      return [...busy, ...syncing];
    });
    const clone = cloning();
    if (clone) found.push({ text: "Cloning a repository", operation: clone.stopping ? null : clone.operation });
    return found;
  }

  // Before Fran quits: stops what can be stopped and waits for the rest, like a commit or a pull's merge, so git is
  // never killed while it holds `index.lock`.
  async function settleForQuit() {
    for (const open of Object.values(store.tabs)) {
      if (open.syncing && canStop(open.syncing)) cancelSync(open.id);
    }
    if (cloning()) cancelClone();
    await Promise.allSettled([...queues.values(), ...remoteWork.values()]);
  }

  // Stops a fetch, push or clone from outside the Git tab, like the tray.
  function stopOperation(operation: string) {
    for (const open of Object.values(store.tabs)) {
      if (open.syncing?.operation === operation) {
        cancelSync(open.id);
        return;
      }
    }
    if (cloning()?.operation === operation) cancelClone();
  }

  async function commit(tabId: string) {
    const current = tab(tabId);
    if (!current?.status) return;
    if (!await submoduleWorkSettled(tabId)) return;
    // A submodule is usually left on a commit with no branch, where a new commit would be easy to lose.
    if (current.insideKind === "submodule" && !current.status.branch.name) {
      const branch = await askForBranchName(tabId, { title: "Name a branch first", label: "This submodule isn't on a branch, so the commit would belong to none. Branch for it:", confirmLabel: "Create and commit" });
      if (!branch) return;
      const made = await run(tabId, { kind: "branch", label: `Creating ${branch}` }, async checkout => {
        await safeInvoke("git_create_branch", { checkout, name: branch, start: null });
        return true;
      });
      if (!made) return;
    }
    const message = draftMessage(current);
    const coAuthors = snapshot(current.coAuthors);
    const printed = new Channel<string>();
    printed.onmessage = line => setTab(tabId, state => {
      if (state.busy?.kind === "commit") state.busy.line = terminalToText(line).trim() || state.busy.line;
    });
    const done = await run(tabId, committing(current), checkout => safeInvoke("git_commit", {
      checkout,
      options: { message, coAuthors, amend: current.amend, signOff: false, skipHooks: false },
      printed,
    }));
    if (done !== undefined) {
      setTab(tabId, state => {
        Object.assign(state, draftOf(null));
        state.amend = false;
        clearPicks(state);
      });
    }
  }

  function committing(current: GitTab): GitBusy {
    return { kind: "commit", label: current.amend ? "Amending" : "Committing", since: Date.now(), line: null };
  }

  async function submoduleWorkSettled(tabId: string): Promise<boolean> {
    const current = tab(tabId);
    if (!current) return false;
    const found = await run(tabId, committing(current), checkout => safeInvoke("git_submodules_with_work", { checkout }).catch(() => []));
    if (!found) return false;
    if (found.length === 0) return true;
    const named = found.length === 1 ? found[0] : `${found.length} submodules`;
    const answer = await usePromptState.choose({
      title: `${named} ${found.length === 1 ? "has" : "have"} changes that aren't committed`,
      message: `This commit only records which commit of ${named} to use. Changes inside it need a commit there first.`,
      confirmLabel: "Commit anyway",
      otherLabel: found.length === 1 ? `Open ${named}` : undefined,
    });
    if (answer?.choice === "other") void openSubmodule(tabId, found[0]);
    return answer?.choice === "confirm";
  }

  // What the commit is called when the summary is left empty: an operation's message, or one file's change. An amend
  // keeps the last commit's message instead.
  function suggestedSummary(status: StatusSummary | null, amend: boolean): string | null {
    if (status?.branch.operation?.message) return status.branch.operation.message;
    const lone = status?.lone;
    if (amend || !lone || lone.change === "!") return null;
    const name = (path: string) => path.replace(/\/$/, "").split("/").pop()!;
    if (lone.change === "R" && lone.original) return `Renamed ${name(lone.original)} to ${name(lone.path)}`;
    const verb = { A: "Added", M: "Changed", D: "Deleted", R: "Changed" }[lone.change];
    return `${verb} ${name(lone.path)}`;
  }

  function draftMessage(state: GitTab): string {
    const summary = state.summary.trim() || suggestedSummary(state.status, state.amend) || "";
    return state.description.trim() ? `${summary}\n\n${state.description.trim()}` : summary;
  }

  // What the commit box holds for a commit's message, or empty.
  function draftOf(message: CommitMessage | null): Pick<GitTab, "summary" | "description" | "coAuthors"> {
    const [summary, ...rest] = (message?.text ?? "").split("\n");
    return { summary, description: rest.join("\n").trim(), coAuthors: message?.coAuthors ?? [] };
  }

  function hasDraft(state: GitTab): boolean {
    return Boolean(state.summary.trim() || state.description.trim() || state.coAuthors.length > 0);
  }

  // Takes back the last change Fran made here, named by `status.undo`, or with `redo` does the last one taken back
  // again. An undone commit's message goes back in an empty commit box, and leaves it when the commit is made again.
  // Undoing a commit the remote already has asks first.
  async function undo(tabId: string, redo = false) {
    const current = tab(tabId);
    const checkout = current?.checkout;
    const label = redo ? current?.status?.redo : current?.status?.undo;
    if (!checkout || !label || current.busy) return;
    if (!redo) {
      const warning = await safeInvoke("git_undo_warning", { checkout }).catch(() => null);
      if (warning && !await usePromptState.confirm({ title: `Undo ${label}?`, message: warning, confirmLabel: "Undo" })) return;
    }
    const busy: GitBusy = { kind: "undo", label: redo ? "Redoing" : "Undoing" };
    let refused: unknown = null;
    const undone = await run(tabId, busy, async opened => {
      try {
        return await safeInvoke("git_undo", { checkout: opened, redo });
      } catch (error) {
        if (gitProblem(error) === "locked") throw error;
        refused = error;
        return undefined;
      }
    });
    // Usually something moved the branch since. The reflog still has every commit HEAD was on, to go back to by hand.
    if (refused !== null) {
      const show = await usePromptState.confirm({
        title: redo ? `Can't redo ${label}` : `Can't undo ${label}`,
        message: `${errorMessage(refused)}\n\nThe reflog lists every commit this checkout was on, so you can go back to one from there.`,
        confirmLabel: "Show the reflog",
      });
      if (show) showReflog(tabId);
      return;
    }
    if (!undone) return;
    setTab(tabId, state => {
      if (state.checkout !== checkout) return;
      // What's checked may be back to how it was, so the list and an open diff read it again.
      state.picks += 1;
      state.checks += 1;
      if (undone.message && !hasDraft(state)) Object.assign(state, draftOf(undone.message));
      const emails = (people: Person[]) => people.map(person => person.email).join("\n");
      if (undone.committed && draftMessage(state) === undone.committed.text && emails(state.coAuthors) === emails(undone.committed.coAuthors)) Object.assign(state, draftOf(null));
    });
    void loadBranches(tabId);
    void loadTags(tabId);
    await updateSubmodulesLeftBehind(tabId);
  }

  // Amending starts from the last commit's message.
  async function setAmend(tabId: string, amend: boolean) {
    const current = tab(tabId);
    if (!current?.checkout) return;
    if (!amend) {
      setDraft(tabId, { amend: false, ...draftOf(null) });
      return;
    }
    try {
      const last = await safeInvoke("git_last_message", { checkout: current.checkout });
      if (last === null) {
        pushToast("There's no commit to amend yet");
        return;
      }
      setDraft(tabId, { amend: true, ...draftOf(last) });
    } catch (error) {
      pushError(error);
    }
  }

  // A remote branch like origin/feature becomes the local feature.
  async function switchBranch(tabId: string, name: string, remote: boolean) {
    const local = remote ? name.split("/").slice(1).join("/") : name;
    if (!await settleChanges(tabId, local)) return;
    if (await switchTo(tabId, `Switching to ${name}`, checkout => safeInvoke("git_switch_branch", { checkout, name, remote }))) await offerStashBack(tabId, local);
  }

  // What a branch typed as this is called and why it can't be, when it can't. `renaming` is the branch that gets the name.
  function checkBranchName(tabId: string, typed: string, renaming: string | null = null): TextCheck {
    const wanted = typed.trim();
    const value = branchNameFrom(wanted);
    if (!wanted) return { value, note: null, problem: null };
    const taken = snapshot(tab(tabId)?.branches ?? []).filter(branch => !branch.remote && branch.name !== renaming).map(branch => branch.name);
    return { value, note: value === wanted ? null : `Will be called ${value}`, problem: branchNameProblem(value, taken) };
  }

  function askForBranchName(tabId: string, text: { title: string, label: string, confirmLabel: string }, renaming: string | null = null): Promise<string | null> {
    return usePromptState.askForText({ ...text, initial: renaming ?? "", check: typed => checkBranchName(tabId, typed, renaming) });
  }

  async function createBranch(tabId: string, start: string | null = null) {
    const title = start ? `New branch from ${start.slice(0, 7)}` : "New branch";
    const name = await askForBranchName(tabId, { title, label: "Name", confirmLabel: "Create" });
    if (!name || !await settleChanges(tabId, name)) return;
    await switchTo(tabId, `Creating ${name}`, checkout => safeInvoke("git_create_branch", { checkout, name, start }));
  }

  async function checkoutCommit(tabId: string, commit: CommitSummary, event?: MouseEvent) {
    const short = commit.id.slice(0, 7);
    if (!skipsConfirm(event)) {
      const confirmed = await usePromptState.confirm({
        title: `Check out ${short}?`,
        message: "You'll be on this commit with no branch. Commits made here belong to no branch until you create one.",
        confirmLabel: "Check out",
      });
      if (!confirmed) return;
    }
    await switchTo(tabId, `Checking out ${short}`, checkout => safeInvoke("git_checkout_commit", { checkout, commit: commit.id }));
  }

  function fullPath(tabId: string, path: string): string {
    const root = tab(tabId)?.root ?? "";
    // On an SSH host, the path the host knows the file by.
    const remote = sshFolder(root);
    if (remote) return `${remote.folder.replace(/\/+$/, "")}/${path}`;
    return IS_WINDOWS ? `${root}\\${path.replaceAll("/", "\\")}` : `${root}/${path}`;
  }

  async function revealPath(tabId: string, path: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    try {
      await safeInvoke("git_reveal_path", { checkout, path });
    } catch (error) {
      pushError(error);
    }
  }

  // A file that would run when opened asks first.
  async function openPath(tabId: string, path: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout) return;
    try {
      if (await safeInvoke("git_open_path", { checkout, path, allowRunning: false }) === "opened") return;
      const confirmed = await usePromptState.confirm({
        title: `Run ${path.split("/").pop()}?`,
        message: "Opening this file runs it. Only go on if you trust what's in this repository.",
        confirmLabel: "Open",
        danger: true,
      });
      if (confirmed) await safeInvoke("git_open_path", { checkout, path, allowRunning: true });
    } catch (error) {
      pushError(error);
    }
  }

  async function renameBranch(tabId: string, from: string) {
    const to = await askForBranchName(tabId, { title: "Rename branch", label: "Name", confirmLabel: "Rename" }, from);
    if (!to || to === from) return;
    await run(tabId, { kind: "branch", label: `Renaming ${from}` }, checkout => safeInvoke("git_rename_branch", { checkout, from, to }));
    void loadBranches(tabId);
  }

  async function deleteBranch(tabId: string, name: string) {
    const confirmed = await usePromptState.confirm({
      title: `Delete ${name}?`,
      message: "Git refuses if its commits aren't in another branch.",
      confirmLabel: "Delete",
      danger: true,
    });
    if (!confirmed) return;
    await run(tabId, { kind: "branch", label: `Deleting ${name}` }, async checkout => {
      try {
        await safeInvoke("git_delete_branch", { checkout, name, force: false });
      } catch (error) {
        const force = await usePromptState.confirm({
          title: `Delete ${name} anyway?`,
          message: `${errorMessage(error)}\n\nIts commits that aren't anywhere else are lost.`,
          confirmLabel: "Delete anyway",
          danger: true,
        });
        if (force) await safeInvoke("git_delete_branch", { checkout, name, force: true });
      }
    });
    void loadBranches(tabId);
  }

  async function operate(tabId: string, label: string, work: (checkout: string) => Promise<OperationResult | undefined | void>): Promise<OperationResult | undefined> {
    const result = await run(tabId, { kind: "operation", label }, async checkout => (await work(checkout)) ?? { stopped: false });
    setTab(tabId, state => {
      state.picks += 1;
      state.checks += 1;
    });
    void loadBranches(tabId);
    void loadTags(tabId);
    if (result?.stopped) setView(tabId, "changes");
    await updateSubmodulesLeftBehind(tabId);
    return result;
  }

  function goingOn(tabId: string): GitOperation | null {
    return tab(tabId)?.status?.branch.operation ?? null;
  }

  function refuseWhileGoing(tabId: string): boolean {
    const going = goingOn(tabId);
    if (going) pushToast(`Finish or abort the ${operationName(going)} first`);
    return going !== null;
  }

  // The merge dialog, for which tab, the branch picked in it at first and what its button does.
  const [mergeFor, setMergeFor] = createSignal<{ tabId: string, branch: string | null, how: JoinHow } | null>(null);

  function openMerge(tabId: string, branch: string | null = null, how: JoinHow = "merge") {
    if (!refuseWhileGoing(tabId)) setMergeFor({ tabId, branch, how });
  }

  function closeMerge() {
    setMergeFor(null);
  }

  // Merges the branch or tag into the current branch, or rebases the current branch onto it.
  async function joinBranch(tabId: string, branch: string, how: JoinHow) {
    if (how === "rebase") await operate(tabId, `Rebasing onto ${branch}`, checkout => safeInvoke("git_rebase", { checkout, onto: branch }));
    else await operate(tabId, how === "squash" ? `Squashing ${branch}` : `Merging ${branch}`, checkout => safeInvoke("git_merge", { checkout, branch, how }));
  }

  async function cherryPick(tabId: string, commit: CommitSummary, onto: string) {
    if (refuseWhileGoing(tabId)) return;

    const switches = tab(tabId)?.status?.branch.name !== onto;
    if (switches && !await settleChanges(tabId, onto)) return;

    await operate(tabId, `Cherry-picking ${commit.id.slice(0, 7)}`, checkout => safeInvoke("git_cherry_pick", { checkout, commits: [commit.id], onto }));
  }

  async function revertCommit(tabId: string, commit: CommitSummary) {
    if (refuseWhileGoing(tabId)) return;
    await operate(tabId, `Reverting ${commit.id.slice(0, 7)}`, checkout => safeInvoke("git_revert", { checkout, commits: [commit.id] }));
  }

  async function resetTo(tabId: string, commit: CommitSummary, event?: MouseEvent) {
    if (refuseWhileGoing(tabId)) return;
    const short = commit.id.slice(0, 7);
    const branch = tab(tabId)?.status?.branch.name ?? "HEAD";
    if (!skipsConfirm(event)) {
      const confirmed = await usePromptState.confirm({
        title: `Reset ${branch} to ${short}?`,
        message: "The commits after it leave the branch. What they changed stays here as changes, ready to commit again.",
        confirmLabel: "Reset",
      });
      if (!confirmed) return;
    }
    await operate(tabId, `Resetting to ${short}`, checkout => safeInvoke("git_reset_to", { checkout, commit: commit.id }));
  }

  // Like GitHub Desktop: the newest commit leaves the branch, its changes stay, and its message goes back in an empty box.
  async function undoCommit(tabId: string, commit: CommitSummary) {
    const parent = commit.parents[0];
    const current = tab(tabId);
    if (refuseWhileGoing(tabId) || !parent || !current?.checkout) return;
    const pushed = !current.unpushed[commit.id] && (current.remotes?.remotes.length ?? 0) > 0;
    if (pushed) {
      const confirmed = await usePromptState.confirm({
        title: "Undo a commit that's pushed?",
        message: "The remote has it already, so your next push has to replace the remote's branch.",
        confirmLabel: "Undo",
        danger: true,
      });
      if (!confirmed) return;
    }
    const body = await safeInvoke("git_commit_body", { checkout: current.checkout, commit: commit.id }).catch(() => null);
    const done = await operate(tabId, "Undoing the commit", checkout => safeInvoke("git_reset_to", { checkout, commit: parent }));
    if (!done) return;
    setTab(tabId, state => {
      if (state.checkout !== current.checkout || hasDraft(state)) return;
      Object.assign(state, { summary: commit.subject, description: body?.text ?? "", coAuthors: body?.coAuthors ?? [] });
    });
  }

  async function continueOperation(tabId: string) {
    await operate(tabId, "Going on", checkout => safeInvoke("git_continue", { checkout }));
  }

  async function skipCommit(tabId: string) {
    const going = goingOn(tabId);
    if (!going) return;
    const confirmed = await usePromptState.confirm({
      title: `Skip ${going.stoppedAt ? going.stoppedAt.commit.slice(0, 7) : "this commit"}?`,
      message: "It's left out, along with how you resolved its conflicts, and the rest goes on.",
      confirmLabel: "Skip",
      danger: true,
    });
    if (confirmed) await operate(tabId, "Skipping", checkout => safeInvoke("git_skip", { checkout }));
  }

  async function abortOperation(tabId: string) {
    const going = goingOn(tabId);
    if (!going) return;
    const confirmed = await usePromptState.confirm({
      title: `Abort the ${operationName(going)}?`,
      message: "Everything goes back to how it was before it started. Conflicts you resolved are lost.",
      confirmLabel: "Abort",
      danger: true,
    });
    if (confirmed) await operate(tabId, "Aborting", checkout => safeInvoke("git_abort", { checkout }));
  }

  function loadConflict(checkout: string, path: string): Promise<ConflictView> {
    return safeInvoke("git_conflict", { checkout, path });
  }

  async function resolveBlocks(tabId: string, path: string, version: string, choices: BlockChoice[]): Promise<boolean> {
    const done = await run(tabId, { kind: "files", section: "all", label: "Resolving" }, async checkout => {
      await safeInvoke("git_resolve_blocks", { checkout, path, version, choices });
      return true;
    });
    return done === true;
  }

  async function takeSide(tabId: string, paths: string[], side: ConflictSide) {
    await run(tabId, { kind: "files", section: "all", label: "Resolving" }, checkout => safeInvoke("git_take_side", { checkout, paths, side }));
  }

  // `order` is the commits oldest first, for a plan that starts out rearranged.
  const [planFor, setPlanFor] = createSignal<{ tabId: string, base: string | null, preset: PlanStep | null, order: string[] | null } | null>(null);

  function openPlan(tabId: string, base: string | null, preset: PlanStep | null = null, order: string[] | null = null) {
    if (refuseWhileGoing(tabId)) return;
    if (!tab(tabId)?.status?.branch.name) {
      pushToast("Switch to a branch to change its history");
      return;
    }
    setPlanFor({ tabId, base, preset, order });
  }

  function closePlan() {
    setPlanFor(null);
  }

  // The branch's newest commits are the ones ahead of its upstream, so a plan longer than that rewrites pushed ones.
  async function rewritesPushed(tabId: string, count: number): Promise<boolean> {
    const branch = tab(tabId)?.status?.branch;
    if (!branch?.upstream || branch.ahead === null || count <= branch.ahead) return true;
    const pushed = count - branch.ahead;
    const which = count === 1 ? "The commit is" : pushed === count ? `All ${count} commits are` : `${pushed} of the ${count} commits are`;
    return usePromptState.confirm({
      title: "Rewrite pushed commits?",
      message: `${which} on ${branch.upstream} already, so the next push has to force.`,
      confirmLabel: "Rewrite history",
    });
  }

  // `rewritten` counts the newest commits the plan makes again. Older ones it keeps as they are aren't touched by git.
  async function runPlan(tabId: string, base: string | null, steps: PlanStep[], rewritten: number): Promise<boolean> {
    if (!await rewritesPushed(tabId, rewritten)) return false;
    const result = await operate(tabId, "Changing history", checkout => safeInvoke("git_run_rebase_plan", { checkout, base, steps }));
    return result !== undefined;
  }

  async function refresh(tabId: string) {
    const checkout = tab(tabId)?.checkout;
    if (!checkout || tab(tabId)?.refreshing) return;
    setTab(tabId, state => {
      state.refreshing = true;
    });
    try {
      await safeInvoke("git_refresh", { checkout });
      setTab(tabId, state => {
        state.refreshError = null;
      });
    } catch (error) {
      pushError(error);
    } finally {
      setTab(tabId, state => {
        state.refreshing = false;
      });
    }
  }

  window.addEventListener("focus", () => {
    for (const current of Object.values(store.tabs)) {
      if (current.watchLimited && current.checkout && !onBranches(current)) void safeInvoke("git_refresh", { checkout: current.checkout }).catch(() => undefined);
    }
  });

  function closeTab(tabId: string) {
    clearTimeout(editTimers.get(tabId));
    editTimers.delete(tabId);
    clearTimeout(searchTimers.get(tabId));
    searchTimers.delete(tabId);
    void closeCheckout(tabId).finally(() => {
      setStore(state => {
        delete state.tabs[tabId];
      });
    });
  }

  async function confirmClose(tabId: string): Promise<boolean> {
    const current = tab(tabId);
    const running = current?.busy ?? (current?.syncing && !current.syncing.background ? current.syncing : null);
    if (!running) return true;
    return usePromptState.confirm({
      title: "Close while git is working?",
      message: `${running.label} is still running. It finishes in the background.`,
      confirmLabel: "Close",
    });
  }

  registerTabCloser("git", closeTab, confirmClose);

  setInterval(() => {
    for (const open of Object.values(store.tabs)) {
      if (open.checkout) void fetchIfStale(open.id);
    }
  }, FETCH_CHECK_MS);

  // A folder that sends no change events is read again while its tab is the one showing.
  setInterval(() => {
    const shown = store.tabs[workspace.store.activeGlobalTabId];
    if (!shown?.watchPolled || !shown.checkout || onBranches(shown) || document.visibilityState !== "visible") return;
    const tabId = shown.id;
    void safeInvoke("git_refresh", { checkout: shown.checkout }).then(() => {
      if (tab(tabId)?.refreshError) setTab(tabId, state => {
        state.refreshError = null;
      });
    }, () => loginAgain(tabId));
  }, POLL_MS);

  // Hosts whose login is being asked now, and ones whose login was turned down, which aren't asked again until a
  // repository on them is opened.
  const hostLogins = new Set<string>();
  const hostsTurnedDown = new Set<string>();

  // A repository on an SSH host whose connection dropped logs in again, asking the window when nothing is saved. A
  // host that can't be reached is tried again next round and says why on the tab. A question turned down isn't asked
  // again until the repository is opened again.
  async function loginAgain(tabId: string) {
    const remote = sshFolder(tab(tabId)?.root);
    if (!remote || hostLogins.has(remote.hostId) || hostsTurnedDown.has(remote.hostId)) return;
    hostLogins.add(remote.hostId);
    const channel = remoteChannel(() => undefined);
    try {
      await safeInvoke("git_connect_ssh_host", { hostId: remote.hostId, events: channel.events });
      const checkout = tab(tabId)?.checkout;
      // Quietly, since a refresh that fails for another reason would otherwise say so every round.
      if (checkout) await safeInvoke("git_refresh", { checkout }).then(() => setTab(tabId, state => {
        state.refreshError = null;
      })).catch(() => undefined);
    } catch (error) {
      if (channel.cancelled()) hostsTurnedDown.add(remote.hostId);
      setTab(tabId, state => {
        state.refreshError = errorMessage(error);
      });
    } finally {
      channel.finish();
      hostLogins.delete(remote.hostId);
    }
  }

  createEffect(() => (store.tabs[workspace.store.activeGlobalTabId] ? workspace.store.activeGlobalTabId : null), shown => {
    if (shown) lastShownTab = shown;
  });

  // Showing a Git tab again checks it at once instead of at the next round.
  createEffect(() => {
    const shown = workspace.store.activeGlobalTabId;
    return store.tabs[shown]?.checkout ? shown : null;
  }, shown => {
    // Started after the effect, since it reads the tab's state before its first await.
    if (shown) queueMicrotask(() => void fetchIfStale(shown));
  });

  return {
    store,
    tab,
    repositories,
    repository,
    recentRepositories,
    loaded,
    ensureLoaded,
    loadRepositories,
    openGit,
    openNewGitTab,
    openInNewTab,
    selectRepository,
    addRepository,
    createRepository,
    renameRepository,
    removeRepository,
    editors,
    loadEditors,
    editorFor,
    openInEditor,
    openRepositoryInEditor,
    turnOnSpeedups,
    declineSpeedups,
    setEditor,
    setRepositoryEditor,
    saveCustomEditor,
    removeCustomEditor,
    terminals,
    loadTerminals,
    terminalFor,
    openTerminal,
    setTerminal,
    setRepositoryTerminal,
    saveCustomTerminal,
    removeCustomTerminal,
    addMany,
    findRepositories,
    closeAddMany,
    addRepositories,
    folderPath,
    revealFolder,
    settingsFor,
    openSettings,
    closeSettings,
    remotesChanged,
    placeOf,
    forgeOfTab,
    pick,
    togglePick,
    pickedRows,
    toggleFolder,
    listShown,
    narrowList,
    nextConflict,
    revealed,
    setDraft,
    stage,
    unstage,
    setIncluded,
    setAllIncluded,
    applyCounts,
    discard,
    discardedFor,
    openDiscarded,
    closeDiscarded,
    listDiscarded,
    restoreDiscarded,
    changesOrder,
    setChangesOrder,
    changesView,
    setChangesView,
    running,
    settleForQuit,
    stopOperation,
    ignore,
    commit,
    suggestedSummary,
    undo,
    setAmend,
    loadBranches,
    switchBranch,
    createBranch,
    checkBranchName,
    checkoutCommit,
    fullPath,
    revealPath,
    openPath,
    renameBranch,
    deleteBranch,
    loadTags,
    tagFor,
    openNewTag,
    closeNewTag,
    createTag,
    deleteTag,
    checkoutTag,
    childrenOf,
    childrenOpen,
    loadChildren,
    toggleChildren,
    reloadChildren,
    hasChanges,
    hasChildren,
    worktreeFor,
    openNewWorktree,
    closeNewWorktree,
    createWorktree,
    removeWorktree,
    lockWorktree,
    moveWorktree,
    pruneWorktrees,
    updateSubmodules,
    checkOutRecordedCommit,
    openSubmodule,
    addSubmodule,
    removeSubmodule,
    setSubmoduleUrl,
    setSubmoduleBranch,
    syncSubmodules,
    loadStashes,
    selectStash,
    selectStashFile,
    stashFor,
    openNewStash,
    closeNewStash,
    createStash,
    applyStash,
    applyStashFiles,
    dropStash,
    renameStash,
    stashToBranch,
    copyStashPatch,
    pushTags,
    keepTagLocal,
    refresh,
    loadRemotes,
    loadHistory,
    setHistoryFilter,
    clearHistoryFilter,
    stopHistory,
    showFileHistory,
    showLineHistory,
    showBranchHistory,
    loadReflog,
    showReflog,
    closeReflog,
    openCompare,
    showIncoming,
    clearIncoming,
    setCompare,
    closeCompare,
    showCompareRange,
    showCompareCommit,
    selectCompareFile,
    setRequestFiles,
    selectRequestFile,
    openBlame,
    closeBlame,
    showCommit,
    setHistoryQuery,
    searchHistory,
    historyOrder,
    setHistoryOrder,
    historyGraph,
    setHistoryGraph,
    autoFetchMinutes,
    setAutoFetch,
    setView,
    selectCommit,
    selectCommitFile,
    lookForAllRenames,
    reportError,
    trustFolder,
    fetch,
    pull,
    push,
    cancelSync,
    publishFor,
    openPublish,
    closePublish,
    publish,
    cloneFor,
    cloning,
    openClone,
    closeClone,
    connectHost,
    onHostFor,
    openOnHost,
    closeOnHost,
    addOnHost,
    clone,
    cancelClone,
    placeRepository,
    locateRepository,
    repositoryGroups,
    // Shared by the repository picker and Home's Repositories panel.
    closedSections: createClosedSections(),
    setRepositoryGroup,
    newRepositoryGroup,
    cloneGroup,
    mergeFor,
    openMerge,
    closeMerge,
    joinBranch,
    cherryPick,
    revertCommit,
    resetTo,
    undoCommit,
    continueOperation,
    skipCommit,
    abortOperation,
    loadConflict,
    resolveBlocks,
    takeSide,
    planFor,
    openPlan,
    closePlan,
    runPlan,
  };
}

const useGitState = createRoot(useGitStateInner);
export default useGitState;
