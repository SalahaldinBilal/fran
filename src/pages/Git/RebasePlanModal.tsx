import styles from "./RebasePlanModal.module.scss";
import { For, Show, createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { ChevronDown, ChevronUp, GripVertical } from "@core/icons";
import useGitState from "@core/states/gitState";
import useContextMenuState from "@core/states/contextMenuState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { formatAgo, plural } from "@core/helpers";
import { PlanAction, PlannedCommit } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";

type Row = PlannedCommit & { newMessage: string | null };

const DRAG_THRESHOLD = 4;
const SCROLL_EDGE = 32;
const SCROLL_STEP = 8;

const ACTIONS: { action: PlanAction, label: string, hint: string }[] = [
  { action: "pick", label: "Keep", hint: "Keep it as it is" },
  { action: "reword", label: "Reword", hint: "Give it a new message" },
  { action: "edit", label: "Stop to edit", hint: "Stop after it, to change it" },
  { action: "split", label: "Split", hint: "Stop with its changes out of it, to commit them in pieces" },
  { action: "squash", label: "Squash", hint: "Into the commit below, with both messages" },
  { action: "fixup", label: "Fix up", hint: "Into the commit below, keeping that one's message" },
  { action: "drop", label: "Drop", hint: "Leave it out" },
];

function labelOf(action: PlanAction): string {
  return ACTIONS.find(item => item.action === action)?.label ?? action;
}

function firstLine(text: string): string {
  return text.split("\n")[0];
}

function messageChanged(row: Row): boolean {
  return row.newMessage !== null && row.newMessage.trim() !== row.message.trim();
}

// Git keeps the oldest commits that stay as they were, and makes the rest again.
function rewrittenCount(rows: Row[], loaded: string[]): number {
  const first = rows.findIndex((row, at) => row.commit !== loaded[at] || row.action !== "pick" || messageChanged(row));
  return first < 0 ? 0 : rows.length - first;
}

function arranged(rows: Row[], order: string[] | null): Row[] {
  if (!order || order.length !== rows.length) return rows;
  const byCommit = new Map(rows.map(row => [row.commit, row]));
  const placed = order.map(commit => byCommit.get(commit));
  return placed.every(row => row !== undefined) ? placed as Row[] : rows;
}

function resultOf(rows: Row[]): { subject: string, folded: number, stops: boolean }[] {
  const made: { subject: string, folded: number, stops: boolean }[] = [];
  for (const row of rows) {
    if (row.action === "drop") continue;
    const last = made[made.length - 1];
    if ((row.action === "squash" || row.action === "fixup") && last) {
      last.folded += 1;
      continue;
    }
    made.push({ subject: firstLine(row.newMessage ?? row.message), folded: 0, stops: row.action === "edit" || row.action === "split" });
  }
  return made;
}

// Shown newest first like History. Git gets them oldest first.
function RebasePlanModal() {
  const git = useGitState;
  const target = createMemo(() => git.planFor());
  const [rows, setRows] = createSignal<Row[] | null>(null);
  // The order the commits came in, oldest first.
  const [loaded, setLoaded] = createSignal<string[]>([]);
  const [failed, setFailed] = createSignal<string | null>(null);
  const [running, setRunning] = createSignal(false);
  const shown = createMemo(() => [...(rows() ?? [])].reverse());
  const result = createMemo(() => [...resultOf(rows() ?? [])].reverse());
  const rewritten = createMemo(() => rewrittenCount(rows() ?? [], loaded()));
  const changed = createMemo(() => rewritten() > 0);
  // `target` is where the dragged commit goes, as the row it ends up above in `shown`, or the row count for the end.
  const [drag, setDrag] = createSignal<{ commit: string, target: number | null } | null>(null);
  const rowElements = new Map<string, HTMLElement>();
  let stepsElement: HTMLDivElement | undefined;
  let gesture: { commit: string, pointerId: number, startY: number, y: number, started: boolean } | null = null;
  let scrollFrame = 0;
  const problem = createMemo(() => {
    const first = (rows() ?? []).find(row => row.action !== "drop");
    if (first && (first.action === "squash" || first.action === "fixup")) return "The oldest commit kept can't go into the one below it, which isn't part of the plan.";
    return null;
  });
  const ready = createMemo(() => rows() !== null && changed() && !problem() && !running());

  createEffect(() => {
    const current = target();
    return { current, checkout: current ? git.tab(current.tabId)?.checkout ?? null : null };
  }, ({ current, checkout }) => {
    setRows(null);
    setFailed(null);
    finishDrag(false);
    if (!current || !checkout) return;
    safeInvoke("git_rebase_plan", { checkout, base: current.base }).then(planned => {
      if (git.planFor() !== current) return;
      const fresh: Row[] = planned.map(commit => ({ ...commit, newMessage: null }));
      const preset = current.preset;
      const at = preset ? fresh.findIndex(row => row.commit === preset.commit) : -1;
      if (preset && at >= 0) {
        fresh[at].action = preset.action;
        if (preset.action === "reword") fresh[at].newMessage = fresh[at].message;
      }
      setLoaded(fresh.map(row => row.commit));
      setRows(arranged(fresh, current.order));
    }, error => {
      if (git.planFor() === current) setFailed(errorMessage(error));
    });
  });

  function update(commit: string, change: (row: Row) => Row) {
    setRows(current => current && current.map(row => (row.commit === commit ? change(row) : row)));
  }

  function setAction(commit: string, action: PlanAction) {
    update(commit, row => ({ ...row, action, newMessage: action === "reword" ? row.newMessage ?? row.message : action === "pick" ? row.newMessage : null }));
  }

  function move(commit: string, up: boolean) {
    setRows(current => {
      if (!current) return current;
      const at = current.findIndex(row => row.commit === commit);
      const to = up ? at + 1 : at - 1;
      if (at < 0 || to < 0 || to >= current.length) return current;
      const next = [...current];
      [next[at], next[to]] = [next[to], next[at]];
      return next;
    });
  }

  function moveTo(commit: string, target: number) {
    const order = shown().map(row => row.commit);
    const from = order.indexOf(commit);
    if (from < 0) return;
    order.splice(from, 1);
    order.splice(target > from ? target - 1 : target, 0, commit);
    setRows(current => current && arranged(current, order.reverse()));
  }

  function beginDrag(event: PointerEvent, commit: string) {
    if (event.button !== 0 || running()) return;
    event.preventDefault();
    gesture = { commit, pointerId: event.pointerId, startY: event.clientY, y: event.clientY, started: false };
    window.addEventListener("pointermove", moveDrag);
    window.addEventListener("pointerup", endDrag);
    window.addEventListener("pointercancel", cancelDrag);
    window.addEventListener("keydown", escapeDrag, true);
  }

  function moveDrag(event: PointerEvent) {
    if (!gesture || event.pointerId !== gesture.pointerId) return;
    gesture.y = event.clientY;
    if (!gesture.started) {
      if (Math.abs(gesture.y - gesture.startY) < DRAG_THRESHOLD) return;
      gesture.started = true;
      scrollFrame = requestAnimationFrame(scrollWhileDragging);
    }
    updateDrag();
  }

  // Dropping a commit right above or below itself changes nothing, so no place is shown for it.
  function updateDrag() {
    if (!gesture) return;
    const order = shown();
    let target = order.length;
    for (let index = 0; index < order.length; index++) {
      const box = rowElements.get(order[index].commit)?.getBoundingClientRect();
      if (box && gesture.y < box.top + box.height / 2) {
        target = index;
        break;
      }
    }
    const from = order.findIndex(row => row.commit === gesture?.commit);
    setDrag({ commit: gesture.commit, target: target === from || target === from + 1 ? null : target });
  }

  function scrollWhileDragging() {
    if (!gesture?.started || !stepsElement) return;
    const bounds = stepsElement.getBoundingClientRect();
    const step = gesture.y < bounds.top + SCROLL_EDGE ? -SCROLL_STEP : gesture.y > bounds.bottom - SCROLL_EDGE ? SCROLL_STEP : 0;
    if (step !== 0) {
      const before = stepsElement.scrollTop;
      stepsElement.scrollTop += step;
      if (stepsElement.scrollTop !== before) updateDrag();
    }
    scrollFrame = requestAnimationFrame(scrollWhileDragging);
  }

  function finishDrag(apply: boolean) {
    window.removeEventListener("pointermove", moveDrag);
    window.removeEventListener("pointerup", endDrag);
    window.removeEventListener("pointercancel", cancelDrag);
    window.removeEventListener("keydown", escapeDrag, true);
    cancelAnimationFrame(scrollFrame);
    const done = untrack(drag);
    gesture = null;
    setDrag(null);
    if (apply && done && done.target !== null) moveTo(done.commit, done.target);
  }

  function endDrag(event: PointerEvent) {
    if (event.pointerId === gesture?.pointerId) finishDrag(true);
  }

  function cancelDrag(event: PointerEvent) {
    if (event.pointerId === gesture?.pointerId) finishDrag(false);
  }

  // Escape stops the drag without closing the dialog.
  function escapeDrag(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    finishDrag(false);
  }

  onCleanup(() => finishDrag(false));

  function openActions(event: MouseEvent, row: Row) {
    useContextMenuState.openContextMenu(event, ACTIONS.map(item => ({ label: `${item.label}: ${item.hint}`, onSelect: () => setAction(row.commit, item.action) })));
  }

  function onKeyDown(event: KeyboardEvent, row: Row) {
    if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
    event.preventDefault();
    move(row.commit, event.key === "ArrowUp");
  }

  async function start() {
    const current = target();
    const planned = rows();
    if (!current || !planned || !ready()) return;
    setRunning(true);
    const steps = planned.map(row => ({ commit: row.commit, action: row.action, message: messageChanged(row) ? row.newMessage : null }));
    const ran = await git.runPlan(current.tabId, current.base, steps, rewritten());
    setRunning(false);
    if (ran) git.closePlan();
  }

  return (
    <Modal
      show={target() !== null}
      onHide={git.closePlan}
      dismissible={!running()}
      title={target()?.base ? `Change history after ${target()?.base?.slice(0, 7)}` : "Change history"}
      width={860}
      footer={
        <>
          <Show when={problem()}>
            {message => <span class={styles.Problem}>{message()}</span>}
          </Show>
          <Button variant="subtle" onClick={git.closePlan} disabled={running()}>Cancel</Button>
          <Button variant="primary" onClick={() => void start()} disabled={!ready()}>
            <Show when={running()}>
              <Spinner size={14} />
            </Show>
            Rewrite history
          </Button>
        </>
      }
    >
      <Show when={rows()} fallback={<div class={styles.Loading}><Show when={failed()} fallback={<Spinner size={18} />}>{message => <span class={styles.Problem}>{message()}</span>}</Show></div>}>
        <div class={styles.Plan}>
          <div class={[styles.Steps, { [styles.Dragging]: drag() !== null }]} ref={element => (stepsElement = element)}>
            <div class={styles.Heading}>Plan, newest first</div>
            <For each={shown()} keyed={row => row.commit}>
              {(row, index) => {
                const folds = createMemo(() => row().action === "squash" || row().action === "fixup");
                const dragged = createMemo(() => drag()?.commit === row().commit);
                const dropAbove = createMemo(() => drag()?.target === index());
                const dropBelow = createMemo(() => drag()?.target === shown().length && index() === shown().length - 1);
                const commit = untrack(() => row().commit);
                onCleanup(() => rowElements.delete(commit));
                return (
                  <div
                    ref={element => rowElements.set(commit, element)}
                    class={[styles.Step, { [styles.Dropped]: row().action === "drop", [styles.Folded]: folds(), [styles.Dragged]: dragged(), [styles.DropAbove]: dropAbove(), [styles.DropBelow]: dropBelow() }]}
                    tabindex={0}
                    onKeyDown={event => onKeyDown(event, row())}
                  >
                    <div class={styles.StepLine}>
                      <span class={styles.Grip} ref={tooltip(() => "Drag to move")} onPointerDown={event => beginDrag(event, row().commit)}>
                        <GripVertical size={14} />
                      </span>
                      <span class={styles.Moves}>
                        <Button icon size="sm" variant="subtle" tooltip="Newer, Alt+Up" onClick={() => move(row().commit, true)}>
                          <ChevronUp size={14} />
                        </Button>
                        <Button icon size="sm" variant="subtle" tooltip="Older, Alt+Down" onClick={() => move(row().commit, false)}>
                          <ChevronDown size={14} />
                        </Button>
                      </span>
                      <button type="button" class={[styles.Action, styles[row().action]]} onClick={event => openActions(event, row())}>
                        {labelOf(row().action)}
                        <ChevronDown size={12} />
                      </button>
                      <span ref={fullTextTooltip(() => row().subject)} class={styles.Subject}>{row().subject}</span>
                      <span class={styles.Meta}>{row().commit.slice(0, 7)} · {row().author} · {formatAgo(row().at * 1000)}</span>
                    </div>
                    <Show when={row().action === "reword" || (row().action === "pick" && row().newMessage !== null)}>
                      <textarea
                        class={styles.Message}
                        rows={3}
                        value={row().newMessage ?? row().message}
                        spellcheck="true"
                        onInput={event => {
                          const text = event.currentTarget.value;
                          update(row().commit, current => ({ ...current, newMessage: text }));
                        }}
                      />
                    </Show>
                  </div>
                );
              }}
            </For>
          </div>
          <div class={styles.Result}>
            <div class={styles.Heading}>Result, {plural(result().length, "commit")}</div>
            <For each={result()} keyed={false}>
              {made => (
                <div class={styles.Made}>
                  <span ref={fullTextTooltip(() => made().subject)} class={styles.Subject}>{made().subject}</span>
                  <Show when={made().folded > 0}>
                    <span class={styles.Badge}>+{made().folded}</span>
                  </Show>
                  <Show when={made().stops}>
                    <span class={styles.Badge}>stops</span>
                  </Show>
                </div>
              )}
            </For>
          </div>
        </div>
      </Show>
    </Modal>
  );
}

export default RebasePlanModal;
