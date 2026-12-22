import { createRoot, createSignal, createStore, reconcile } from "solid-js";
import { save } from "@tauri-apps/plugin-dialog";
import { immediateWrite } from "@core/helpers/immediateWrite";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { Artifact, CheckStatus, Rerun, RunDetail, RunFilter, StepLog, Workflow, WorkflowFile, WorkflowRun } from "@core/types";
import useGitState from "./gitState";
import useChangeRequestState from "./changeRequestState";
import usePromptState from "./promptState";
import useToastState from "./toastState";

// `left` is how many more reads a log gets once its step is done, since what was read while it ran isn't all of it.
export type LoadedLog = { log: StepLog | null, error: string | null, left: number };

// The Actions view of one Git tab.
export type RunsTab = {
  // From `gitState.placeOf`, so a submodule has its own.
  repositoryId: string | null,
  workflows: Workflow[] | null,
  filter: RunFilter,
  runs: WorkflowRun[] | null,
  total: number,
  pages: number,
  loading: boolean,
  error: string | null,
  // The run open in the side column, and its job shown on the right (null is the summary).
  picked: number | null,
  job: number | null,
  detail: RunDetail | null,
  detailError: string | null,
  // The workflow file at the run's commit, for the graph. Null while asked or when it can't be read.
  file: WorkflowFile | null,
  fileError: string | null,
  // By `<job>:<step>`.
  logs: Record<string, LoadedLog>,
  busy: string | null,
};

const STILL_GOING: CheckStatus[] = ["queued", "running", "waiting"];
// GitHub answers a started workflow before the run exists, so the list is asked again a few times.
const STARTED_TRIES = 5;
const STARTED_EVERY_MS = 2000;
// GitHub can take a moment to hand out the log of a step that just finished.
const FINISHED_LOG_TRIES = 6;

export function isGoing(status: CheckStatus): boolean {
  return STILL_GOING.includes(status);
}

export function logKey(job: number, step: number): string {
  return `${job}:${step}`;
}

function emptyRuns(repositoryId: string | null): RunsTab {
  return {
    repositoryId,
    workflows: null,
    filter: { workflow: null, branch: null, event: null, state: null },
    runs: null,
    total: 0,
    pages: 0,
    loading: false,
    error: null,
    picked: null,
    job: null,
    detail: null,
    detailError: null,
    file: null,
    fileError: null,
    logs: {},
    busy: null,
  };
}

function useRunStateInner() {
  const git = useGitState;
  const requests = useChangeRequestState;
  const { pushError, pushToast } = useToastState;
  const [store, writeStore] = createStore<{ tabs: Record<string, RunsTab> }>({ tabs: {} });
  const setStore = immediateWrite(writeStore);
  const [startFor, setStartFor] = createSignal<string | null>(null);

  function tab(tabId: string): RunsTab | undefined {
    return store.tabs[tabId];
  }

  function setTab(tabId: string, change: (state: RunsTab) => void) {
    setStore(current => {
      const state = current.tabs[tabId];
      if (state) change(state);
    });
  }

  function setPicked(tabId: string, id: number, change: (state: RunsTab) => void) {
    setTab(tabId, state => {
      if (state.picked === id) change(state);
    });
  }

  // Whether the tab's repository is on a forge that has runs, as the change request view found out.
  function available(tabId: string): boolean {
    return requests.tab(tabId)?.info?.capabilities.runs === true;
  }

  // Started over when the tab shows another repository. Loads the first page the first time.
  function ensure(tabId: string) {
    const repositoryId = git.placeOf(tabId);
    if (tab(tabId)?.repositoryId === repositoryId) return;
    setStore(state => {
      const fresh = emptyRuns(repositoryId);
      const existing = state.tabs[tabId];
      if (existing) reconcile(fresh, null)(existing);
      else state.tabs[tabId] = fresh;
    });
    if (!repositoryId) return;
    void safeInvoke("forge_workflows", { repository: repositoryId }).then(workflows => setTab(tabId, state => {
      if (state.repositoryId === repositoryId) state.workflows = workflows;
    }), () => undefined);
    void loadRuns(tabId);
  }

  // The first `pages` pages again, or one more with `more`.
  async function loadRuns(tabId: string, more = false) {
    const current = tab(tabId);
    const repository = current?.repositoryId;
    if (!current || !repository || (more && (current.loading || (current.runs?.length ?? 0) >= current.total))) return;
    const filter = { ...current.filter };
    const pages = more ? current.pages + 1 : Math.max(1, current.pages);
    setTab(tabId, state => {
      state.loading = true;
    });
    try {
      const first = more ? current.pages + 1 : 1;
      const found = await Promise.all(Array.from({ length: pages - first + 1 }, (_, at) => safeInvoke("forge_runs", { repository, filter, page: first + at })));
      setTab(tabId, state => {
        if (state.repositoryId !== repository || JSON.stringify(state.filter) !== JSON.stringify(filter)) return;
        const runs = found.flatMap(page => page.runs);
        if (more && state.runs) state.runs.push(...runs.filter(run => !state.runs?.some(known => known.id === run.id)));
        else if (state.runs) reconcile(runs, "id")(state.runs);
        else state.runs = runs;
        state.total = found[found.length - 1]?.total ?? 0;
        state.pages = pages;
        state.error = null;
      });
    } catch (error) {
      setTab(tabId, state => {
        if (state.repositoryId === repository) state.error = errorMessage(error);
      });
    } finally {
      setTab(tabId, state => {
        state.loading = false;
      });
    }
  }

  function setFilter(tabId: string, change: Partial<RunFilter>) {
    setTab(tabId, state => {
      Object.assign(state.filter, change);
      state.runs = null;
      state.pages = 0;
    });
    void loadRuns(tabId);
  }

  async function pick(tabId: string, id: number | null) {
    const current = tab(tabId);
    if (!current || current.picked === id) return;
    setTab(tabId, state => {
      state.picked = id;
      state.job = null;
      state.detail = null;
      state.detailError = null;
      state.file = null;
      state.fileError = null;
      state.logs = {};
      state.busy = null;
    });
    if (id === null) return;
    const run = current.runs?.find(item => item.id === id);
    const repository = current.repositoryId;
    // Read next to the run's details, since the graph waits for it.
    if (run && repository) void loadFile(tabId, id, repository, run.path, run.commit);
    await loadDetail(tabId);
  }

  // A workflow file at a commit never changes, so each is read once.
  const files = new Map<string, Promise<WorkflowFile>>();
  async function loadFile(tabId: string, id: number, repository: string, path: string, reference: string) {
    const key = `${repository}\n${path}\n${reference}`;
    let reading = files.get(key);
    if (!reading) {
      reading = safeInvoke("forge_workflow_file", { repository, path, reference });
      files.set(key, reading);
      reading.catch(() => files.delete(key));
    }
    try {
      const file = await reading;
      setPicked(tabId, id, state => {
        state.file = file;
      });
    } catch (error) {
      setPicked(tabId, id, state => {
        state.fileError = errorMessage(error);
      });
    }
  }

  async function loadDetail(tabId: string) {
    const current = tab(tabId);
    const id = current?.picked;
    const repository = current?.repositoryId;
    if (!current || id === null || id === undefined || !repository) return;
    try {
      const detail = await safeInvoke("forge_run", { repository, id });
      setPicked(tabId, id, state => {
        if (state.detail) reconcile(detail, "id")(state.detail);
        else state.detail = detail;
        state.detailError = null;
        // The list row follows what the run says now.
        const row = state.runs?.find(item => item.id === id);
        if (row) reconcile(detail.run, "id")(row);
      });
    } catch (error) {
      setPicked(tabId, id, state => {
        state.detailError = errorMessage(error);
      });
    }
  }

  function showJob(tabId: string, job: number | null) {
    setTab(tabId, state => {
      state.job = job;
    });
  }

  async function loadLog(tabId: string, job: number, step: number, running = false) {
    const current = tab(tabId);
    const id = current?.picked;
    const repository = current?.repositoryId;
    if (!current || id === null || id === undefined || !repository) return;
    const key = logKey(job, step);
    try {
      const log = await safeInvoke("forge_step_log", { repository, job, step });
      setPicked(tabId, id, state => {
        const known = state.logs[key];
        const read = { log, error: null, left: running ? FINISHED_LOG_TRIES : 0 };
        if (known?.log) reconcile(read, null)(known);
        else state.logs[key] = read;
      });
    } catch (error) {
      setPicked(tabId, id, state => {
        const known = state.logs[key];
        const left = running ? FINISHED_LOG_TRIES : Math.max(0, (known?.left ?? 0) - 1);
        state.logs[key] = { log: known?.log ?? null, error: errorMessage(error), left };
      });
    }
  }

  async function act(tabId: string, label: string, work: (repository: string, run: WorkflowRun) => Promise<unknown>): Promise<boolean> {
    const current = tab(tabId);
    const run = current?.detail?.run;
    const repository = current?.repositoryId;
    if (!current || !run || !repository || current.busy) return false;
    setTab(tabId, state => {
      state.busy = label;
    });
    try {
      await work(repository, run);
      return true;
    } catch (error) {
      pushError(error);
      return false;
    } finally {
      setTab(tabId, state => {
        state.busy = null;
      });
      await loadDetail(tabId);
      void loadRuns(tabId);
    }
  }

  function rerun(tabId: string, rerun: Rerun) {
    void act(tabId, "Running again", repository => safeInvoke("forge_rerun", { repository, rerun }));
  }

  async function cancel(tabId: string) {
    const run = tab(tabId)?.detail?.run;
    if (!run) return;
    const sure = await usePromptState.confirm({ title: `Cancel ${run.workflow} #${run.number}?`, message: "Jobs that are running stop where they are.", confirmLabel: "Cancel run", danger: true });
    if (sure) void act(tabId, "Cancelling", (repository, current) => safeInvoke("forge_cancel_run", { repository, id: current.id }));
  }

  async function saveArtifact(tabId: string, artifact: Artifact) {
    const repository = tab(tabId)?.repositoryId;
    if (!repository) return;
    const to = await save({ title: `Save ${artifact.name}`, defaultPath: `${artifact.name}.zip`, filters: [{ name: "Zip", extensions: ["zip"] }] });
    if (!to) return;
    try {
      await safeInvoke("forge_save_artifact", { repository, id: artifact.id, to });
      pushToast(`Saved ${artifact.name}`, "success");
    } catch (error) {
      pushError(error);
    }
  }

  function openStart(tabId: string) {
    setStartFor(tabId);
  }

  function closeStart() {
    setStartFor(null);
  }

  async function start(tabId: string, workflow: number, reference: string, inputs: Record<string, string>): Promise<boolean> {
    const repository = tab(tabId)?.repositoryId;
    if (!repository) return false;
    try {
      await safeInvoke("forge_start_workflow", { repository, workflow, reference, inputs });
    } catch (error) {
      pushError(error);
      return false;
    }
    const known = new Set(tab(tabId)?.runs?.map(run => run.id));
    for (let tries = 0; tries < STARTED_TRIES; tries++) {
      await new Promise(done => setTimeout(done, STARTED_EVERY_MS));
      await loadRuns(tabId);
      if (tab(tabId)?.runs?.some(run => !known.has(run.id))) break;
    }
    return true;
  }

  return {
    tab, available, ensure, loadRuns, setFilter, pick, loadDetail, showJob, loadLog, rerun, cancel, saveArtifact,
    startFor, openStart, closeStart, start,
  };
}

const useRunState = createRoot(useRunStateInner);
export default useRunState;
