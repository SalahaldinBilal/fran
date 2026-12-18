import styles from "./Requests.module.scss";
import { For, Match, Show, Switch, createMemo } from "solid-js";
import { CircleCheck, CircleDashed, CircleX, GitMerge, GitPullRequest, GitPullRequestClosed, GitPullRequestDraft, LoaderCircle } from "@core/icons";
import { ChangeState, CheckStatus, ChecksState, ForgeLabel, ReviewState } from "@core/types";
import { tooltip } from "@core/components/Tooltip/Tooltip";

export const STATE_NAMES: Record<ChangeState, string> = { open: "Open", draft: "Draft", closed: "Closed", merged: "Merged" };

export const STATUS_TEXT: Record<CheckStatus, string> = {
  queued: "Queued",
  running: "Running",
  passed: "Passed",
  failed: "Failed",
  cancelled: "Cancelled",
  skipped: "Skipped",
  neutral: "Neutral",
  waiting: "Waiting",
};

// How long from `start` to `end` (or now), like "3m 12s". Empty without a start.
export function took(start: number | null, end: number | null, now = Date.now()): string {
  if (!start) return "";
  const seconds = Math.max(0, Math.round(((end ?? now) - start) / 1000));
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
  return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`;
}

export function StateIcon(props: { state: ChangeState, size?: number }) {
  const size = createMemo(() => props.size ?? 16);
  return (
    <span class={[styles.StateIcon, styles[props.state]]} ref={tooltip(() => STATE_NAMES[props.state])}>
      <Switch>
        <Match when={props.state === "open"}><GitPullRequest size={size()} /></Match>
        <Match when={props.state === "draft"}><GitPullRequestDraft size={size()} /></Match>
        <Match when={props.state === "closed"}><GitPullRequestClosed size={size()} /></Match>
        <Match when={props.state === "merged"}><GitMerge size={size()} /></Match>
      </Switch>
    </span>
  );
}

export function StatePill(props: { state: ChangeState }) {
  return (
    <span class={[styles.StatePill, styles[props.state]]}>
      <StateIcon state={props.state} size={13} />
      {STATE_NAMES[props.state]}
    </span>
  );
}

const CHECKS_TIPS: Record<ChecksState, string> = { passed: "Checks passed", failed: "Checks failed", pending: "Checks running" };

// `named` writes out what's in the tooltip otherwise.
export function ChecksMark(props: { checks: ChecksState, named?: boolean }) {
  return (
    <span class={[styles.ChecksMark, styles[props.checks]]} ref={tooltip(() => (props.named ? undefined : CHECKS_TIPS[props.checks]))}>
      <Switch>
        <Match when={props.checks === "passed"}><CircleCheck size={14} /></Match>
        <Match when={props.checks === "failed"}><CircleX size={14} /></Match>
        <Match when={props.checks === "pending"}><CircleDashed size={14} /></Match>
      </Switch>
      <Show when={props.named}>{CHECKS_TIPS[props.checks]}</Show>
    </span>
  );
}

const REVIEW_NAMES: Record<ReviewState, string> = { approved: "Approved", changesRequested: "Changes asked for", required: "Review needed" };

export function ReviewTag(props: { review: ReviewState }) {
  return <span class={[styles.ReviewTag, styles[props.review]]}>{REVIEW_NAMES[props.review]}</span>;
}

export function reviewName(review: ReviewState): string {
  return REVIEW_NAMES[review];
}

export function CheckIcon(props: { status: CheckStatus }) {
  return (
    <span class={[styles.CheckIcon, styles[props.status] ?? ""]}>
      <Switch fallback={<CircleDashed size={15} />}>
        <Match when={props.status === "passed"}><CircleCheck size={15} /></Match>
        <Match when={props.status === "failed"}><CircleX size={15} /></Match>
        <Match when={props.status === "running"}><span class={styles.Spinning}><LoaderCircle size={15} /></span></Match>
      </Switch>
    </span>
  );
}

// A label in its own color, with text dark or light enough to read on it.
export function LabelChip(props: { label: ForgeLabel }) {
  const valid = createMemo(() => /^[0-9a-f]{6}$/i.test(props.label.color));
  // The label's own color comes from the forge.
  const color = createMemo(() => (valid() ? `#${props.label.color}` : "var(--surface-active)"));
  const dark = createMemo(() => {
    if (!valid()) return false;
    const value = parseInt(props.label.color, 16);
    const light = (0.299 * ((value >> 16) & 255) + 0.587 * ((value >> 8) & 255) + 0.114 * (value & 255)) / 255;
    return light > 0.6;
  });
  return (
    <span class={[styles.LabelChip, { [styles.DarkText]: dark() }]} style={{ "background-color": color() }}>
      {props.label.name}
    </span>
  );
}

export function Labels(props: { labels: ForgeLabel[] }) {
  return (
    <Show when={props.labels.length > 0}>
      <span class={styles.Labels}>
        <For each={props.labels}>{label => <LabelChip label={label} />}</For>
      </span>
    </Show>
  );
}
