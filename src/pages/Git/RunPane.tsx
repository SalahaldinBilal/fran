import styles from "./Runs.module.scss";
import gitStyles from "./Git.module.scss";
import requestStyles from "./Requests.module.scss";
import { For, Match, Show, Switch, createMemo, createSignal, onCleanup } from "solid-js";
import { CircleAlert, CircleStop, Copy, Ellipsis, ExternalLink, FileCode, Package, RotateCw, Save, Workflow } from "@core/icons";
import useGitState from "@core/states/gitState";
import useRunState, { isGoing } from "@core/states/runState";
import useChangeRequestState from "@core/states/changeRequestState";
import { forgeModule } from "@core/forges";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo, formatBytes, plural } from "@core/helpers";
import { MenuItem } from "@core/states/contextMenuState";
import { Artifact } from "@core/types";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { CheckIcon, STATUS_TEXT, took } from "./requestParts";
import { openMenuBelow } from "./RepoPicker";
import { eventName } from "./RunList";
import RunGraph from "./RunGraph";
import RunJob from "./RunJob";

const DETAIL_REFRESH_MS = 5000;
const TICK_MS = 1000;
const DAY_MS = 24 * 60 * 60 * 1000;

// The run picked in the side column: its summary with the jobs as a graph, or one of its jobs.
function RunPane(props: { tabId: string }) {
  const git = useGitState;
  const runs = useRunState;
  const state = createMemo(() => runs.tab(props.tabId));
  const detail = createMemo(() => state()?.detail ?? null);
  const run = createMemo(() => detail()?.run ?? state()?.runs?.find(item => item.id === state()?.picked) ?? null);
  const job = createMemo(() => detail()?.jobs.find(item => item.id === state()?.job) ?? null);
  const going = createMemo(() => (run() ? isGoing(run()!.status) : false));
  const failedJobs = createMemo(() => detail()?.jobs.some(item => item.status === "failed" || item.status === "cancelled") ?? false);
  const info = createMemo(() => useChangeRequestState.tab(props.tabId)?.info ?? null);
  const forgeLabel = createMemo(() => (info() ? forgeModule(info()!.kind).label : ""));
  const fileName = createMemo(() => run()?.path.split("/").pop() ?? "");
  const shown = createMemo(() => git.tab(props.tabId)?.view === "runs");
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  // A run that's going is read again while it shows.
  const refresher = setInterval(() => {
    if (shown() && going() && document.visibilityState === "visible" && !state()?.busy) void runs.loadDetail(props.tabId);
  }, DETAIL_REFRESH_MS);
  onCleanup(() => {
    clearInterval(ticker);
    clearInterval(refresher);
  });
  const length = createMemo(() => {
    const current = run();
    return current ? took(current.startedAt ?? current.createdAt, going() ? null : current.updatedAt, now()) : "";
  });
  const started = createMemo(() => {
    const current = run();
    return current?.createdAt ? `Started by ${eventName(current.event)} ${formatAgo(current.createdAt, now())}` : "";
  });

  function kept(artifact: Artifact): string {
    if (artifact.expired) return "expired";
    if (!artifact.expiresAt) return "kept";
    return `${plural(Math.max(0, Math.ceil((artifact.expiresAt - now()) / DAY_MS)), "day")} left`;
  }

  function showWorkflow() {
    const current = run();
    if (!current) return;
    void runs.pick(props.tabId, null);
    runs.setFilter(props.tabId, { workflow: current.workflowId });
  }

  function showCommit() {
    const current = run();
    if (!current) return;
    git.showCommit(props.tabId, { id: current.commit, parents: [], author: current.actor?.login ?? "", email: "", coAuthors: [], authoredAt: (current.createdAt ?? 0) / 1000, subject: current.title });
  }

  function openFile() {
    const current = run();
    const where = info();
    if (current && where) void safeInvoke("open_link", { url: forgeModule(where.kind).fileUrl(where.host, where.owner, where.name, current.commit, current.path) });
  }

  function openMore(event: MouseEvent) {
    const current = run();
    if (!current) return;
    const busy = Boolean(state()?.busy);
    const items: MenuItem[] = [
      { label: "Run failed jobs again", icon: RotateCw, disabled: busy || going() || !failedJobs(), onSelect: () => runs.rerun(props.tabId, { kind: "failedJobs", id: current.id }) },
      { label: "Run all jobs again", icon: RotateCw, disabled: busy || going(), onSelect: () => runs.rerun(props.tabId, { kind: "run", id: current.id }) },
      { separator: true },
      { label: `View on ${forgeLabel()}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: current.webUrl }) },
      { label: "Copy link", icon: Copy, onSelect: () => void copyText(current.webUrl) },
      { label: "Workflow file", icon: FileCode, onSelect: openFile },
    ];
    if (going()) items.push({ separator: true }, { label: "Cancel run", icon: CircleStop, danger: true, disabled: busy, onSelect: () => void runs.cancel(props.tabId) });
    openMenuBelow(event.currentTarget as HTMLElement, items);
  }

  return (
    <Switch>
      <Match when={!run()}>
        <div class={gitStyles.Center}>
          <span class={gitStyles.Hint}>Pick a run to see its jobs</span>
        </div>
      </Match>
      <Match when={run()}>
        {current => (
          <div class={styles.Pane}>
            <div class={styles.RunHead}>
              <div class={styles.RunHeadText}>
                <button type="button" class={styles.WorkflowName} onClick={showWorkflow}>
                  <Workflow size={12} />
                  {current().workflow}
                </button>
                <span class={styles.RunName}>
                  <CheckIcon status={current().status} />
                  <span ref={fullTextTooltip(() => current().title)} class={styles.RunTitle}>{current().title}</span>
                  <span class={styles.Number}>#{current().number}</span>
                </span>
              </div>
              <Switch>
                <Match when={going()}>
                  <Button size="sm" disabled={Boolean(state()?.busy)} onClick={() => void runs.cancel(props.tabId)}>
                    <CircleStop size={13} />
                    Cancel run
                  </Button>
                </Match>
                <Match when={failedJobs()}>
                  <Button size="sm" disabled={Boolean(state()?.busy)} onClick={() => runs.rerun(props.tabId, { kind: "failedJobs", id: current().id })}>
                    <RotateCw size={13} />
                    Run failed jobs again
                  </Button>
                </Match>
                <Match when={true}>
                  <Button size="sm" disabled={Boolean(state()?.busy)} onClick={() => runs.rerun(props.tabId, { kind: "run", id: current().id })}>
                    <RotateCw size={13} />
                    Run all jobs again
                  </Button>
                </Match>
              </Switch>
              <Button icon size="sm" tooltip="More" onClick={openMore}>
                <Ellipsis size={15} />
              </Button>
            </div>
            <Switch>
              <Match when={job()}>
                {picked => <RunJob tabId={props.tabId} job={picked()} forgeLabel={forgeLabel()} />}
              </Match>
              <Match when={!detail() && state()?.detailError}>
                {message => (
                  <div class={gitStyles.Center}>
                    <span class={requestStyles.ListProblem}>
                      <CircleAlert size={15} />
                      {message()}
                      <Button size="sm" variant="subtle" onClick={() => void runs.loadDetail(props.tabId)}>Try again</Button>
                    </span>
                  </div>
                )}
              </Match>
              <Match when={!detail()}>
                <div class={gitStyles.Center}><Spinner size={16} /></div>
              </Match>
              <Match when={detail()}>
                {loaded => (
                  <div class={styles.Content}>
                    <div class={styles.Card}>
                      <div class={styles.Facts}>
                        <div class={styles.Fact}>
                          <span class={styles.FactLabel}>{started()}</span>
                          <span class={styles.FactValue}>
                            {current().actor?.login ?? "Someone"}
                            <button type="button" class={styles.Sha} onClick={showCommit}>{current().commit.slice(0, 7)}</button>
                            <Show when={current().branch}>{branch => <span class={styles.Branch}>{branch()}</span>}</Show>
                          </span>
                        </div>
                        <div class={styles.Fact}>
                          <span class={styles.FactLabel}>Status</span>
                          <span class={styles.FactValue}>{STATUS_TEXT[current().status]}</span>
                        </div>
                        <div class={styles.Fact}>
                          <span class={styles.FactLabel}>{going() ? "Running for" : "Took"}</span>
                          <span class={styles.FactValue}>{length() || "-"}</span>
                        </div>
                        <Show when={current().attempt > 1}>
                          <div class={styles.Fact}>
                            <span class={styles.FactLabel}>Attempt</span>
                            <span class={styles.FactValue}>{current().attempt}</span>
                          </div>
                        </Show>
                        <div class={styles.Fact}>
                          <span class={styles.FactLabel}>Artifacts</span>
                          <span class={styles.FactValue}>{loaded().artifacts.length}</span>
                        </div>
                      </div>
                    </div>

                    <div class={styles.Card}>
                      <div class={styles.CardHead}>
                        <span class={styles.CardTitle}>{fileName()}</span>
                        <span class={styles.CardSub}>on: {current().event}</span>
                        <Show when={state()?.fileError}>
                          {message => <span class={styles.CardSub}>· the file couldn't be read, so jobs aren't connected: {message()}</span>}
                        </Show>
                      </div>
                      {/* Without the file every job would sit in one column, so it waits for it. */}
                      <Show when={state()?.file || state()?.fileError} fallback={<div class={styles.GraphWaiting}><Spinner size={16} /></div>}>
                        <RunGraph jobs={loaded().jobs} file={state()?.file ?? null} now={now()} onPick={id => runs.showJob(props.tabId, id)} />
                      </Show>
                    </div>

                    <Show when={loaded().artifacts.length > 0}>
                      <div class={styles.Card}>
                        <div class={styles.CardHead}>
                          <span class={styles.CardTitle}>Artifacts</span>
                          <span class={styles.CardSub}>{plural(loaded().artifacts.length, "file")}</span>
                        </div>
                        <For each={loaded().artifacts}>
                          {artifact => (
                            <div class={[styles.ArtifactRow, { [styles.Expired]: artifact.expired }]}>
                              <span class={styles.ArtifactIcon}><Package size={15} /></span>
                              <span class={styles.ArtifactText}>
                                <span class={styles.ArtifactName}>{artifact.name}</span>
                                <span class={styles.Meta}>
                                  {formatBytes(artifact.size)} · {kept(artifact)}
                                </span>
                              </span>
                              <Show when={!artifact.expired}>
                                <Button size="sm" variant="subtle" onClick={() => void runs.saveArtifact(props.tabId, artifact)}>
                                  <Save size={13} />
                                  Save
                                </Button>
                              </Show>
                            </div>
                          )}
                        </For>
                      </div>
                    </Show>
                  </div>
                )}
              </Match>
            </Switch>
          </div>
        )}
      </Match>
    </Switch>
  );
}

export default RunPane;
