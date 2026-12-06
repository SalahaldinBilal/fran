import styles from "./DiffView.module.scss";
import { For, Show, createEffect, createMemo, createSignal, flush, onCleanup, onSettled, untrack } from "solid-js";
import { JSX } from "@solidjs/web";
import { ChevronDown, ChevronUp, ChevronsUpDown, Copy, Minus, Plus, TextSelect, Undo2 } from "@core/icons";
import {
  DiffCell, DiffMode, DiffOptions, DiffPoint, DiffReveal, DiffRow, DiffRowContent, DiffShape, DiffSide, OpenedTextDiff, PickedLines,
} from "@core/types";
import { DiffSource } from "@core/helpers/git/diffSource";
import { createDiffSyntax } from "@core/helpers/git/syntax";
import { copyText } from "@core/helpers/clipboard";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import useToastState from "@core/states/toastState";
import { tooltip } from "../Tooltip/Tooltip";
import { Span, columnAt, paintCell } from "./paint";

export const LINE_HEIGHT = 20;
const PAGE = 100;
const PAGES_KEPT = 40;
const LOADS_AT_ONCE = 4;
const REVEAL_LINES = 20;
const EDGE = 24;
const FASTEST_DRAG_SCROLL = 60;
const WORD = /[\p{L}\p{N}_$]/u;

// Set where lines of this diff can be put into the commit or left out.
export type Picking = {
  // Whether a changed line goes into the commit. Read while drawing, so the gutter follows it.
  isIncluded: (side: DiffSide, line: number) => boolean,
  onPick: (lines: PickedLines, included: boolean) => void,
  // Set where the picked lines can be thrown away.
  onDiscard?: (lines: PickedLines) => void,
};

// The changed line a row shows on a side, null for one that didn't change. Unified rows have one side.
function changedLine(content: DiffRowContent, side: DiffSide | null): { side: DiffSide, line: number } | null {
  switch (content.kind) {
    case "removed": return { side: "old", line: content.cell.line };
    case "added": return { side: "new", line: content.cell.line };
    case "pair": {
      const cell = side === "old" ? content.old : content.new;
      return cell && side ? { side, line: cell.line } : null;
    }
    default: return null;
  }
}

export type ConflictPart = "start" | "ours" | "baseStart" | "base" | "split" | "theirs" | "end";

export type ConflictLine = { conflict: number, part: ConflictPart };

// Set on a conflicted file. Lines are lines of the new file, counted from 0.
export type ConflictMarks = {
  at: (line: number) => ConflictLine | null,
  // The lines the choice under the mouse, or the one made, leaves out.
  leftOut: (at: ConflictLine) => boolean,
  // Drawn on the conflict's first line.
  bar: (conflict: number) => JSX.Element,
  // Shown in place of a marker line's text.
  label: (at: ConflictLine) => JSX.Element,
  // The words a side changed, in columns of the line, replacing the diff's own marks.
  words: (line: number) => [number, number][] | null,
  // Line ranges left out of the diff, end not included.
  folded: () => [number, number][],
  // Each conflict's first line, for the marks on the scrollbar.
  starts: () => number[],
  chosen: (conflict: number) => boolean,
};

const MARKER_PARTS: ConflictPart[] = ["start", "baseStart", "split", "end"];

// What the syntax colors are worked out from. Marker lines aren't code, so they're blanked, keeping the line count.
function withoutMarkers(source: DiffSource): DiffSource {
  return {
    ...source,
    lines: async (side, from, to) => {
      const bytes = await source.lines(side, from, to);
      if (side !== "new") return bytes;
      const text = new TextDecoder().decode(bytes);
      const blanked = text.replace(/^(?:<{7}|\|{7}|={7}|>{7})(?:[ \t][^\r\n]*)?(?=\r?\n|$)/gm, "");
      return new TextEncoder().encode(blanked).buffer as ArrayBuffer;
    },
  };
}

function newLineOf(content: DiffRowContent): number | null {
  switch (content.kind) {
    case "same": return content.cell.line;
    case "added": return content.cell.line;
    case "pair": return content.new?.line ?? null;
    default: return null;
  }
}

export type DiffBodyApi = {
  copy: () => Promise<void>,
  selectAll: () => void,
  clearSelection: () => void,
  hasSelection: () => boolean,
  nextChange: (y: number, forward: boolean) => Promise<number | null>,
  has: (from: number, to: number) => boolean,
  prepare: (from: number, to: number) => Promise<boolean>,
};

export type DiffBodyProps = {
  source: DiffSource,
  opened: OpenedTextDiff,
  path: string,
  options: DiffOptions,
  shape: DiffShape,
  // The drawn lines on screen.
  from: number,
  to: number,
  // Where the first drawn line is in the canvas.
  top: number,
  width: number,
  shift: number,
  // Room for the line numbers, in digits.
  digits: number,
  picking?: Picking,
  conflicts?: ConflictMarks,
  // More menu items for the line of the new file under the mouse, counted from 1.
  // Lines from 1. `old` is the line in the old file when it's unchanged there, `selected` the lines a selection covers.
  lineMenu?: (line: number, old: number | null, selected: SelectedLines | null) => MenuItem[],
  onShape: (shape: DiffShape) => void,
  onScrollBy: (distance: number) => void,
  onFocus?: () => void,
  onReady?: (api: DiffBodyApi) => void,
};

type TextSelection = { anchor: DiffPoint, focus: DiffPoint, side: DiffSide };

// Lines from 1, both ends included. `old` only when every selected line is unchanged.
export type SelectedLines = { from: number, to: number, old: { from: number, to: number } | null };
// `included` is what the dragged lines become: the opposite of the line the drag started on.
type PickDrag = { from: number, to: number, side: DiffSide | null, included: boolean };

function isBefore(a: DiffPoint, b: DiffPoint): boolean {
  return a.row < b.row || (a.row === b.row && a.column < b.column);
}

function ordered(selection: TextSelection): [DiffPoint, DiffPoint] {
  return isBefore(selection.focus, selection.anchor) ? [selection.focus, selection.anchor] : [selection.anchor, selection.focus];
}

function cellOf(content: DiffRowContent, side: DiffSide): DiffCell | null {
  switch (content.kind) {
    case "gap": return null;
    case "pair": return side === "old" ? content.old : content.new;
    case "same": return side === "old" ? content.oldCell ?? content.cell : content.cell;
    default: return content.cell;
  }
}

// The text of one diff, without a scroller of its own.
function DiffBody(props: DiffBodyProps) {
  const { pushError } = useToastState;
  const { openContextMenu } = useContextMenuState;
  const syntax = createDiffSyntax(untrack(() => (props.conflicts ? withoutMarkers(props.source) : props.source)), untrack(() => props.opened), untrack(() => props.path));

  let root!: HTMLDivElement;
  let pages = new Map<number, DiffRow[]>();
  const loading = new Map<number, Promise<void>>();
  let wantedPages: number[] = [];
  // Goes up when the layout changes, which makes every page out of date.
  let layout = 0;
  // Layout changes run one after another. While one does, rows can come in either layout, so none are asked for.
  let changes: Promise<void> = Promise.resolve();
  let changing = 0;
  let gone = false;
  // The mode of the rows on screen, which is the old one until the new rows are there.
  let drawnMode: DiffMode = untrack(() => props.options.mode);
  const [version, setVersion] = createSignal(0, { ownedWrite: true });
  const [selection, setSelection] = createSignal<TextSelection | null>(null);
  const [pickDrag, setPickDrag] = createSignal<PickDrag | null>(null);

  function seed(rows: DiffRow[], height: number) {
    const known = rows.length === 0 ? 0 : rows[rows.length - 1].y + rows[rows.length - 1].height;
    for (let page = 0; page * PAGE < known; page++) {
      if (Math.min((page + 1) * PAGE, height) > known) break;
      pages.set(page, rows.filter(row => row.y < (page + 1) * PAGE && row.y + row.height > page * PAGE));
    }
  }

  seed(untrack(() => props.opened.rows), untrack(() => props.opened.shape.height));

  function loadPage(page: number): Promise<void> {
    if (changing > 0 || pages.has(page)) return Promise.resolve();
    const running = loading.get(page);
    if (running) return running;
    const asked = layout;

    async function load() {
      try {
        const rows = await props.source.rows(page * PAGE, (page + 1) * PAGE);
        if (asked !== layout) return;
        pages.set(page, rows);
        if (pages.size > PAGES_KEPT) {
          // Away from the page that was just wanted. What's drawn stays, since it can be behind and is on screen
          // until the rows for the new place are all there.
          const drawnFirst = Math.floor(untrack(() => props.from) / PAGE);
          const drawnLast = Math.ceil(untrack(() => props.to) / PAGE);
          const drawn = (kept: number) => kept >= drawnFirst && kept < drawnLast;
          const furthest = [...pages.keys()].filter(kept => !drawn(kept)).sort((a, b) => Math.abs(b - page) - Math.abs(a - page));
          for (const kept of furthest.slice(0, pages.size - PAGES_KEPT)) pages.delete(kept);
        }
        setVersion(value => value + 1);
      } catch (error) {
        if (asked === layout) pushError(error);
      } finally {
        if (asked === layout) loading.delete(page);
      }
    }

    const started = load();
    loading.set(page, started);
    return started;
  }

  const visible = createMemo(() => {
    version();
    const rows: DiffRow[] = [];
    const { from, to } = props;
    for (let page = Math.floor(from / PAGE); page * PAGE < to; page++) {
      for (const row of pages.get(page) ?? []) {
        if (row.y < to && row.y + row.height > from && (rows.length === 0 || row.row > rows[rows.length - 1].row)) rows.push(row);
      }
    }
    return rows;
  });

  createEffect(() => [version(), Math.floor(props.from / PAGE), Math.ceil(props.to / PAGE), Math.ceil(props.shape.height / PAGE)] as const, ([, first, last, end]) => {
    // One page further on each side, so scrolling finds it ready. What's on screen goes first.
    const wanted = [...Array.from({ length: Math.max(0, last - first) }, (_, offset) => first + offset), last, first - 1].filter(page => page >= 0 && page < end);
    queueMicrotask(() => {
      wantedPages = wanted;
      loadWanted();
    });
  });

  // Dragging the scrollbar asks for new places faster than they arrive, and only the latest one matters.
  function loadWanted() {
    while (changing === 0 && loading.size < LOADS_AT_ONCE) {
      // Taken off the list when it starts, so a page that fails isn't asked for again and again.
      const page = wantedPages.shift();
      if (page === undefined) return;
      if (pages.has(page) || loading.has(page)) continue;
      void loadPage(page).then(() => {
        if (!gone) loadWanted();
      });
    }
  }

  function has(from: number, to: number): boolean {
    for (let page = Math.floor(from / PAGE); page * PAGE < to; page++) {
      if (!pages.has(page)) return false;
    }
    return true;
  }

  // Loads the rows in this range and the ones around it. False when they couldn't be loaded.
  async function prepare(from: number, to: number): Promise<boolean> {
    const asked = layout;
    const wanted = Array.from({ length: Math.max(0, Math.ceil(to / PAGE) - Math.floor(from / PAGE)) }, (_, offset) => Math.floor(from / PAGE) + offset);
    await Promise.all(wanted.map(loadPage));
    return asked === layout && has(from, to);
  }

  // Asks for the rows on screen in the new layout before dropping the old ones, so nothing flashes.
  function changeLayout(change: () => Promise<DiffShape>, mode: DiffMode) {
    const asked = ++layout;
    changing++;
    loading.clear();

    async function run() {
      try {
        const shape = await change();
        if (asked !== layout) return;
        const page = Math.floor(Math.min(props.from, Math.max(0, shape.height - 1)) / PAGE);
        const rows = await Promise.all([page, page + 1].map(wanted => props.source.rows(wanted * PAGE, (wanted + 1) * PAGE)));
        if (asked !== layout) return;
        pages = new Map([[page, rows[0]], [page + 1, rows[1]]]);
        drawnMode = mode;
        flush(() => {
          setSelection(null);
          props.onShape(shape);
        });
      } catch (error) {
        if (asked === layout) pushError(error);
      } finally {
        changing--;
        if (changing === 0 && !gone) setVersion(value => value + 1);
      }
    }

    changes = changes.then(run);
  }

  const optionsKey = createMemo(() => JSON.stringify(props.options));
  createEffect(optionsKey, (key, previous) => {
    if (previous === undefined) return;
    const options = JSON.parse(key) as DiffOptions;
    queueMicrotask(() => changeLayout(() => props.source.setOptions(options), options.mode));
  });

  const foldedKey = createMemo(() => JSON.stringify(props.conflicts?.folded() ?? []));
  createEffect(foldedKey, (key, previous) => {
    if (previous === undefined && key === "[]") return;
    const lines = JSON.parse(key) as [number, number][];
    queueMicrotask(() => changeLayout(() => props.source.fold(lines), props.options.mode));
  });

  function reveal(gap: number, reveal: DiffReveal) {
    changeLayout(() => props.source.reveal(gap, reveal), props.options.mode);
  }

  // Text selection. The browser's own would lose rows that scroll away.

  let dragging: "text" | "pick" | null = null;
  let pointer = { x: 0, y: 0 };
  let dragFrame = 0;

  function rowOf(element: HTMLElement): DiffRow | undefined {
    const index = Number(element.dataset.row);
    return visible().find(row => row.row === index);
  }

  function rowAtHeight(y: number): HTMLElement | null {
    const rows = [...root.querySelectorAll<HTMLElement>("[data-row]")].sort((a, b) => Number(a.dataset.row) - Number(b.dataset.row));
    return rows.find(row => y < row.getBoundingClientRect().bottom) ?? rows[rows.length - 1] ?? null;
  }

  function pointAt(x: number, y: number, side: DiffSide): DiffPoint | null {
    const element = rowAtHeight(y);
    const row = element && rowOf(element);
    if (!element || !row) return null;
    const cell = cellOf(row.content, side);
    const code = element.querySelector<HTMLElement>(`[data-code="${side}"]`) ?? element.querySelector<HTMLElement>("[data-code]");
    if (!cell || !code) return { row: row.row, column: 0 };
    const rect = element.getBoundingClientRect();
    if (y < rect.top) return { row: row.row, column: 0 };
    if (y >= rect.bottom) return { row: row.row, column: cell.text.length };
    return { row: row.row, column: columnAt(code, cell.text.length, x, y) };
  }

  function wordAt(text: string, column: number): Span {
    const kind = (at: number) => (WORD.test(text[at] ?? " ") ? 0 : /\s/.test(text[at] ?? " ") ? 1 : 2);
    const wanted = kind(column);
    if (wanted === 2) return { from: column, to: Math.min(text.length, column + 1) };
    let from = column;
    let to = column;
    while (from > 0 && kind(from - 1) === wanted) from--;
    while (to < text.length && kind(to) === wanted) to++;
    return { from, to };
  }

  function startSelecting(event: MouseEvent & { currentTarget: HTMLElement }, side: DiffSide) {
    if (event.button !== 0) return;
    // Only the browser's own selection is cancelled, the one drawn here takes its place.
    event.preventDefault();
    props.onFocus?.();
    const point = pointAt(event.clientX, event.clientY, side);
    const row = rowOf(event.currentTarget.closest<HTMLElement>("[data-row]")!);
    if (!point || !row) return;
    const current = selection();
    const text = cellOf(row.content, side)?.text ?? "";
    if (event.shiftKey && current && current.side === side) {
      setSelection({ ...current, focus: point });
    } else if (event.detail === 2) {
      const word = wordAt(text, point.column);
      setSelection({ anchor: { row: point.row, column: word.from }, focus: { row: point.row, column: word.to }, side });
    } else if (event.detail >= 3) {
      setSelection({ anchor: { row: point.row, column: 0 }, focus: { row: point.row, column: text.length }, side });
    } else {
      setSelection({ anchor: point, focus: point, side });
    }
    if (event.detail > 1) return;
    dragging = "text";
    pointer = { x: event.clientX, y: event.clientY };
  }

  // The line of the new file at a height, from 1. A removed line has none, so the next line that's still there is
  // taken. `old` is the same line in the old file when it's unchanged there.
  function newLineAt(y: number): { line: number, old: number | null } | null {
    const element = rowAtHeight(y);
    const row = element && rowOf(element);
    if (!row) return null;
    const rows = visible();
    const at = rows.indexOf(row);
    const lineOf = (candidate: DiffRow): { line: number, old: number | null } | null => {
      const content = candidate.content;
      if (content.kind === "same") return { line: content.cell.line, old: content.old };
      if (content.kind === "added") return { line: content.cell.line, old: null };
      if (content.kind === "pair") return content.new ? { line: content.new.line, old: null } : null;
      if (content.kind === "gap") return { line: content.new, old: content.old };
      return null;
    };
    for (const candidate of [...rows.slice(at), ...rows.slice(0, at).reverse()]) {
      const found = lineOf(candidate);
      if (found !== null) return { line: found.line + 1, old: found.old === null ? null : found.old + 1 };
    }
    return null;
  }

  // The lines a selection over several rows covers, from 1, in the new file and, when every one of them is
  // unchanged, in the old file too. Null when it's in one row or runs past the rows loaded.
  function selectedLines(): SelectedLines | null {
    const current = selection();
    if (!current) return null;
    const [start, end] = ordered(current);
    if (start.row === end.row) return null;
    const rows = new Map<number, DiffRow>();
    for (const page of pages.values()) {
      for (const row of page) if (row.row >= start.row && row.row <= end.row) rows.set(row.row, row);
    }
    if (rows.size !== end.row - start.row + 1) return null;
    const lines: number[] = [];
    const olds: number[] = [];
    let unchanged = true;
    for (const row of rows.values()) {
      const content = row.content;
      if (content.kind === "same") {
        lines.push(content.cell.line);
        olds.push(content.old);
      } else if (content.kind === "added" || (content.kind === "pair" && content.new)) {
        lines.push(content.kind === "added" ? content.cell.line : content.new!.line);
        unchanged = false;
      } else if (content.kind !== "gap") {
        unchanged = false;
      }
    }
    if (lines.length < 2) return null;
    const range = (found: number[]) => ({ from: Math.min(...found) + 1, to: Math.max(...found) + 1 });
    return { ...range(lines), old: unchanged && olds.length === lines.length ? range(olds) : null };
  }

  function withLineMenu(event: MouseEvent, items: MenuItem[]): MenuItem[] {
    const found = props.lineMenu ? newLineAt(event.clientY) : null;
    if (found === null || !props.lineMenu) return items;
    return [...props.lineMenu(found.line, found.old, selectedLines()), { separator: true }, ...items];
  }

  function lineAtHeight(y: number): number {
    const element = rowAtHeight(y);
    const row = element && rowOf(element);
    if (!element || !row) return props.from;
    const inside = Math.floor((y - element.getBoundingClientRect().top) / LINE_HEIGHT);
    return row.y + Math.max(0, Math.min(row.height - 1, inside));
  }

  function startPicking(event: MouseEvent, row: DiffRow, side: DiffSide | null) {
    if (event.button !== 0 || !props.picking || row.change === null) return;
    event.preventDefault();
    const line = lineAtHeight(event.clientY);
    const first = changedLine(row.content, side);
    dragging = "pick";
    pointer = { x: event.clientX, y: event.clientY };
    setPickDrag({ from: line, to: line, side, included: first ? !props.picking.isIncluded(first.side, first.line) : true });
  }

  function onMouseMove(event: MouseEvent) {
    if (!dragging) return;
    pointer = { x: event.clientX, y: event.clientY };
    if (!dragFrame) dragFrame = requestAnimationFrame(dragStep);
  }

  function dragStep() {
    dragFrame = 0;
    if (!dragging) return;
    const viewport = root.closest("[data-diff-viewport]")?.getBoundingClientRect();
    const over = !viewport ? 0 : pointer.y < viewport.top + EDGE ? pointer.y - viewport.top - EDGE : pointer.y > viewport.bottom - EDGE ? pointer.y - viewport.bottom + EDGE : 0;
    if (over !== 0) {
      props.onScrollBy(Math.sign(over) * Math.min(FASTEST_DRAG_SCROLL, Math.abs(over)));
      dragFrame = requestAnimationFrame(dragStep);
    }
    if (dragging === "text") {
      const current = selection();
      const focus = current && pointAt(pointer.x, pointer.y, current.side);
      if (current && focus) setSelection({ ...current, focus });
    } else {
      const current = pickDrag();
      if (current) setPickDrag({ ...current, to: lineAtHeight(pointer.y) });
    }
  }

  function onMouseUp() {
    const picked = dragging === "pick" ? pickDrag() : null;
    dragging = null;
    cancelAnimationFrame(dragFrame);
    dragFrame = 0;
    if (!picked) return;
    setPickDrag(null);
    const picking = props.picking;
    if (!picking) return;
    const from = Math.min(picked.from, picked.to);
    const to = Math.max(picked.from, picked.to) + 1;
    void withPicks(() => props.source.picks(from, to, picked.side), lines => picking.onPick(lines, picked.included));
  }

  async function withPicks(read: () => Promise<PickedLines>, use: (lines: PickedLines) => void) {
    try {
      use(await read());
    } catch (error) {
      pushError(error);
    }
  }

  // Whether the change a row belongs to starts with a line that's in, which its button and menu then offer to undo.
  function firstIncluded(row: DiffRow, side: DiffSide | null): boolean {
    const first = changedLine(row.content, side) ?? changedLine(row.content, "new") ?? changedLine(row.content, "old");
    return first ? props.picking?.isIncluded(first.side, first.line) ?? true : true;
  }

  // The line under the mouse and the whole change it's in.
  function openPickMenu(event: MouseEvent, row: DiffRow, side: DiffSide | null) {
    const picking = props.picking;
    const change = row.change;
    if (!picking || change === null) return;
    event.preventDefault();
    const line = lineAtHeight(event.clientY);
    const lineOnly = () => props.source.picks(line, line + 1, side);
    const whole = () => props.source.changePicks(change);
    const lineIn = firstIncluded(row, side);
    const items: MenuItem[] = [
      {
        label: lineIn ? "Leave this line out" : "Put this line in",
        icon: lineIn ? Minus : Plus,
        onSelect: () => void withPicks(lineOnly, lines => picking.onPick(lines, !lineIn)),
      },
      { label: "Put the whole change in", icon: Plus, onSelect: () => void withPicks(whole, lines => picking.onPick(lines, true)) },
      { label: "Leave the whole change out", icon: Minus, onSelect: () => void withPicks(whole, lines => picking.onPick(lines, false)) },
    ];
    const discard = picking.onDiscard;
    if (discard) {
      items.push(
        { separator: true },
        { label: "Discard this line", icon: Undo2, danger: true, onSelect: () => void withPicks(lineOnly, discard) },
        { label: "Discard this change", icon: Undo2, danger: true, onSelect: () => void withPicks(whole, discard) },
      );
    }
    openContextMenu(event, withLineMenu(event, items));
  }

  function hasSelection(): boolean {
    const current = selection();
    return current !== null && (current.anchor.row !== current.focus.row || current.anchor.column !== current.focus.column);
  }

  async function copy() {
    const current = selection();
    if (!current || !hasSelection()) return;
    const [from, to] = ordered(current);
    try {
      await copyText(await props.source.copy(from, to.row === Number.MAX_SAFE_INTEGER ? null : to, current.side));
    } catch (error) {
      pushError(error);
    }
  }

  function selectAll() {
    const side = selection()?.side ?? "new";
    setSelection({ anchor: { row: 0, column: 0 }, focus: { row: Number.MAX_SAFE_INTEGER, column: 0 }, side });
  }

  function openMenu(event: MouseEvent) {
    openContextMenu(event, withLineMenu(event, [
      { label: "Copy", icon: Copy, disabled: !hasSelection(), onSelect: () => void copy() },
      { label: "Select all", icon: TextSelect, onSelect: selectAll },
    ]));
  }

  onSettled(() => {
    window.addEventListener("mousemove", onMouseMove);
    window.addEventListener("mouseup", onMouseUp);
    props.onReady?.({
      copy, selectAll, clearSelection: () => setSelection(null), hasSelection, nextChange: (y, forward) => props.source.nextChange(y, forward), has, prepare,
    });
    return () => {
      window.removeEventListener("mousemove", onMouseMove);
      window.removeEventListener("mouseup", onMouseUp);
      cancelAnimationFrame(dragFrame);
    };
  });

  onCleanup(() => {
    gone = true;
    layout++;
    syntax.stop();
  });

  // What's selected in one cell, as text so an equal span doesn't repaint the cell.
  function selectedIn(row: DiffRow, side: DiffSide, length: number): string {
    const current = selection();
    if (!current || !hasSelection()) return "";
    if (drawnMode === "split" && current.side !== side) return "";
    const [start, end] = ordered(current);
    if (row.row < start.row || row.row > end.row) return "";
    const from = row.row === start.row ? start.column : 0;
    const to = row.row === end.row ? end.column : length + 1;
    return `${from},${to}`;
  }

  // `colors` is the file the cell's line number counts in, when that isn't `side`.
  function Code(code: { row: DiffRow, cell: DiffCell, side: DiffSide, colors?: DiffSide, tone: string }) {
    let element!: HTMLDivElement;
    const selected = createMemo(() => selectedIn(code.row, code.side, code.cell.text.length));
    const tokens = createMemo(() => syntax.line(code.colors ?? code.side, code.cell.line));
    const words = createMemo(() => (code.side === "new" ? props.conflicts?.words(code.cell.line) ?? null : null));

    createEffect(() => [code.cell, tokens(), selected(), words()] as const, ([cell, tokens, selected, words]) => {
      const [from, to] = selected ? selected.split(",").map(Number) : [];
      paintCell(element, cell, tokens, selected ? { from, to } : null, words);
    });

    return (
      <div
        class={[styles.Code, code.tone]}
        onMouseDown={event => startSelecting(event, code.side)}
        onContextMenu={openMenu}
      >
        <div ref={element} data-code={code.side} class={styles.Text} style={{ transform: props.shift > 0 ? `translateX(${-props.shift}px)` : undefined }} />
      </div>
    );
  }

  function isPicked(row: DiffRow, side: DiffSide | null): boolean {
    const drag = pickDrag();
    if (!drag || (drag.side !== null && side !== null && drag.side !== side)) return false;
    return row.y <= Math.max(drag.from, drag.to) && row.y + row.height > Math.min(drag.from, drag.to);
  }

  // `side` is null in unified mode, which shows both numbers.
  function numbers(row: DiffRow, old: number | null, next: number | null, sign: string, tone: string, side: DiffSide | null) {
    const shown = side === "old" ? [old] : side === "new" ? [next] : [old, next];
    const width = `${props.digits + 1}ch`;
    const spans = shown.map(number => <span class={styles.Number} style={{ width }}>{number === null ? "" : number + 1}</span>);
    const classes = tone ? `${styles.Numbers} ${tone}` : styles.Numbers;
    if (!props.picking || sign === "") return <div class={classes}>{spans}<span class={styles.Sign}>{sign}</span></div>;

    const picked = createMemo(() => isPicked(row, side));
    const line = side !== null ? { side, line: (side === "old" ? old : next) ?? 0 } : sign === "-" ? { side: "old" as const, line: old ?? 0 } : { side: "new" as const, line: next ?? 0 };
    // Lines left out of the commit lose the gutter's mark, like an unchecked box.
    const left = createMemo(() => !props.picking?.isIncluded(line.side, line.line));
    return (
      <div
        class={[classes, styles.Pickable, { [styles.Picked]: picked(), [styles.LeftOut]: left() }]}
        onMouseDown={event => startPicking(event, row, side)}
        onContextMenu={event => openPickMenu(event, row, side)}
      >
        {spans}
        <span class={styles.Sign}>{sign}</span>
      </div>
    );
  }

  function Gap(gap: { row: DiffRow, content: Extract<DiffRowContent, { kind: "gap" }> }) {
    const atStart = createMemo(() => gap.content.new === 0);
    const atEnd = createMemo(() => gap.content.new + gap.content.lines >= props.opened.newLines);
    const small = createMemo(() => gap.content.lines <= REVEAL_LINES);
    return (
      <div class={styles.Gap}>
        <div class={styles.GapButtons}>
          <Show when={small()} fallback={
            <>
              <Show when={!atStart()}>
                <button type="button" class={styles.GapButton} ref={tooltip(() => `Show ${REVEAL_LINES} more lines below the change above`)} onClick={() => reveal(gap.content.new, { kind: "down", lines: REVEAL_LINES })}>
                  <ChevronDown size={13} />
                </button>
              </Show>
              <Show when={!atEnd()}>
                <button type="button" class={styles.GapButton} ref={tooltip(() => `Show ${REVEAL_LINES} more lines above the next change`)} onClick={() => reveal(gap.content.new, { kind: "up", lines: REVEAL_LINES })}>
                  <ChevronUp size={13} />
                </button>
              </Show>
            </>
          }>
            <button type="button" class={styles.GapButton} ref={tooltip(() => "Show these lines")} onClick={() => reveal(gap.content.new, { kind: "all" })}>
              <ChevronsUpDown size={13} />
            </button>
          </Show>
        </div>
        <button type="button" class={styles.GapText} onClick={() => reveal(gap.content.new, { kind: "all" })}>
          {gap.content.lines.toLocaleString()} unchanged lines
        </button>
        <Show when={gap.content.heading}>
          {heading => <span class={styles.Heading}>{heading()}</span>}
        </Show>
      </div>
    );
  }

  function firstOfChange(row: DiffRow): boolean {
    if (row.change === null) return false;
    const rows = visible();
    const before = rows[rows.indexOf(row) - 1];
    return before === undefined || before.change !== row.change;
  }

  function half(row: DiffRow, cell: DiffCell | null, side: DiffSide, line: number, sign: string, tone: string, colors?: DiffSide) {
    if (!cell) return <div class={styles.Half}><div class={styles.Nothing} /></div>;
    return (
      <div class={styles.Half}>
        {numbers(row, side === "old" ? line : null, side === "new" ? line : null, sign, tone, side)}
        <Code row={row} cell={cell} colors={colors} side={side} tone={tone} />
      </div>
    );
  }

  // A row object never changes, so what it's made of is decided once. Only a layout change makes new ones.
  function rowParts(row: DiffRow, content: DiffRowContent, split: boolean) {
    switch (content.kind) {
      case "gap":
        return <Gap row={row} content={content} />;
      case "same":
        return split
          ? [
            half(row, content.oldCell ?? content.cell, "old", content.old, "", "", content.oldCell ? "old" : "new"),
            half(row, content.cell, "new", content.cell.line, "", ""),
          ]
          : [numbers(row, content.old, content.cell.line, "", "", null), <Code row={row} cell={content.cell} side="new" tone="" />];
      case "removed":
        return [numbers(row, content.cell.line, null, "-", toneOf(styles.Removed, content.cell), null), <Code row={row} cell={content.cell} side="old" tone={toneOf(styles.Removed, content.cell)} />];
      case "added":
        return [numbers(row, null, content.cell.line, "+", toneOf(styles.Added, content.cell), null), <Code row={row} cell={content.cell} side="new" tone={toneOf(styles.Added, content.cell)} />];
      case "pair":
        return [
          half(row, content.old, "old", content.old?.line ?? 0, "-", toneOf(styles.Removed, content.old)),
          half(row, content.new, "new", content.new?.line ?? 0, "+", toneOf(styles.Added, content.new)),
        ];
    }
  }

  // Lines moved from one place to another keep their side's tone, tinted so the pair can be told from a real change.
  function toneOf(base: string, cell: DiffCell | null): string {
    return cell?.moved ? `${base} ${styles.Moved}` : base;
  }

  // A conflict marker line keeps its numbers and shows a label instead of the marker.
  function labelParts(row: DiffRow, content: DiffRowContent, at: ConflictLine) {
    const label = <div class={styles.ConflictLabel}>{props.conflicts?.label(at)}</div>;
    switch (content.kind) {
      case "pair":
        return [
          half(row, content.old, "old", content.old?.line ?? 0, "-", styles.Removed),
          <div class={styles.Half}>{numbers(row, null, content.new?.line ?? 0, "+", styles.Added, "new")}{label}</div>,
        ];
      case "same":
        return [numbers(row, content.old, content.cell.line, "", "", null), label];
      case "added":
        return [numbers(row, null, content.cell.line, "+", styles.Added, null), label];
      default:
        return rowParts(row, content, false);
    }
  }

  function drawRow(row: DiffRow) {
    const split = drawnMode === "split";
    const pickable = props.picking !== undefined && row.change !== null;
    const picking = createMemo(() => (pickable && firstOfChange(row) ? props.picking : undefined));
    const line = newLineOf(row.content);
    const conflict = createMemo(() => (line === null ? null : props.conflicts?.at(line) ?? null));
    const left = createMemo(() => {
      const at = conflict();
      return at !== null && (props.conflicts?.leftOut(at) ?? false);
    });
    const marker = untrack(conflict);
    const parts = marker && MARKER_PARTS.includes(marker.part) ? labelParts(row, row.content, marker) : rowParts(row, row.content, split);

    return (
      <div
        class={[styles.Row, {
          [styles.Split]: split,
          [styles.ConflictOurs]: conflict()?.part === "ours",
          [styles.ConflictTheirs]: conflict()?.part === "theirs",
          [styles.ConflictBase]: conflict()?.part === "base",
          [styles.ConflictMarker]: MARKER_PARTS.includes(conflict()?.part ?? "ours"),
          [styles.ConflictLeft]: left(),
        }]}
        data-row={row.row}
        data-change={row.change ?? undefined}
        style={{ transform: `translateY(${props.top + row.y * LINE_HEIGHT}px)`, height: `${row.height * LINE_HEIGHT}px` }}
      >
        {parts}
        <Show when={conflict()?.part === "start" ? conflict() : null}>
          {start => <div class={styles.ConflictBar}>{props.conflicts?.bar(start().conflict)}</div>}
        </Show>
        <Show when={picking()}>
          {picking => {
            const lineIn = createMemo(() => firstIncluded(row, null));
            return (
              <button
                type="button"
                class={styles.PickButton}
                onClick={() => void withPicks(() => props.source.changePicks(row.change!), lines => picking().onPick(lines, !lineIn()))}
              >
                {lineIn() ? "Leave out" : "Put in"}
              </button>
            );
          }}
        </Show>
      </div>
    );
  }

  return (
    <div ref={root} class={styles.Body} style={{ width: `${props.width}px` }}>
      <For each={visible()}>{row => untrack(() => drawRow(row))}</For>
    </div>
  );
}

export default DiffBody;
