import styles from "./Runs.module.scss";
import { For, Show, createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { JSX } from "@solidjs/web";
import { ChevronRight, CircleAlert, Copy, ExternalLink, RotateCw, Search, SlidersHorizontal, Check } from "@core/icons";
import Spinner from "@core/components/Spinner/Spinner";
import useRunState, { isGoing, logKey } from "@core/states/runState";
import useToastState from "@core/states/toastState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo } from "@core/helpers";
import { formatTime } from "@core/helpers/dates";
import { LogLine, RunJob as Job, RunStep } from "@core/types";
import Button from "@core/components/Button/Button";
import Input from "@core/components/Input/Input";
import { CheckIcon, STATUS_TEXT, took } from "./requestParts";
import { openMenuBelow } from "./RepoPicker";

// Lines of a step's log shown at first, from its end, since the end is where a step fails.
const LOG_TAIL = 4000;
const STREAM_MS = 5000;
const TICK_MS = 1000;

function marked(text: string, query: string): JSX.Element {
  if (!query) return text;
  const parts: JSX.Element[] = [];
  const lower = text.toLowerCase();
  let at = 0;
  for (let found = lower.indexOf(query, at); found !== -1; found = lower.indexOf(query, at)) {
    parts.push(text.slice(at, found), <mark>{text.slice(found, found + query.length)}</mark>);
    at = found + query.length;
  }
  parts.push(text.slice(at));
  return parts;
}

type Shown = { line: LogLine, number: number, fold: number | null };

// The lines a step's log shows: `##[endgroup]` lines left out, and each line inside a group knows its group's line.
function shownLines(lines: LogLine[], from: number): Shown[] {
  const shown: Shown[] = [];
  let group: number | null = null;
  lines.forEach((line, at) => {
    if (line.kind === "endGroup") {
      group = null;
      return;
    }
    if (at >= from) shown.push({ line, number: at + 1, fold: line.kind === "group" ? null : group });
    if (line.kind === "group") group = at + 1;
  });
  return shown;
}

function StepLogView(props: { tabId: string, job: Job, step: RunStep, query: string, times: boolean, wrap: boolean }) {
  const runs = useRunState;
  const loaded = createMemo(() => runs.tab(props.tabId)?.logs[logKey(props.job.id, props.step.number)] ?? null);
  const lines = createMemo(() => loaded()?.log?.lines ?? []);
  const [whole, setWhole] = createSignal(false);
  const [openFolds, setOpenFolds] = createSignal<Record<number, boolean>>({});
  const [following, setFollowing] = createSignal(true);
  const live = createMemo(() => props.step.status === "running");
  const from = createMemo(() => (whole() || lines().length <= LOG_TAIL ? 0 : lines().length - LOG_TAIL));
  const rows = createMemo(() => shownLines(lines(), from()));
  const query = createMemo(() => props.query.trim().toLowerCase());
  const skipped = createMemo(() => props.step.status === "skipped");
  // GitHub has no log for a running step until it's done or has printed a lot, so that isn't a failure.
  const later = createMemo(() => Boolean(loaded()?.error) && live());
  const failed = createMemo(() => Boolean(loaded()?.error) && !live() && loaded()?.left === 0);
  const waitingText = createMemo(() => {
    if (later()) return "The log shows when this step is done, or sooner if it's long.";
    return (failed() && loaded()?.error) || "Reading the log";
  });
  // Lines inside a closed group are left out, unless the search finds them.
  const visible = createMemo(() => rows().filter(row => row.fold === null || openFolds()[row.fold] || (query() && row.line.text.toLowerCase().includes(query()))));
  let box: HTMLDivElement | undefined;

  createEffect(() => (live() && following() ? lines().length : null), grown => {
    if (grown !== null && box) queueMicrotask(() => box?.scrollTo({ top: box.scrollHeight }));
  });

  function toggleFold(number: number) {
    setOpenFolds({ ...openFolds(), [number]: !openFolds()[number] });
  }

  function onScroll() {
    if (box) setFollowing(box.scrollTop + box.clientHeight >= box.scrollHeight - 8);
  }

  return (
    <Show
      when={loaded()?.log}
      fallback={
        <Show when={!skipped()} fallback={<div class={styles.Note}>This step didn't run.</div>}>
          <div class={[styles.LogWaiting, { [styles.Failed]: failed() }]}>
            <Show when={failed()} fallback={<Show when={!later()}><Spinner size={14} /></Show>}>
              <CircleAlert size={14} />
            </Show>
            <span>{waitingText()}</span>
            <Show when={failed()}>
              <Button size="sm" variant="subtle" onClick={() => void useRunState.loadLog(props.tabId, props.job.id, props.step.number)}>Try again</Button>
            </Show>
          </div>
        </Show>
      }
    >
      <div ref={box} class={[styles.StepLog, { [styles.Wrap]: props.wrap }]} onScroll={onScroll}>
        <Show when={from() > 0}>
          <div class={styles.Note}>
            <Button size="sm" variant="subtle" onClick={() => setWhole(true)}>Show all {lines().length.toLocaleString()} lines</Button>
          </div>
        </Show>
        <Show when={loaded()?.log?.cut}>
          <div class={styles.Note}>The start of this log is left out, it's too long.</div>
        </Show>
        <For each={visible()} keyed={row => row.number}>
          {row => (
            <div
              class={[styles.Line, styles[row().line.kind], { [styles.Fold]: row().line.kind === "group" }]}
              onClick={() => row().line.kind === "group" && toggleFold(row().number)}
            >
              <span class={styles.Ln}>{row().number}</span>
              <Show when={props.times && row().line.at}>
                {at => <span class={styles.Stamp}>{formatTime(at())}</span>}
              </Show>
              <span>
                <Show when={row().line.kind === "group"}>
                  <span class={[styles.Arrow, { [styles.Open]: openFolds()[row().number] ?? false }]}><ChevronRight size={12} /></span>
                </Show>
                {marked(row().line.text, query())}
              </span>
            </div>
          )}
        </For>
        <Show when={live() && !following()}>
          <div class={styles.Follow}>
            <button type="button" onClick={() => box?.scrollTo({ top: box.scrollHeight })}>Jump to the end</button>
          </div>
        </Show>
      </div>
    </Show>
  );
}

// One job of a run: its steps, each opening to its own log. A failed job opens at the step that failed, and a running
// step's log grows while the runner prints.
function RunJob(props: { tabId: string, job: Job, forgeLabel: string }) {
  const runs = useRunState;
  const [open, setOpen] = createSignal<Record<number, boolean>>({});
  const [text, setText] = createSignal("");
  const [times, setTimes] = createSignal(false);
  const [wrap, setWrap] = createSignal(false);
  const [now, setNow] = createSignal(Date.now());
  const query = createMemo(() => text().trim().toLowerCase());
  const logs = createMemo(() => runs.tab(props.tabId)?.logs ?? {});
  const going = createMemo(() => isGoing(props.job.status));
  const hits = createMemo(() => {
    if (!query()) return null;
    let found = 0;
    for (const step of props.job.steps) {
      for (const line of logs()[logKey(props.job.id, step.number)]?.log?.lines ?? []) if (line.text.toLowerCase().includes(query())) found++;
    }
    return found;
  });
  const sub = createMemo(() => {
    const job = props.job;
    const when = job.startedAt ? formatAgo(job.startedAt, now()) : null;
    const length = took(job.startedAt, going() ? null : job.finishedAt, now());
    const parts = [going() ? `${STATUS_TEXT[job.status]}${length ? ` for ${length}` : ""}` : `${STATUS_TEXT[job.status]}${when ? ` ${when}` : ""}${length ? ` after ${length}` : ""}`, job.runner];
    return parts.filter(Boolean).join(" · ");
  });
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  // The running step's log is read again while it's open and the window shows, and once it's done until all of it is here.
  const streamer = setInterval(() => {
    if (document.visibilityState !== "visible") return;
    for (const step of props.job.steps) {
      if (open()[step.number] && (step.status === "running" || unfinished(step))) read(step);
    }
  }, STREAM_MS);
  onCleanup(() => {
    clearInterval(ticker);
    clearInterval(streamer);
  });

  function waiting(step: RunStep): boolean {
    return step.status === "queued" || step.status === "waiting";
  }

  function readable(step: RunStep): boolean {
    return !waiting(step) && step.status !== "skipped";
  }

  function read(step: RunStep) {
    void runs.loadLog(props.tabId, props.job.id, step.number, step.status === "running");
  }

  // Done, but its log was only read while it ran.
  function unfinished(step: RunStep): boolean {
    return step.status !== "running" && (logs()[logKey(props.job.id, step.number)]?.left ?? 0) > 0;
  }

  function load(step: RunStep) {
    const loaded = logs()[logKey(props.job.id, step.number)];
    if (readable(step) && (!loaded || unfinished(step) || (!loaded.log && step.status !== "running"))) read(step);
  }

  // A job opens at its failed steps, or the one running.
  createEffect(() => props.job.id, () => untrack(() => {
    const opened: Record<number, boolean> = {};
    for (const step of props.job.steps) if (step.status === "failed" || step.status === "running") opened[step.number] = true;
    setOpen(opened);
    setText("");
    for (const step of props.job.steps) if (opened[step.number]) load(step);
  }));

  // A step that starts running while shown opens by itself.
  createEffect(() => props.job.steps.find(step => step.status === "running")?.number ?? null, running => untrack(() => {
    if (running === null || open()[running]) return;
    setOpen({ ...open(), [running]: true });
    const step = props.job.steps.find(item => item.number === running);
    if (step) load(step);
  }));

  // Searching reads every step's log and opens the steps it finds something in.
  createEffect(query, wanted => untrack(() => {
    if (!wanted) return;
    for (const step of props.job.steps) load(step);
  }));
  createEffect(() => (query() ? props.job.steps.filter(step => logs()[logKey(props.job.id, step.number)]?.log?.lines.some(line => line.text.toLowerCase().includes(query()))).map(step => step.number) : []), found => untrack(() => {
    if (found.length === 0) return;
    const next = { ...open() };
    for (const number of found) next[number] = true;
    setOpen(next);
  }));

  function toggle(step: RunStep) {
    const opening = !open()[step.number];
    setOpen({ ...open(), [step.number]: opening });
    if (opening) load(step);
  }

  async function copyLog() {
    try {
      copyText(await safeInvoke("forge_check_log", { repository: runs.tab(props.tabId)?.repositoryId ?? "", job: props.job.id }));
    } catch (error) {
      useToastState.pushError(error);
    }
  }

  function openOptions(event: MouseEvent) {
    openMenuBelow(event.currentTarget as HTMLElement, [
      { label: "Show times", icon: times() ? Check : undefined, onSelect: () => setTimes(!times()) },
      { label: "Wrap long lines", icon: wrap() ? Check : undefined, onSelect: () => setWrap(!wrap()) },
      { label: "Copy the log", icon: Copy, disabled: going(), onSelect: () => void copyLog() },
      { label: `Open on ${props.forgeLabel}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: props.job.webUrl }) },
    ]);
  }

  return (
    <div class={styles.Pane}>
      <div class={styles.JobHead}>
        <span class={styles.JobHeadText}>
          <span class={styles.JobTitle}>{props.job.name}</span>
          <span class={styles.Meta}>{sub()}</span>
        </span>
        <Show when={hits() !== null}>
          <span class={styles.Hits}>{hits() === 1 ? "1 line" : `${hits()!.toLocaleString()} lines`}</span>
        </Show>
        <Input class={styles.JobSearch} value={text()} onValue={setText} placeholder="Search the log" clearable before={<Search size={13} />} />
        <Show when={!going()}>
          <Button icon size="sm" tooltip="Run this job again" disabled={runs.tab(props.tabId)?.busy !== null} onClick={() => runs.rerun(props.tabId, { kind: "job", id: props.job.id })}>
            <RotateCw size={14} />
          </Button>
        </Show>
        <Button icon size="sm" tooltip="Log options" onClick={openOptions}>
          <SlidersHorizontal size={14} />
        </Button>
      </div>
      <div class={styles.Steps}>
        <For each={props.job.steps}>
          {step => (
            <div>
              <button
                type="button"
                class={[styles.StepRow, { [styles.Open]: open()[step.number] ?? false, [styles.Failed]: step.status === "failed" }]}
                disabled={waiting(step)}
                onClick={() => toggle(step)}
              >
                <span class={[styles.Chevron, { [styles.Open]: open()[step.number] ?? false, [styles.Hidden]: waiting(step) }]}>
                  <ChevronRight size={13} />
                </span>
                <CheckIcon status={step.status} />
                <span class={styles.StepName}>{step.name}</span>
                <Show when={step.status === "running"}>
                  <span class={styles.Live}>Live</span>
                </Show>
                <span class={styles.StepTime}>{step.status === "skipped" ? "skipped" : took(step.startedAt, step.status === "running" ? null : step.finishedAt, now())}</span>
              </button>
              <Show when={open()[step.number]}>
                <StepLogView tabId={props.tabId} job={props.job} step={step} query={text()} times={times()} wrap={wrap()} />
              </Show>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}

export default RunJob;
