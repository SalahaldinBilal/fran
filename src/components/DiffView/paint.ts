import styles from "./DiffView.module.scss";
import { DiffCell } from "@core/types";
import { SyntaxToken } from "@core/helpers/git/syntax";

export type Span = { from: number, to: number };
type Layer = { from: number, to: number, class: string }[];

const SYNTAX_STYLES: Record<SyntaxToken["kind"], string> = {
  keyword: styles.Keyword,
  control: styles.Control,
  string: styles.String,
  escape: styles.Escape,
  regexp: styles.Regexp,
  number: styles.NumberToken,
  comment: styles.Comment,
  function: styles.Function,
  type: styles.Type,
  variable: styles.Variable,
  property: styles.Property,
  constant: styles.Constant,
  tag: styles.Tag,
  meta: styles.Meta,
  link: styles.Link,
  invalid: styles.Invalid,
};

// A column in the file's line becomes one in the drawn line, where tabs are wider.
function drawnColumn(cell: DiffCell, column: number): number {
  let drawn = column;
  for (const [at, extra] of cell.shifts) {
    if (at >= column) break;
    drawn += extra;
  }
  return drawn;
}

// Draws a line's text into `element`, one block per wrapped line. Each piece of text knows its column through `data-at`.
// `words` replaces the cell's own marks, in columns of the file's line, like syntax tokens.
export function paintCell(element: HTMLElement, cell: DiffCell, tokens: SyntaxToken[], selected: Span | null, words: [number, number][] | null = null) {
  const length = cell.text.length;
  const marks = words ? words.map(([from, to]): [number, number] => [drawnColumn(cell, from), drawnColumn(cell, to)]) : cell.marks;
  const layers: Layer[] = [
    tokens.map(token => ({ from: drawnColumn(cell, token.from), to: drawnColumn(cell, token.to), class: SYNTAX_STYLES[token.kind] })),
    marks.map(([from, to]) => ({ from, to, class: styles.Mark })),
    cell.odd.map(([from, to]) => ({ from, to, class: styles.Odd })),
    selected ? [{ from: selected.from, to: Math.min(selected.to, length), class: styles.Selected }] : [],
  ];

  const cuts = new Set<number>([0, length, ...cell.breaks]);
  for (const layer of layers) {
    for (const { from, to } of layer) {
      if (from < length) cuts.add(from);
      if (to < length) cuts.add(to);
    }
  }
  const edges = [...cuts].sort((a, b) => a - b);
  const breaks = new Set(cell.breaks);
  const at = layers.map(() => 0);

  const blocks: HTMLElement[] = [];
  let block = document.createElement("div");
  block.className = styles.Block;
  block.dataset.at = "0";
  blocks.push(block);
  for (let index = 0; index + 1 < edges.length; index++) {
    const from = edges[index];
    const to = edges[index + 1];
    if (breaks.has(from)) {
      block = document.createElement("div");
      block.className = styles.Block;
      block.dataset.at = String(from);
      block.style.paddingLeft = `${cell.indent}ch`;
      blocks.push(block);
    }
    let classes = "";
    layers.forEach((layer, which) => {
      while (at[which] < layer.length && layer[at[which]].to <= from) at[which]++;
      const piece = layer[at[which]];
      if (piece && piece.from <= from) classes += classes ? ` ${piece.class}` : piece.class;
    });
    const span = document.createElement("span");
    if (classes) span.className = classes;
    span.dataset.at = String(from);
    span.textContent = cell.text.slice(from, to);
    block.append(span);
  }
  // The end of a selected line shows that its line break is part of it.
  if (selected && selected.to > length) {
    const end = document.createElement("span");
    end.className = styles.Selected;
    end.textContent = " ";
    block.append(end);
  }
  if (cell.cut !== null) {
    const note = document.createElement("span");
    note.className = styles.Note;
    note.textContent = ` line cut here, ${cell.cut.toLocaleString()} bytes in total`;
    block.append(note);
  }
  if (cell.noNewline) {
    const note = document.createElement("span");
    note.className = styles.Note;
    note.textContent = " no newline at end of file";
    block.append(note);
  }
  element.replaceChildren(...blocks);
}

// The column under a point, for the cell the point is in.
export function columnAt(cell: HTMLElement, textLength: number, x: number, y: number): number {
  const position = document.caretPositionFromPoint?.(x, y);
  const legacy = position ? null : document.caretRangeFromPoint?.(x, y);
  const node = position?.offsetNode ?? legacy?.startContainer ?? null;
  const offset = position?.offset ?? legacy?.startOffset ?? 0;
  const span = node instanceof Text ? node.parentElement : null;
  if (span?.dataset.at !== undefined && cell.contains(span)) return Number(span.dataset.at) + offset;

  // Past the end of a line, or on an empty one: the end of the wrapped line at that height.
  const blocks = [...cell.children] as HTMLElement[];
  const under = blocks.findIndex(block => y < block.getBoundingClientRect().bottom);
  const block = blocks[under === -1 ? blocks.length - 1 : under];
  if (!block) return 0;
  if (x < block.getBoundingClientRect().left) return Number(block.dataset.at ?? 0);
  const next = blocks[(under === -1 ? blocks.length - 1 : under) + 1];
  return next ? Number(next.dataset.at) : textLength;
}
