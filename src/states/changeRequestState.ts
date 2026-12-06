import { createRoot, createSignal, createStore, reconcile } from "solid-js";
import { immediateWrite } from "@core/helpers/immediateWrite";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { generateId } from "@core/helpers";
import { remoteChannel } from "@core/helpers/git/remoteAsks";
import {
  ChangeDraft, ChangeEdit, ChangeFilter, ChangeRequest, ChangeRequestDetail, ChangesInfo, Check, CommentKind, ForgeComment, ForgeLabel, ForgeNotification,
  LineComment, MergeMethod, NotificationReason, RefComparison, Rerun, ReviewEvent, ReviewThread, SavedReview,
} from "@core/types";
import useGitState from "./gitState";
import usePromptState from "./promptState";
import useToastState from "./toastState";
import useSettingsState from "./settingsState";

export type RequestPane = "conversation" | "commits" | "files" | "checks";

export type CheckLog = { job: number, name: string, text: string | null, error: string | null };

// The change request view of one Git tab.
export type RequestsTab = {
  repositoryId: string | null,
  // Null while it's asked, and when the repository isn't on a forge an account can read.
  info: ChangesInfo | null,
  infoLoaded: boolean,
  filter: ChangeFilter,
  text: string,
  list: ChangeRequest[] | null,
  listLoading: boolean,
  listError: string | null,
  selected: number | null,
  detail: ChangeRequestDetail | null,
  detailLoading: boolean,
  detailError: string | null,
  pane: RequestPane,
  threads: ReviewThread[] | null,
  checks: Check[] | null,
  checksLoading: boolean,
  checksError: string | null,
  files: RefComparison | null,
  filesLoading: string | null,
  filesError: string | null,
  log: CheckLog | null,
  // Line comments and the summary of the review being written, kept in Rust until it's sent.
  review: SavedReview,
  // An action running on the picked change request, shown on its button.
  busy: string | null,
  labels: ForgeLabel[] | null,
};

const SEARCH_SETTLE_MS = 300;
// While a check runs, its list is asked for again this often, only while the Checks pane shows.
const CHECKS_REFRESH_MS = 15_000;
const NOTIFY_CHECK_MS = 60_000;
const UNKNOWN_RETRY_MS = 3000;
const UNKNOWN_TRIES = 3;

function emptyRequests(repositoryId: string | null): RequestsTab {
  return {
    repositoryId,
    info: null,
    infoLoaded: false,
    filter: "open",
    text: "",
    list: null,
    listLoading: false,
    listError: null,
    selected: null,
    detail: null,
    detailLoading: false,
    detailError: null,
    pane: "conversation",
    threads: null,
    checks: null,
    checksLoading: false,
    checksError: null,
    files: null,
    filesLoading: null,
    filesError: null,
    log: null,
    review: { body: "", comments: [] },
    busy: null,
    labels: null,
  };
}

function useChangeRequestStateInner() {
  const git = useGitState;
  const { pushError, pushToast } = useToastState;
  const [store, writeStore] = createStore<{ tabs: Record<string, RequestsTab> }>({ tabs: {} });
  const setStore = immediateWrite(writeStore);
  // The open change request of each branch, by `<repository>|<remote>/<branch>`. Null when it has none.
  const [branchRequests, writeBranchRequests] = createStore<Record<string, ChangeRequest | null>>({});
  const setBranchRequests = immediateWrite(writeBranchRequests);
  const askedBranches = new Map<string, number>();
  const unknownTries = new Map<string, { number: number, count: number }>();
  const searchTimers = new Map<string, ReturnType<typeof setTimeout>>();
  // The create dialog, for which tab.
  const [createFor, setCreateFor] = createSignal<string | null>(null);
  const [mergeFor, setMergeFor] = createSignal<{ tabId: string, method: MergeMethod } | null>(null);

  function tab(tabId: string): RequestsTab | undefined {
    return store.tabs[tabId];
  }

  function setTab(tabId: string, change: (state: RequestsTab) => void) {
    setStore(current => {
      const state = current.tabs[tabId];
      if (state) change(state);
    });
  }

  // Each change only lands while the tab still shows the same change request.
  function setPicked(tabId: string, number: number, change: (state: RequestsTab) => void) {
    setTab(tabId, state => {
      if (state.selected === number) change(state);
    });
  }

  function repositoryOf(tabId: string): string | null {
    return git.tab(tabId)?.repositoryId ?? null;
  }

  // Asked when the tab shows another repository. The view only shows once there's a forge to ask.
  async function ensure(tabId: string) {
    const repositoryId = repositoryOf(tabId);
    const current = tab(tabId);
    if (current && current.repositoryId === repositoryId) return;
    setStore(state => {
      const fresh = emptyRequests(repositoryId);
      const existing = state.tabs[tabId];
      if (existing) reconcile(fresh, null)(existing);
      else state.tabs[tabId] = fresh;
    });
    git.setRequestFiles(tabId, null, null);
    if (!repositoryId) return;
    const info = await safeInvoke("forge_changes_info", { repository: repositoryId }).catch(() => null);
    setTab(tabId, state => {
      if (state.repositoryId !== repositoryId) return;
      state.info = info;
      state.infoLoaded = true;
    });
    // Loaded ahead, so the top bar's button can say how many are open and the view opens at once.
    if (info && tab(tabId)?.repositoryId === repositoryId) void loadList(tabId);
  }

  // After signing in or out, or remotes changing.
  function forget(tabId: string) {
    setStore(state => {
      delete state.tabs[tabId];
    });
    void ensure(tabId);
  }

  function forgetAll() {
    askedBranches.clear();
    for (const tabId of Object.keys(store.tabs)) forget(tabId);
  }

  async function loadList(tabId: string) {
    const current = tab(tabId);
    const repository = current?.repositoryId;
    if (!current || !repository || !current.info) return;
    const asked = { filter: current.filter, text: current.text };
    setTab(tabId, state => {
      state.listLoading = true;
    });
    try {
      const list = await safeInvoke("forge_change_requests", { repository, filter: asked.filter, text: asked.text });
      setTab(tabId, state => {
        if (state.repositoryId !== repository || state.filter !== asked.filter || state.text !== asked.text) return;
        state.list = list;
        state.listError = null;
      });
    } catch (error) {
      setTab(tabId, state => {
        if (state.repositoryId === repository) state.listError = errorMessage(error);
      });
    } finally {
      setTab(tabId, state => {
        state.listLoading = false;
      });
    }
  }

  function setFilter(tabId: string, filter: ChangeFilter) {
    setTab(tabId, state => {
      state.filter = filter;
      state.list = null;
    });
    void loadList(tabId);
  }

  function setText(tabId: string, text: string) {
    setTab(tabId, state => {
      state.text = text;
    });
    clearTimeout(searchTimers.get(tabId));
    searchTimers.set(tabId, setTimeout(() => void loadList(tabId), SEARCH_SETTLE_MS));
  }

  async function select(tabId: string, number: number | null) {
    const current = tab(tabId);
    if (!current || current.selected === number) return;
    setTab(tabId, state => {
      state.selected = number;
      state.detail = null;
      state.detailError = null;
      state.threads = null;
      state.checks = null;
      state.checksError = null;
      state.files = null;
      state.filesError = null;
      state.filesLoading = null;
      state.log = null;
      state.review = { body: "", comments: [] };
      state.busy = null;
    });
    git.setRequestFiles(tabId, null, null);
    if (number === null) return;
    const repository = current.repositoryId;
    if (repository) {
      // A line comment added before the saved review arrived is kept after its comments.
      void safeInvoke("forge_review_draft", { repository, number }).then(saved => setPicked(tabId, number, state => {
        state.review = { body: state.review.body || saved.body, comments: [...saved.comments, ...state.review.comments] };
      }), () => undefined);
    }
    await loadDetail(tabId);
  }

  async function loadDetail(tabId: string) {
    const current = tab(tabId);
    const number = current?.selected;
    const repository = current?.repositoryId;
    if (!current || number === null || number === undefined || !repository) return;
    setTab(tabId, state => {
      state.detailLoading = true;
    });
    try {
      const [detail, threads] = await Promise.all([
        safeInvoke("forge_change_request", { repository, number }),
        safeInvoke("forge_review_threads", { repository, number }).catch(() => null),
      ]);
      setPicked(tabId, number, state => {
        state.detail = detail;
        state.detailError = null;
        if (threads) state.threads = threads;
        // The list row follows what the page says now.
        const row = state.list?.find(item => item.number === number);
        if (row) Object.assign(row, { title: detail.title, state: detail.state, review: detail.review, checks: detail.checks, labels: detail.labels, comments: detail.comments });
      });
      const pane = tab(tabId)?.pane;
      if (pane === "checks") void loadChecks(tabId);
      if (pane === "files" || pane === "commits") void loadFiles(tabId);
      // The forge works out whether it can be merged after it's first asked, so it's asked again a few times.
      const tries = unknownTries.get(tabId);
      const open = detail.state === "open" || detail.state === "draft";
      if (open && detail.mergeable === "unknown" && (tries?.number !== number || tries.count < UNKNOWN_TRIES)) {
        unknownTries.set(tabId, { number, count: tries?.number === number ? tries.count + 1 : 1 });
        setTimeout(() => {
          if (tab(tabId)?.selected === number && !tab(tabId)?.busy) void loadDetail(tabId);
        }, UNKNOWN_RETRY_MS);
      }
    } catch (error) {
      setPicked(tabId, number, state => {
        state.detailError = errorMessage(error);
      });
    } finally {
      setPicked(tabId, number, state => {
        state.detailLoading = false;
      });
    }
  }

  function setPane(tabId: string, pane: RequestPane) {
    setTab(tabId, state => {
      state.pane = pane;
    });
    if (pane === "checks") void loadChecks(tabId);
    if (pane === "files" || pane === "commits") void loadFiles(tabId);
  }

  async function loadChecks(tabId: string) {
    const current = tab(tabId);
    const detail = current?.detail;
    const repository = current?.repositoryId;
    if (!current || !detail || !repository || current.checksLoading) return;
    const number = detail.number;
    setTab(tabId, state => {
      state.checksLoading = true;
    });
    try {
      const checks = await safeInvoke("forge_checks", { repository, commit: detail.headCommit });
      setPicked(tabId, number, state => {
        state.checks = checks;
        state.checksError = null;
      });
    } catch (error) {
      setPicked(tabId, number, state => {
        state.checksError = errorMessage(error);
      });
    } finally {
      setTab(tabId, state => {
        state.checksLoading = false;
      });
    }
  }

  // Fetched from the forge when its commits aren't here, with git's questions asked like a fetch's.
  async function loadFiles(tabId: string) {
    const current = tab(tabId);
    const detail = current?.detail;
    const checkout = git.tab(tabId)?.checkout;
    if (!current || !detail || !checkout || current.filesLoading !== null) return;
    if (current.files && current.files.otherId === detail.headCommit && current.files.baseId === detail.baseCommit) return;
    const number = detail.number;
    setTab(tabId, state => {
      state.filesLoading = "Reading";
      state.filesError = null;
    });
    const channel = remoteChannel(progress => setPicked(tabId, number, state => {
      state.filesLoading = progress.percent > 0 ? `${progress.phase} ${progress.percent}%` : progress.phase;
    }));
    try {
      const files = await safeInvoke("git_change_request_files", {
        checkout,
        number,
        head: detail.headCommit,
        base: detail.baseCommit,
        baseBranch: detail.baseBranch,
        operation: generateId(),
        events: channel.events,
      });
      setPicked(tabId, number, state => {
        state.files = files;
      });
      if (tab(tabId)?.selected === number) git.setRequestFiles(tabId, files.key, files.files);
    } catch (error) {
      setPicked(tabId, number, state => {
        state.filesError = errorMessage(error);
      });
    } finally {
      channel.finish();
      setTab(tabId, state => {
        state.filesLoading = null;
      });
    }
  }

  async function openLog(tabId: string, check: Check) {
    const repository = tab(tabId)?.repositoryId;
    const job = check.job;
    if (!repository || job === null) return;
    setTab(tabId, state => {
      state.log = { job, name: check.name, text: null, error: null };
    });
    try {
      const text = await safeInvoke("forge_check_log", { repository, job });
      setTab(tabId, state => {
        if (state.log?.job === job) state.log.text = text;
      });
    } catch (error) {
      setTab(tabId, state => {
        if (state.log?.job === job) state.log.error = errorMessage(error);
      });
    }
  }

  function closeLog(tabId: string) {
    setTab(tabId, state => {
      state.log = null;
    });
  }

  // Runs an action on the picked change request and reads its page again after.
  async function act(tabId: string, label: string, work: (repository: string, detail: ChangeRequestDetail) => Promise<unknown>, reloadList = false): Promise<boolean> {
    const current = tab(tabId);
    const detail = current?.detail;
    const repository = current?.repositoryId;
    if (!current || !detail || !repository || current.busy) return false;
    setTab(tabId, state => {
      state.busy = label;
    });
    try {
      await work(repository, detail);
      return true;
    } catch (error) {
      pushError(error);
      return false;
    } finally {
      setTab(tabId, state => {
        state.busy = null;
      });
      await loadDetail(tabId);
      if (reloadList) void loadList(tabId);
    }
  }

  function rerun(tabId: string, rerun: Rerun) {
    void act(tabId, "Running again", repository => safeInvoke("forge_rerun", { repository, rerun })).then(done => {
      if (done) void loadChecks(tabId);
    });
  }

  function comment(tabId: string, body: string): Promise<boolean> {
    return act(tabId, "Commenting", (repository, detail) => safeInvoke("forge_comment", { repository, number: detail.number, body }));
  }

  function reply(tabId: string, to: number, body: string): Promise<boolean> {
    return act(tabId, "Replying", (repository, detail) => safeInvoke("forge_reply", { repository, number: detail.number, to, body }));
  }

  async function editComment(tabId: string, item: ForgeComment) {
    const body = await usePromptState.askForText({ title: "Edit comment", label: "Comment", initial: item.body, confirmLabel: "Save", multiline: true });
    if (body === null || body.trim() === item.body.trim()) return;
    await act(tabId, "Saving", repository => safeInvoke("forge_edit_comment", { repository, kind: item.kind, id: item.id, body }));
  }

  async function deleteComment(tabId: string, kind: CommentKind, id: number) {
    const sure = await usePromptState.confirm({ title: "Delete comment", message: "Delete this comment? It's gone for everyone.", confirmLabel: "Delete", danger: true });
    if (!sure) return;
    await act(tabId, "Deleting", repository => safeInvoke("forge_delete_comment", { repository, kind, id }));
  }

  function resolveThread(tabId: string, thread: ReviewThread) {
    void act(tabId, thread.resolved ? "Opening" : "Resolving", repository => safeInvoke("forge_resolve_thread", { repository, id: thread.id, resolved: !thread.resolved }));
  }

  function saveReview(tabId: string) {
    const current = tab(tabId);
    const number = current?.selected;
    const repository = current?.repositoryId;
    if (!current || !repository || number === null || number === undefined) return;
    const draft: SavedReview = { body: current.review.body, comments: current.review.comments.map(item => ({ ...item })) };
    void safeInvoke("forge_save_review_draft", { repository, number, draft }).catch(pushError);
  }

  function addLineComment(tabId: string, item: LineComment) {
    setTab(tabId, state => {
      state.review.comments.push(item);
    });
    saveReview(tabId);
  }

  function removeLineComment(tabId: string, index: number) {
    setTab(tabId, state => {
      state.review.comments.splice(index, 1);
    });
    saveReview(tabId);
  }

  function setReviewBody(tabId: string, body: string) {
    setTab(tabId, state => {
      state.review.body = body;
    });
    saveReview(tabId);
  }

  async function submitReview(tabId: string, event: ReviewEvent): Promise<boolean> {
    const current = tab(tabId);
    if (!current?.detail) return false;
    const review = { event, body: current.review.body, comments: current.review.comments.map(item => ({ ...item })), commit: current.detail.headCommit };
    const done = await act(tabId, "Sending the review", (repository, detail) => safeInvoke("forge_submit_review", { repository, number: detail.number, review }));
    if (done) {
      setTab(tabId, state => {
        state.review = { body: "", comments: [] };
      });
      pushToast("Review sent", "success");
    }
    return done;
  }

  // The head becomes a local branch first, then it's switched to like any branch, asking about local changes.
  async function prepare(tabId: string, number: number): Promise<string | null> {
    const checkout = git.tab(tabId)?.checkout;
    if (!checkout) return null;
    setTab(tabId, state => {
      if (state.selected === number) state.busy = "Fetching";
    });
    const channel = remoteChannel(progress => setTab(tabId, state => {
      if (state.selected === number) state.busy = progress.percent > 0 ? `Fetching ${progress.percent}%` : "Fetching";
    }));
    try {
      const branch = await safeInvoke("git_prepare_change_request", { checkout, number, operation: generateId(), events: channel.events });
      void git.loadBranches(tabId);
      return branch;
    } catch (error) {
      git.reportError(tabId, error);
      return null;
    } finally {
      channel.finish();
      setTab(tabId, state => {
        if (state.busy?.startsWith("Fetching")) state.busy = null;
      });
    }
  }

  async function checkout(tabId: string, number: number) {
    const branch = await prepare(tabId, number);
    if (branch) await git.switchBranch(tabId, branch, false);
  }

  async function worktree(tabId: string, number: number) {
    const branch = await prepare(tabId, number);
    if (branch) git.openNewWorktree(tabId, null, branch);
  }

  function openMerge(tabId: string, method: MergeMethod) {
    setMergeFor({ tabId, method });
  }

  function closeMerge() {
    setMergeFor(null);
  }

  async function merge(tabId: string, method: MergeMethod, title: string | null, message: string | null, deleteBranch: boolean): Promise<boolean> {
    const detail = tab(tabId)?.detail;
    if (!detail) return false;
    const removing = deleteBranch && !detail.headOwner ? detail.headBranch : null;
    const done = await act(tabId, "Merging", repository => safeInvoke("forge_merge", { repository, number: detail.number, merge: { method, title, message, head: detail.headCommit }, deleteBranch: removing }), true);
    if (done) {
      pushToast(`#${detail.number} is merged`, "success");
      void git.fetch(tabId, true);
    }
    return done;
  }

  function setAutoMerge(tabId: string, method: MergeMethod | null) {
    void act(tabId, method ? "Turning on auto merge" : "Turning off auto merge", (repository, detail) => safeInvoke("forge_set_auto_merge", { repository, id: detail.id, method }));
  }

  function updateBranch(tabId: string) {
    void act(tabId, "Updating the branch", (repository, detail) => safeInvoke("forge_update_branch", { repository, number: detail.number, head: detail.headCommit }));
  }

  function edit(tabId: string, change: ChangeEdit, label: string): Promise<boolean> {
    return act(tabId, label, (repository, detail) => safeInvoke("forge_edit_change_request", { repository, number: detail.number, edit: change }), true);
  }

  async function close(tabId: string) {
    const detail = tab(tabId)?.detail;
    if (!detail) return;
    const sure = await usePromptState.confirm({ title: `Close #${detail.number}?`, message: `"${detail.title}" is closed without merging. It can be opened again.`, confirmLabel: "Close" });
    if (sure) await edit(tabId, { state: "closed" }, "Closing");
  }

  function reopen(tabId: string) {
    void edit(tabId, { state: "open" }, "Opening again");
  }

  async function editTitle(tabId: string) {
    const detail = tab(tabId)?.detail;
    if (!detail) return;
    const title = await usePromptState.askForText({ title: "Edit title", label: "Title", initial: detail.title, confirmLabel: "Save" });
    if (title?.trim() && title.trim() !== detail.title) await edit(tabId, { title: title.trim() }, "Saving");
  }

  async function editBody(tabId: string) {
    const detail = tab(tabId)?.detail;
    if (!detail) return;
    const body = await usePromptState.askForText({ title: "Edit description", label: "Description", initial: detail.body, confirmLabel: "Save", multiline: true });
    if (body !== null && body !== detail.body) await edit(tabId, { body }, "Saving");
  }

  function setDraft(tabId: string, draft: boolean) {
    void act(tabId, draft ? "Making it a draft" : "Marking ready", (repository, detail) => safeInvoke("forge_set_draft", { repository, id: detail.id, draft }), true);
  }

  async function loadLabels(tabId: string): Promise<ForgeLabel[]> {
    const current = tab(tabId);
    if (current?.labels) return current.labels;
    const repository = current?.repositoryId;
    if (!repository) return [];
    try {
      const labels = await safeInvoke("forge_labels", { repository });
      setTab(tabId, state => {
        state.labels = labels;
      });
      return labels;
    } catch (error) {
      pushError(error);
      return [];
    }
  }

  function toggleLabel(tabId: string, name: string) {
    const detail = tab(tabId)?.detail;
    if (!detail) return;
    const has = detail.labels.some(label => label.name === name);
    const labels = has ? detail.labels.filter(label => label.name !== name).map(label => label.name) : [...detail.labels.map(label => label.name), name];
    void act(tabId, "Saving labels", repository => safeInvoke("forge_set_labels", { repository, number: detail.number, labels }), true);
  }

  async function askReviewer(tabId: string) {
    const name = await usePromptState.askForText({ title: "Ask for a review", label: "Login, or organization/team", initial: "", confirmLabel: "Ask" });
    if (!name?.trim()) return;
    await act(tabId, "Asking for a review", (repository, detail) => safeInvoke("forge_request_reviewers", { repository, number: detail.number, add: [name.trim()], remove: [] }));
  }

  function removeReviewer(tabId: string, name: string) {
    void act(tabId, "Taking the request back", (repository, detail) => safeInvoke("forge_request_reviewers", { repository, number: detail.number, add: [], remove: [name] }));
  }

  // The branch's upstream, which a new change request's head is named from. Null for a branch that isn't pushed.
  function upstreamOf(tabId: string): { remote: string, branch: string } | null {
    const upstream = git.tab(tabId)?.status?.branch.upstream;
    if (!upstream) return null;
    const remotes = git.tab(tabId)?.remotes?.remotes ?? [];
    const remote = remotes.map(item => item.name).sort((a, b) => b.length - a.length).find(name => upstream.startsWith(`${name}/`));
    return remote ? { remote, branch: upstream.slice(remote.length + 1) } : null;
  }

  // The open change request of the tab's branch, asked again at most once a minute per branch.
  function forBranch(tabId: string): ChangeRequest | null | undefined {
    const repository = repositoryOf(tabId);
    const upstream = upstreamOf(tabId);
    if (!repository || !upstream) return null;
    const key = `${repository}|${upstream.remote}/${upstream.branch}`;
    const known = branchRequests[key];
    const asked = askedBranches.get(key) ?? 0;
    if (Date.now() - asked > NOTIFY_CHECK_MS) {
      askedBranches.set(key, Date.now());
      void safeInvoke("forge_change_request_for_branch", { repository, remote: upstream.remote, branch: upstream.branch }).then(
        found => setBranchRequests(state => {
          state[key] = found;
        }),
        () => askedBranches.delete(key),
      );
    }
    return known;
  }

  function forgetBranch(tabId: string) {
    const repository = repositoryOf(tabId);
    const upstream = upstreamOf(tabId);
    if (repository && upstream) askedBranches.delete(`${repository}|${upstream.remote}/${upstream.branch}`);
  }

  function openCreate(tabId: string) {
    setCreateFor(tabId);
  }

  function closeCreate() {
    setCreateFor(null);
  }

  async function create(tabId: string, draft: ChangeDraft): Promise<boolean> {
    const repository = repositoryOf(tabId);
    if (!repository) return false;
    try {
      const made = await safeInvoke("forge_create_change_request", { repository, draft });
      pushToast(`#${made.number} is open`, "success");
      forgetBranch(tabId);
      await ensure(tabId);
      git.setView(tabId, "requests");
      setFilter(tabId, "open");
      await select(tabId, made.number);
      return true;
    } catch (error) {
      pushError(error);
      // Made, but reviewers or labels failed: the message says so, and the list shows it.
      forgetBranch(tabId);
      void loadList(tabId);
      return false;
    }
  }

  function template(tabId: string): Promise<string | null> {
    const repository = repositoryOf(tabId);
    const checkout = git.tab(tabId)?.checkout;
    if (!repository || !checkout) return Promise.resolve(null);
    return safeInvoke("forge_change_template", { repository, checkout }).catch(() => null);
  }

  // Opens a change request from a notification or a link: its repository's tab, the view, and the change request.
  async function show(repositoryId: string, number: number) {
    await git.openGit(repositoryId);
    const tabId = Object.values(git.store.tabs).find(item => item.repositoryId === repositoryId)?.id;
    if (!tabId) return;
    await ensure(tabId);
    git.setView(tabId, "requests");
    if (!tab(tabId)?.list) void loadList(tabId);
    await select(tabId, number);
  }

  function reasonsShown(): NotificationReason[] {
    const notify = useSettingsState.settings.git.notify;
    const reasons: NotificationReason[] = [];
    if (notify.reviewRequested) reasons.push("reviewRequested");
    if (notify.mention) reasons.push("mention");
    if (notify.comment) reasons.push("comment");
    if (notify.checksFailed) reasons.push("checksFailed");
    return reasons;
  }

  function notificationText(item: ForgeNotification): string {
    const where = `${item.repo.owner}/${item.repo.name}${item.number ? ` #${item.number}` : ""}`;
    const why: Record<NotificationReason, string> = {
      reviewRequested: "Review asked of you",
      mention: "You were mentioned",
      comment: "New comment",
      checksFailed: "Checks failed",
      other: "Update",
    };
    return `${why[item.reason]} on ${where}: ${item.title}`;
  }

  // Polled while Fran runs. The OS shows them while the window isn't in front, a toast when it is.
  async function pollNotifications() {
    const shown = reasonsShown();
    if (shown.length === 0 || !useSettingsState.settings.features.git) return;
    let fresh: ForgeNotification[];
    try {
      fresh = await safeInvoke("forge_notifications", { show: shown, focused: document.hasFocus() });
    } catch {
      return;
    }
    if (!document.hasFocus()) return;
    for (const item of fresh) {
      if (!shown.includes(item.reason)) continue;
      const repositoryId = item.repository;
      const number = item.number;
      const action = repositoryId && number ? { label: "Open", run: () => void show(repositoryId, number) } : undefined;
      pushToast(notificationText(item), "info", 9000, action);
    }
  }

  setInterval(() => void pollNotifications(), NOTIFY_CHECK_MS);
  setTimeout(() => void pollNotifications(), 5000);

  // Checks that are still running are asked for again while their pane shows.
  setInterval(() => {
    for (const [tabId, state] of Object.entries(store.tabs)) {
      if (state.pane !== "checks" || git.tab(tabId)?.view !== "requests") continue;
      if (state.checks?.some(check => check.status === "running" || check.status === "queued" || check.status === "waiting")) void loadChecks(tabId);
    }
  }, CHECKS_REFRESH_MS);

  return {
    store,
    tab,
    ensure,
    forget,
    forgetAll,
    loadList,
    setFilter,
    setText,
    select,
    loadDetail,
    setPane,
    loadChecks,
    loadFiles,
    openLog,
    closeLog,
    rerun,
    comment,
    reply,
    editComment,
    deleteComment,
    resolveThread,
    addLineComment,
    removeLineComment,
    setReviewBody,
    submitReview,
    checkout,
    worktree,
    mergeFor,
    openMerge,
    closeMerge,
    merge,
    setAutoMerge,
    updateBranch,
    close,
    reopen,
    editTitle,
    editBody,
    setDraft,
    loadLabels,
    toggleLabel,
    askReviewer,
    removeReviewer,
    upstreamOf,
    forBranch,
    createFor,
    openCreate,
    closeCreate,
    create,
    template,
    show,
  };
}

const useChangeRequestState = createRoot(useChangeRequestStateInner);
export default useChangeRequestState;
