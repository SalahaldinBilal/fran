import styles from "./Runs.module.scss";
import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { ChevronRight, Minus, Plus, Scan } from "@core/icons";
import { CheckStatus, RunJob, WorkflowFile, WorkflowJob } from "@core/types";
import Button from "@core/components/Button/Button";
import { CheckIcon, STATUS_TEXT, took } from "./requestParts";

const WIDTH = 210;
const COLUMN = 300;
const GAP = 22;
const NODE = 36;
const HEAD = 29;
const ROW = 32;
// The room a line passing through a column takes there.
const WAYPOINT = 8;
// A matrix with more jobs than this starts folded.
const OPEN_UP_TO = 4;
const LEAST_ZOOM = 0.35;
const MOST_ZOOM = 2;
const DRAG_START = 4;

// One box: a job of the workflow file with the runs of it this run has, a matrix being several.
type Box = { id: string, label: string, jobs: RunJob[], group: boolean, needs: string[], waypoint?: boolean };
type Placed = Box & { x: number, y: number, height: number, middle: number };

function escaped(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

// What a job's runs are called: its name with each `${{ ... }}` as anything, a matrix without a name `id (values)`,
// and a called workflow's jobs after ` / `.
function namePattern(job: WorkflowJob): RegExp {
  const written = job.name ? job.name.split(/\$\{\{.*?\}\}/).map(escaped).join(".*") : escaped(job.id);
  const matrix = job.matrix && !job.name ? "( \\(.*\\))?" : "";
  return new RegExp(`^${written}${matrix}( / .*)?$`);
}

function boxesOf(jobs: RunJob[], file: WorkflowFile | null): Box[] {
  const left = new Set(jobs);
  const mine = new Map<string, RunJob[]>();
  // Plain names first, so `Sync image (${{ matrix.arch }})` doesn't take the job named `Sync image (both)`.
  const templated = (job: WorkflowJob) => Number(job.name ? job.name.includes("${{") : job.matrix);
  const ordered = [...(file?.jobs ?? [])].sort((a, b) => templated(a) - templated(b));
  for (const job of ordered) {
    const pattern = namePattern(job);
    const found = jobs.filter(run => left.has(run) && pattern.test(run.name));
    for (const run of found) left.delete(run);
    mine.set(job.id, found);
  }
  const boxes: Box[] = (file?.jobs ?? []).map(job => {
    const found = mine.get(job.id) ?? [];
    return { id: job.id, label: job.name && !job.matrix ? job.name : job.id, jobs: found, group: job.matrix || found.length > 1, needs: job.needs };
  });
  const known = new Set(boxes.map(box => box.id));
  for (const box of boxes) box.needs = box.needs.filter(id => known.has(id));
  return [...boxes.filter(box => box.jobs.length > 0 || file), ...[...left].map(run => ({ id: `job:${run.id}`, label: run.name, jobs: [run], group: false, needs: [] }))];
}

function worst(jobs: RunJob[]): CheckStatus {
  const order: CheckStatus[] = ["failed", "running", "waiting", "queued", "cancelled", "passed", "neutral", "skipped"];
  return order.find(status => jobs.some(job => job.status === status)) ?? "queued";
}

function counts(jobs: RunJob[]): string {
  const found = new Map<CheckStatus, number>();
  for (const job of jobs) found.set(job.status, (found.get(job.status) ?? 0) + 1);
  return [...found].map(([status, count]) => `${count} ${STATUS_TEXT[status].toLowerCase()}`).join(", ");
}

// The column of each box: one past the furthest box it needs.
function depthsOf(boxes: Box[]): Map<string, number> {
  const byId = new Map(boxes.map(box => [box.id, box]));
  const depths = new Map<string, number>();
  function depth(box: Box, seen: Set<string>): number {
    const known = depths.get(box.id);
    if (known !== undefined) return known;
    if (seen.has(box.id)) return 0;
    seen.add(box.id);
    const found = box.needs.length ? 1 + Math.max(...box.needs.map(id => depth(byId.get(id)!, seen))) : 0;
    depths.set(box.id, found);
    return found;
  }
  for (const box of boxes) depth(box, new Set());
  return depths;
}

type Route = { from: string, to: string, through: string[] };

// A line that skips columns gets a waypoint in each one it crosses. Waypoints take room like small boxes, so the
// boxes in those columns make way and the line passes between them instead of through one.
function withWaypoints(boxes: Box[]): { boxes: Box[], routes: Route[] } {
  const depths = depthsOf(boxes);
  const all: Box[] = boxes.map(box => ({ ...box }));
  const routes: Route[] = [];
  for (const box of all.slice()) {
    box.needs = box.needs.map(from => {
      const through: string[] = [];
      let previous = from;
      for (let column = depths.get(from)! + 1; column < depths.get(box.id)!; column++) {
        const id = `${from}>${box.id}@${column}`;
        all.push({ id, label: "", jobs: [], group: false, needs: [previous], waypoint: true });
        through.push(id);
        previous = id;
      }
      routes.push({ from, to: box.id, through });
      return previous;
    });
  }
  return { boxes: all, routes };
}

// Columns by what each box needs, each box level with the middle of the boxes it's tied to: a pass each way, then
// boxes pushed apart where they'd overlap.
function layout(boxes: Box[], heights: Map<string, number>): Placed[] {
  const depths = depthsOf(boxes);
  const placed: Placed[] = boxes.map(box => ({ ...box, x: depths.get(box.id)! * COLUMN, y: 0, height: heights.get(box.id) ?? NODE, middle: 0 }));
  const byPlaced = new Map(placed.map(box => [box.id, box]));
  const columns: Placed[][] = [];
  for (const box of placed) (columns[box.x / COLUMN] ??= []).push(box);
  const children = new Map(placed.map(box => [box.id, placed.filter(other => other.needs.includes(box.id))]));

  function settle(column: Placed[], tiedTo: (box: Placed) => Placed[]) {
    const wanted = new Map(column.map(box => {
      const tied = tiedTo(box);
      return [box, tied.length ? tied.reduce((sum, other) => sum + other.middle, 0) / tied.length : box.middle];
    }));
    const order = [...column].sort((a, b) => wanted.get(a)! - wanted.get(b)!);
    let bottom = -Infinity;
    for (const box of order) {
      const top = Math.max(wanted.get(box)! - box.height / 2, bottom + GAP);
      box.middle = top + box.height / 2;
      bottom = top + box.height;
    }
    const shift = order.reduce((sum, box) => sum + wanted.get(box)! - box.middle, 0) / order.length;
    for (const box of order) box.middle += shift;
  }

  for (let pass = 0; pass < 3; pass++) {
    for (let at = 0; at < columns.length; at++) if (columns[at]) settle(columns[at], box => box.needs.map(id => byPlaced.get(id)!));
    for (let at = columns.length - 2; at >= 0; at--) if (columns[at]) settle(columns[at], box => children.get(box.id) ?? []);
  }
  for (const box of placed) box.y = box.middle - box.height / 2;
  return placed;
}

// The run's jobs as a graph of what waits for what, dragged to move and zoomed with Ctrl+scroll.
function RunGraph(props: { jobs: RunJob[], file: WorkflowFile | null, onPick: (job: number) => void, now: number }) {
  const boxes = createMemo(() => boxesOf(props.jobs, props.file));
  const [folded, setFolded] = createSignal<Record<string, boolean>>({});
  const [hovered, setHovered] = createSignal<string | null>(null);
  const [view, setView] = createSignal({ scale: 1, x: 0, y: 0 });
  const [dragging, setDragging] = createSignal(false);
  let frame!: HTMLDivElement;
  let touched = false;

  function isOpen(box: Box): boolean {
    return box.group && !(folded()[box.id] ?? box.jobs.length > OPEN_UP_TO);
  }

  const graph = createMemo(() => withWaypoints(boxes()));
  const placed = createMemo(() => {
    const heights = new Map(graph().boxes.map(box => [box.id, box.waypoint ? WAYPOINT : box.group ? HEAD + (isOpen(box) ? Math.max(1, box.jobs.length) : 1) * ROW + 4 : NODE]));
    return layout(graph().boxes, heights);
  });
  const shown = createMemo(() => placed().filter(box => !box.waypoint));
  // Each line curves from one box or waypoint to the next and runs straight across a waypoint's column.
  const edges = createMemo(() => {
    const byId = new Map(placed().map(box => [box.id, box]));
    return graph().routes.map(route => {
      const from = byId.get(route.from)!;
      const to = byId.get(route.to)!;
      let x = from.x + WIDTH;
      let y = from.middle;
      let d = `M${x} ${y}`;
      for (const stop of [...route.through.map(id => byId.get(id)!), to]) {
        const bend = (stop.x - x) / 2;
        d += ` C${x + bend} ${y} ${stop.x - bend} ${stop.middle} ${stop.x} ${stop.middle}`;
        x = stop.x;
        y = stop.middle;
        if (stop !== to) {
          x += WIDTH;
          d += ` L${x} ${y}`;
        }
      }
      return { from: route.from, to: route.to, d };
    });
  });
  const zoomText = createMemo(() => `${Math.round(view().scale * 100)}%`);
  const transform = createMemo(() => `translate(${view().x}px, ${view().y}px) scale(${view().scale})`);

  function zoomAt(factor: number, x: number, y: number) {
    touched = true;
    const current = view();
    const scale = Math.min(MOST_ZOOM, Math.max(LEAST_ZOOM, current.scale * factor));
    setView({ scale, x: x - (x - current.x) * (scale / current.scale), y: y - (y - current.y) * (scale / current.scale) });
  }

  function fit() {
    const all = placed();
    if (all.length === 0 || frame.clientWidth === 0) return;
    const top = Math.min(...all.map(box => box.y));
    const bottom = Math.max(...all.map(box => box.y + box.height));
    const right = Math.max(...all.map(box => box.x + WIDTH));
    const scale = Math.max(LEAST_ZOOM, Math.min(1, (frame.clientWidth - 48) / right, (frame.clientHeight - 64) / (bottom - top)));
    setView({ scale, x: (frame.clientWidth - right * scale) / 2, y: (frame.clientHeight - 16 - (bottom - top) * scale) / 2 - top * scale });
  }

  function fitByHand() {
    touched = false;
    fit();
  }

  // Fitted again when the jobs or the file change, or the view gets a size, until it's moved by hand.
  createEffect(placed, () => {
    if (!touched) queueMicrotask(fit);
  });
  const watcher = new ResizeObserver(() => {
    if (!touched) fit();
  });
  onCleanup(() => watcher.disconnect());

  function onWheel(event: WheelEvent) {
    if (!event.ctrlKey) return;
    event.preventDefault();
    const box = frame.getBoundingClientRect();
    zoomAt(event.deltaY < 0 ? 1.1 : 1 / 1.1, event.clientX - box.left, event.clientY - box.top);
  }

  let drag: { x: number, y: number, from: { x: number, y: number }, moved: boolean, pointer: number } | null = null;
  function onDown(event: PointerEvent) {
    if (event.button !== 0 || (event.target as HTMLElement).closest(`.${styles.GraphTools}`)) return;
    drag = { x: event.clientX, y: event.clientY, from: { x: view().x, y: view().y }, moved: false, pointer: event.pointerId };
  }

  function onMove(event: PointerEvent) {
    if (!drag) return;
    // The button came up where the graph didn't hear it, like over a menu or outside the window.
    if (event.buttons === 0) return endDrag();
    const dx = event.clientX - drag.x, dy = event.clientY - drag.y;
    if (!drag.moved) {
      if (Math.hypot(dx, dy) < DRAG_START) return;
      drag.moved = true;
      touched = true;
      setDragging(true);
      // Only once it moved, so a plain click still lands on the box under it. From here the release is heard anywhere.
      frame.setPointerCapture(drag.pointer);
    }
    setView({ ...view(), x: drag.from.x + dx, y: drag.from.y + dy });
  }

  function endDrag() {
    const ended = drag;
    if (!ended) return;
    setDragging(false);
    if (frame.hasPointerCapture(ended.pointer)) frame.releasePointerCapture(ended.pointer);
    // The click that ends a drag is let through first, then dropped.
    setTimeout(() => {
      if (drag === ended) drag = null;
    });
  }

  // A press that moved the graph isn't a click on what's under it.
  function clicked(action: () => void) {
    return () => {
      if (!drag?.moved) action();
    };
  }

  function toggle(box: Box) {
    setFolded({ ...folded(), [box.id]: isOpen(box) });
  }

  function jobTime(job: RunJob): string {
    return took(job.startedAt, job.finishedAt, props.now);
  }

  return (
    <div
      ref={element => {
        frame = element;
        watcher.observe(element);
      }}
      class={[styles.GraphView, { [styles.Dragging]: dragging() }]} onWheel={onWheel}
      onPointerDown={onDown}
      // A press here drags the graph or clicks a box, never selects its text.
      onMouseDown={event => event.preventDefault()}
      onPointerMove={onMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onLostPointerCapture={endDrag}
    >
      <div class={styles.World} style={{ transform: transform() }}>
        <svg class={styles.Edges}>
          <For each={edges()}>
            {edge => <path class={hovered() === edge.from || hovered() === edge.to ? styles.Hot : ""} d={edge.d} />}
          </For>
        </svg>
        <For each={shown()}>
          {box => (
            <Show
              when={box.group}
              fallback={
                <div
                  class={styles.GNode}
                  style={{ left: `${box.x}px`, top: `${box.y}px` }}
                  onMouseEnter={() => setHovered(box.id)}
                  onMouseLeave={() => setHovered(null)}
                  onClick={clicked(() => box.jobs[0] && props.onPick(box.jobs[0].id))}
                >
                  <CheckIcon status={box.jobs[0]?.status ?? "skipped"} />
                  <span class={styles.GName}>{box.jobs[0]?.name ?? box.label}</span>
                  <span class={styles.GTime}>{box.jobs[0] ? jobTime(box.jobs[0]) : ""}</span>
                </div>
              }
            >
              <div
                class={styles.GGroup}
                style={{ left: `${box.x}px`, top: `${box.y}px` }}
                onMouseEnter={() => setHovered(box.id)}
                onMouseLeave={() => setHovered(null)}
              >
                <div class={styles.GHead} onClick={clicked(() => toggle(box))}>
                  <span class={[styles.GChevron, { [styles.Open]: isOpen(box) }]}><ChevronRight size={13} /></span>
                  {box.label}
                  <span class={styles.GSum}>{counts(box.jobs)}</span>
                </div>
                <Show
                  when={isOpen(box)}
                  fallback={
                    <div class={styles.GRow} onClick={clicked(() => toggle(box))}>
                      <CheckIcon status={worst(box.jobs)} />
                      <span class={styles.GName}>{box.jobs.length} jobs</span>
                    </div>
                  }
                >
                  <For each={box.jobs}>
                    {job => (
                      <div class={styles.GRow} onClick={clicked(() => props.onPick(job.id))}>
                        <CheckIcon status={job.status} />
                        <span class={styles.GName}>{job.name}</span>
                        <span class={styles.GTime}>{jobTime(job)}</span>
                      </div>
                    )}
                  </For>
                </Show>
              </div>
            </Show>
          )}
        </For>
      </div>
      <span class={styles.GraphHint}>Drag to move · Ctrl+scroll to zoom</span>
      <div class={styles.GraphTools}>
        <Button icon size="sm" variant="subtle" tooltip="Zoom out" onClick={() => zoomAt(1 / 1.2, frame.clientWidth / 2, frame.clientHeight / 2)}>
          <Minus size={13} />
        </Button>
        <span class={styles.ZoomText}>{zoomText()}</span>
        <Button icon size="sm" variant="subtle" tooltip="Zoom in" onClick={() => zoomAt(1.2, frame.clientWidth / 2, frame.clientHeight / 2)}>
          <Plus size={13} />
        </Button>
        <Button icon size="sm" variant="subtle" tooltip="Fit" onClick={fitByHand}>
          <Scan size={13} />
        </Button>
      </div>
    </div>
  );
}

export default RunGraph;
