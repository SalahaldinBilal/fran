import { ConflictBlock } from "@core/types";

export type Columns = [from: number, to: number][];

// Fewer words in common than this, of the longer line, and marking parts would only be noise. Like the engine's.
const LEAST_IN_COMMON = 0.35;
const LONGEST = 1000;

function kind(char: string): number {
  if (/[\p{L}\p{N}_]/u.test(char)) return 0;
  return char === " " || char === "\t" ? 1 : 2;
}

// Words, runs of spaces, and each punctuation character on its own, with where each starts.
function words(line: string): { text: string, at: number }[] {
  const found: { text: string, at: number }[] = [];
  let at = 0;
  while (at < line.length) {
    const first = kind(line[at]);
    let end = at + 1;
    if (first !== 2) while (end < line.length && kind(line[end]) === first) end++;
    found.push({ text: line.slice(at, end), at });
    at = end;
  }
  return found;
}

// Past this many cells a full table is too slow, and the stretch is split at items found once on each side first.
const MOST_CELLS = 250_000;

// Which items of `a` and `b` are in their longest common sequence, or close to it for long stretches.
function common<T>(a: T[], b: T[]): { inA: boolean[], inB: boolean[] } {
  const inA = new Array<boolean>(a.length).fill(false);
  const inB = new Array<boolean>(b.length).fill(false);

  function pair(i: number, j: number) {
    inA[i] = true;
    inB[j] = true;
  }

  function table(aStart: number, aEnd: number, bStart: number, bEnd: number) {
    const rows = aEnd - aStart;
    const width = bEnd - bStart + 1;
    const lengths = new Uint32Array((rows + 1) * width);
    for (let i = rows - 1; i >= 0; i--) {
      for (let j = width - 2; j >= 0; j--) {
        lengths[i * width + j] = a[aStart + i] === b[bStart + j]
          ? lengths[(i + 1) * width + j + 1] + 1
          : Math.max(lengths[(i + 1) * width + j], lengths[i * width + j + 1]);
      }
    }
    let i = 0;
    let j = 0;
    while (i < rows && j < width - 1) {
      if (a[aStart + i] === b[bStart + j]) {
        pair(aStart + i, bStart + j);
        i++;
        j++;
      } else if (lengths[(i + 1) * width + j] >= lengths[i * width + j + 1]) {
        i++;
      } else {
        j++;
      }
    }
  }

  // Items found once in each stretch, kept in an order both sides agree on (the longest increasing run by place in `b`).
  function anchors(aStart: number, aEnd: number, bStart: number, bEnd: number): [number, number][] {
    const seen = new Map<T, { a: number, b: number, inA: number, inB: number }>();
    for (let i = aStart; i < aEnd; i++) {
      const found = seen.get(a[i]);
      if (found) found.inA++;
      else seen.set(a[i], { a: i, b: -1, inA: 1, inB: 0 });
    }
    for (let j = bStart; j < bEnd; j++) {
      const found = seen.get(b[j]);
      if (!found) continue;
      found.inB++;
      found.b = j;
    }
    const pairs = [...seen.values()].filter(item => item.inA === 1 && item.inB === 1).map(item => [item.a, item.b] as [number, number]);
    pairs.sort((x, y) => x[0] - y[0]);
    const tails: number[] = [];
    const back = new Array<number>(pairs.length).fill(-1);
    pairs.forEach(([, j], index) => {
      let low = 0;
      let high = tails.length;
      while (low < high) {
        const middle = (low + high) >> 1;
        if (pairs[tails[middle]][1] < j) low = middle + 1;
        else high = middle;
      }
      if (low > 0) back[index] = tails[low - 1];
      tails[low] = index;
    });
    const run: [number, number][] = [];
    for (let index = tails.length > 0 ? tails[tails.length - 1] : -1; index >= 0; index = back[index]) run.push(pairs[index]);
    return run.reverse();
  }

  function match(aStart: number, aEnd: number, bStart: number, bEnd: number) {
    while (aStart < aEnd && bStart < bEnd && a[aStart] === b[bStart]) pair(aStart++, bStart++);
    while (aStart < aEnd && bStart < bEnd && a[aEnd - 1] === b[bEnd - 1]) pair(--aEnd, --bEnd);
    if (aStart === aEnd || bStart === bEnd) return;
    if ((aEnd - aStart) * (bEnd - bStart) <= MOST_CELLS) {
      table(aStart, aEnd, bStart, bEnd);
      return;
    }
    const found = anchors(aStart, aEnd, bStart, bEnd);
    if (found.length === 0) {
      // Nothing is found once on each side (braces, blank lines), so both halves are compared on their own.
      const aMiddle = (aStart + aEnd) >> 1;
      const bMiddle = (bStart + bEnd) >> 1;
      match(aStart, aMiddle, bStart, bMiddle);
      match(aMiddle, aEnd, bMiddle, bEnd);
      return;
    }
    let i = aStart;
    let j = bStart;
    for (const [anchorA, anchorB] of found) {
      match(i, anchorA, j, anchorB);
      pair(anchorA, anchorB);
      i = anchorA + 1;
      j = anchorB + 1;
    }
    match(i, aEnd, j, bEnd);
  }

  match(0, a.length, 0, b.length);
  return { inA, inB };
}

// The columns of `line` that differ from `other`. Null when they have too little in common to say.
function changedIn(line: string, other: string): Columns | null {
  if (line.length > LONGEST || other.length > LONGEST) return null;
  const mine = words(line);
  const theirs = words(other);
  const { inA } = common(mine.map(word => word.text), theirs.map(word => word.text));
  const kept = mine.reduce((sum, word, index) => sum + (inA[index] ? word.text.length : 0), 0);
  if (kept < LEAST_IN_COMMON * Math.max(line.length, other.length)) return null;
  const marks: Columns = [];
  mine.forEach((word, index) => {
    if (inA[index] || word.text.trim() === "") return;
    const last = marks[marks.length - 1];
    if (last && last[1] === word.at) last[1] = word.at + word.text.length;
    else marks.push([word.at, word.at + word.text.length]);
  });
  return marks;
}

function splitLines(text: string): string[] {
  if (text === "") return [];
  const lines = text.split("\n");
  if (text.endsWith("\n")) lines.pop();
  return lines.map(line => line.replace(/\r$/, ""));
}

// For each line of `side`, what changed compared with `against`: lines both have stay unmarked, a changed line gets
// its changed words, a line `against` has nothing like gets marked whole.
function sideMarks(side: string[], against: string[]): Columns[] {
  const { inA, inB } = common(side, against);
  const marks: Columns[] = side.map(() => []);
  let i = 0;
  let j = 0;
  while (i < side.length) {
    if (inA[i] && j < against.length && inB[j]) {
      i++;
      j++;
    } else if (!inA[i] && j < against.length && !inB[j]) {
      marks[i] = changedIn(side[i], against[j]) ?? [[0, side[i].length]];
      i++;
      j++;
    } else if (!inA[i]) {
      marks[i] = [[0, side[i].length]];
      i++;
    } else if (j < against.length) {
      j++;
    } else {
      break;
    }
  }
  return marks;
}

// The changed words of every line inside a conflict, by line of the file counted from 0. Each side is compared with
// the lines from before both, or with the other side when git didn't write those.
export function conflictWords(blocks: ConflictBlock[]): Map<number, Columns> {
  const found = new Map<number, Columns>();
  let line = 0;
  for (const block of blocks) {
    if (block.kind === "same") {
      line += splitLines(block.text).length;
      continue;
    }
    const ours = splitLines(block.ours);
    const theirs = splitLines(block.theirs);
    const base = block.base === null ? null : splitLines(block.base);
    line += 1;
    sideMarks(ours, base ?? theirs).forEach((marks, index) => found.set(line + index, marks));
    line += ours.length;
    if (base) line += 1 + base.length;
    line += 1;
    sideMarks(theirs, base ?? ours).forEach((marks, index) => found.set(line + index, marks));
    line += theirs.length + 1;
  }
  return found;
}
