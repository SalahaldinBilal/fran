import styles from "./Runs.module.scss";
import gitStyles from "./Git.module.scss";
import requestStyles from "./Requests.module.scss";
import { Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { Check, ChevronDown, CircleAlert, Copy, ExternalLink, Play, RefreshCw } from "@core/icons";
import useGitState from "@core/states/gitState";
import useRunState, { isGoing } from "@core/states/runState";
import useContextMenuState from "@core/states/contextMenuState";
import useChangeRequestState from "@core/states/changeRequestState";
import { forgeModule } from "@core/forges";
import { copyText } from "@core/helpers/clipboard";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { formatAgo } from "@core/helpers";
import { RunState } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import Select from "@core/components/Select/Select";
import Spinner from "@core/components/Spinner/Spinner";
import SegmentedControl from "@core/components/SegmentedControl/SegmentedControl";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { CheckIcon, took } from "./requestParts";
import { openMenuBelow } from "./RepoPicker";

const ROW_HEIGHT = 58;
const LOAD_AHEAD = 10;
const TICK_MS = 30_000;
const LIST_REFRESH_MS = 15_000;

const STATES = [
  { value: "all" as const, label: "All" },
  { value: "running" as const, label: "Running" },
  { value: "failed" as const, label: "Failed" },
];

export const EVENT_NAMES: Record<string, string> = {
  push: "push",
  pull_request: "pull request",
  pull_request_target: "pull request",
  workflow_dispatch: "manual",
  schedule: "schedule",
  release: "release",
  workflow_run: "after a workflow",
  merge_group: "merge queue",
};

export function eventName(event: string): string {
  return EVENT_NAMES[event] ?? event.replaceAll("_", " ");
}

// The repository's workflow runs, newest first, with what narrows them on top.
function RunList(props: { tabId: string }) {
  const git = useGitState;
  const runs = useRunState;
  const state = createMemo(() => runs.tab(props.tabId));
  const rows = createMemo(() => state()?.runs ?? []);
  const count = createMemo(() => rows().length);
  const branch = createMemo(() => git.tab(props.tabId)?.status?.branch.name ?? null);
  const shown = createMemo(() => git.tab(props.tabId)?.view === "runs");
  const forgeLabel = createMemo(() => {
    const info = useChangeRequestState.tab(props.tabId)?.info;
    return info ? forgeModule(info.kind).label : "";
  });
  const workflowItems = createMemo(() => [
    { value: null as number | null, label: "All workflows" },
    ...(state()?.workflows ?? []).map(workflow => ({ value: workflow.id as number | null, label: workflow.name })),
  ]);
  const branchLabel = createMemo(() => (state()?.filter.branch ? state()!.filter.branch! : "All branches"));
  const eventLabel = createMemo(() => (state()?.filter.event ? eventName(state()!.filter.event!) : "Any event"));
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  // Runs that are going are asked about again while the list shows.
  const refresher = setInterval(() => {
    if (shown() && document.visibilityState === "visible" && !state()?.loading && rows().some(run => isGoing(run.status))) void runs.loadRuns(props.tabId);
  }, LIST_REFRESH_MS);
  onCleanup(() => {
    clearInterval(ticker);
    clearInterval(refresher);
  });

  createEffect(() => (shown() ? git.placeOf(props.tabId) ?? "" : null), place => {
    if (place !== null) queueMicrotask(() => runs.ensure(props.tabId));
  });

  function pickBranch(event: MouseEvent) {
    const current = branch();
    const chosen = state()?.filter.branch ?? null;
    openMenuBelow(event.currentTarget as HTMLElement, [
      ...(current ? [{ label: current, icon: chosen === current ? Check : undefined, onSelect: () => runs.setFilter(props.tabId, { branch: current }) }] : []),
      { label: "All branches", icon: chosen === null ? Check : undefined, onSelect: () => runs.setFilter(props.tabId, { branch: null }) },
    ]);
  }

  function pickEvent(event: MouseEvent) {
    const chosen = state()?.filter.event ?? null;
    const events = [null, "push", "pull_request", "workflow_dispatch", "schedule", "release"];
    openMenuBelow(event.currentTarget as HTMLElement, events.map(value => ({
      label: value ? eventName(value) : "Any event",
      icon: chosen === value ? Check : undefined,
      onSelect: () => runs.setFilter(props.tabId, { event: value }),
    })));
  }

  function setState(value: "all" | RunState) {
    runs.setFilter(props.tabId, { state: value === "all" ? null : value });
  }

  return (
    <div class={gitStyles.Changes}>
      <div class={styles.FilterRow}>
        <Select
          class={styles.WorkflowPick}
          size="sm"
          value={state()?.filter.workflow ?? null}
          items={workflowItems()}
          onChange={workflow => runs.setFilter(props.tabId, { workflow })}
        />
        <Button icon size="sm" tooltip="Run a workflow" onClick={() => runs.openStart(props.tabId)}>
          <Play size={14} />
        </Button>
        <Button icon size="sm" tooltip="Look again" disabled={state()?.loading} onClick={() => void runs.loadRuns(props.tabId)}>
          <span class={[gitStyles.RefreshIcon, { [gitStyles.Spinning]: state()?.loading ?? false }]}>
            <RefreshCw size={13} />
          </span>
        </Button>
      </div>
      <div class={styles.StateBar}>
        <SegmentedControl value={state()?.filter.state ?? "all"} options={STATES} onChange={setState} fill />
      </div>
      <div class={styles.Chips}>
        <button type="button" class={[styles.Chip, { [styles.Set]: Boolean(state()?.filter.branch) }]} onClick={pickBranch}>
          <span>{branchLabel()}</span>
          <ChevronDown size={12} />
        </button>
        <button type="button" class={[styles.Chip, { [styles.Set]: Boolean(state()?.filter.event) }]} onClick={pickEvent}>
          <span>{eventLabel()}</span>
          <ChevronDown size={12} />
        </button>
      </div>
      <Switch>
        <Match when={state()?.error && count() === 0 ? state()!.error : null}>
          {message => (
            <div class={gitStyles.Center}>
              <span class={requestStyles.ListProblem}>
                <CircleAlert size={15} />
                {message()}
                <Button size="sm" variant="subtle" onClick={() => void runs.loadRuns(props.tabId)}>Try again</Button>
              </span>
            </div>
          )}
        </Match>
        <Match when={state()?.runs === null || !state()}>
          <div class={gitStyles.Center}>
            <Spinner size={16} />
          </div>
        </Match>
        <Match when={count() === 0}>
          <div class={gitStyles.Center}>
            <span class={gitStyles.Hint}>No runs{state()?.filter.branch ? ` on ${state()!.filter.branch}` : ""}</span>
          </div>
        </Match>
        <Match when={true}>
          <VirtualList count={count()} rowHeight={ROW_HEIGHT} class={gitStyles.List} label="Workflow runs" floating>
            {index => {
              const row = createMemo(() => rows()[index()]);
              createEffect(() => index() >= count() - LOAD_AHEAD, near => {
                if (near) queueMicrotask(() => void runs.loadRuns(props.tabId, true));
              });
              const title = createMemo(() => row()?.title ?? "");
              const meta = createMemo(() => {
                const current = row();
                if (!current) return "";
                const parts = [`${current.workflow} #${current.number}`, current.branch, current.createdAt ? formatAgo(current.createdAt, now()) : null];
                return parts.filter(Boolean).join(" · ");
              });
              const duration = createMemo(() => {
                const current = row();
                return current ? took(current.startedAt ?? current.createdAt, isGoing(current.status) ? null : current.updatedAt, now()) : "";
              });
              return (
                <Show when={row()}>
                  {current => (
                    <div
                      class={[gitStyles.CommitRow, styles.RunRow, { [gitStyles.Selected]: current().id === state()?.picked }]}
                      onMouseDown={event => {
                        if (event.button === 0) void runs.pick(props.tabId, current().id);
                      }}
                      onContextMenu={event => useContextMenuState.openContextMenu(event, [
                        { label: `View on ${forgeLabel()}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: current().webUrl }) },
                        { label: "Copy link", icon: Copy, onSelect: () => void copyText(current().webUrl) },
                      ])}
                    >
                      <CheckIcon status={current().status} />
                      <span class={gitStyles.CommitText}>
                        <span ref={fullTextTooltip(title)} class={gitStyles.CommitSubject}>{title()}</span>
                        <span class={styles.Meta}>{meta()}</span>
                      </span>
                      <span class={styles.RunEnd}>
                        <span>{duration()}</span>
                        <span class={styles.Event}>{eventName(current().event)}</span>
                      </span>
                    </div>
                  )}
                </Show>
              );
            }}
          </VirtualList>
        </Match>
      </Switch>
    </div>
  );
}

export default RunList;
