// Fuzzy search. Every word of the query has to be found in the text, in any order. A word is found when its letters
// appear in order, with anything between them. Case and accents don't count. Positions count characters, not UTF-16
// units, the same as Rust's `Snapshot::matching`, which decides which files match.
export type FuzzyMatch = { score: number, positions: number[] };

// How a word was found, best first.
const WHOLE_AT_WORD_START = 3000;
const WORD_STARTS = 2000;
const WHOLE = 1000;
const SCATTERED = 0;
const MOST_BACKTRACKS = 200;

type Prepared = { chars: string[], folded: string[], starts: boolean[], nextStart: number[] };

function fold(character: string): string {
  if (character.length === 1 && character.charCodeAt(0) < 128) return character.toLowerCase();
  const base = character.normalize("NFD").replace(/\p{M}+/gu, "");
  return (Array.from(base)[0] ?? character).toLowerCase();
}

function isLetterOrDigit(character: string): boolean {
  return /[\p{L}\p{N}]/u.test(character);
}

function isUpper(character: string | undefined): boolean {
  return character !== undefined && character !== character.toLowerCase();
}

function isLower(character: string | undefined): boolean {
  return character !== undefined && character !== character.toUpperCase();
}

// Where a word starts: the first character, after anything that isn't a letter or digit, a capital after a small
// letter, the last capital of a run that a small letter follows (the S of "FService"), and where letters and digits meet.
function prepare(text: string): Prepared {
  const chars = Array.from(text);
  const folded = chars.map(fold);
  const starts = chars.map((character, index) => {
    if (!isLetterOrDigit(character)) return false;
    if (index === 0) return true;
    const before = chars[index - 1];
    if (!isLetterOrDigit(before)) return true;
    if (isUpper(character) && (isLower(before) || (isUpper(before) && isLower(chars[index + 1])))) return true;
    return /\p{N}/u.test(before) !== /\p{N}/u.test(character);
  });
  const nextStart = new Array<number>(chars.length);
  let next = chars.length;
  for (let index = chars.length - 1; index >= 0; index--) {
    nextStart[index] = next;
    if (starts[index]) next = index;
  }
  return { chars, folded, starts, nextStart };
}

export function queryWords(query: string): string[][] {
  return query.trim().split(/\s+/).filter(Boolean).map(word => Array.from(word).map(fold));
}

// Letters in order, the first one found each time.
function scattered(word: string[], target: Prepared, from: number): number[] | null {
  const positions: number[] = [];
  for (let index = from; index < target.folded.length && positions.length < word.length; index++) {
    if (target.folded[index] === word[positions.length]) positions.push(index);
  }
  return positions.length === word.length ? positions : null;
}

// Each letter starts a word or comes right after the letter before it, like "fsp" in "FServiceProvider".
function atWordStarts(word: string[], target: Prepared): number[] | null {
  const positions: number[] = [];
  let index = target.starts.indexOf(true);
  let backtracks = 0;
  while (positions.length < word.length) {
    if (index < 0 || index >= target.folded.length) {
      if (positions.length === 0 || ++backtracks > MOST_BACKTRACKS) return null;
      index = target.nextStart[positions.pop()!];
      continue;
    }
    if (target.folded[index] === word[positions.length]) {
      // The next letter may continue this run. If it doesn't, the branch below jumps to the next word start.
      positions.push(index);
      index += 1;
    } else {
      index = target.nextStart[index];
    }
  }
  return positions;
}

// The whole word in one run, preferring a run that starts a word.
function whole(word: string[], target: Prepared): { positions: number[], atStart: boolean } | null {
  let found = -1;
  for (let start = 0; start + word.length <= target.folded.length; start++) {
    if (!word.every((letter, offset) => target.folded[start + offset] === letter)) continue;
    if (target.starts[start]) return { positions: word.map((_, offset) => start + offset), atStart: true };
    if (found < 0) found = start;
  }
  return found < 0 ? null : { positions: word.map((_, offset) => found + offset), atStart: false };
}

function penalty(positions: number[], length: number): number {
  let breaks = 0;
  for (let at = 1; at < positions.length; at++) if (positions[at] !== positions[at - 1] + 1) breaks += 1;
  const spread = positions[positions.length - 1] - positions[0] + 1 - positions.length;
  return positions[0] + breaks * 12 + spread + length * 0.1;
}

function matchWord(word: string[], target: Prepared): FuzzyMatch | null {
  if (!scattered(word, target, 0)) return null;
  const length = target.chars.length;
  const run = whole(word, target);
  if (run?.atStart) return { score: WHOLE_AT_WORD_START - penalty(run.positions, length), positions: run.positions };
  const starts = atWordStarts(word, target);
  if (starts) return { score: WORD_STARTS - penalty(starts, length), positions: starts };
  if (run) return { score: WHOLE - penalty(run.positions, length), positions: run.positions };
  const loose = scattered(word, target, 0)!;
  return { score: SCATTERED - penalty(loose, length), positions: loose };
}

// Null when a word isn't found. Higher scores are better.
export function fuzzyMatch(query: string, text: string): FuzzyMatch | null {
  const words = queryWords(query);
  if (words.length === 0) return { score: 0, positions: [] };
  const target = prepare(text);
  const marked = new Set<number>();
  let score = 0;
  let lastStart = -1;
  for (const word of words) {
    const found = matchWord(word, target);
    if (!found) return null;
    score += found.score / words.length;
    // Words typed in the order they appear in the text rank higher.
    if (found.positions[0] < lastStart) score -= (lastStart - found.positions[0]) * 2;
    lastStart = found.positions[0];
    for (const position of found.positions) marked.add(position);
  }
  return { score, positions: [...marked].sort((a, b) => a - b) };
}

// Items that match, best first. Items that score the same keep their order.
export function fuzzyFilter<T>(query: string, items: readonly T[], text: (item: T) => string): T[] {
  if (queryWords(query).length === 0) return [...items];
  const scored: { item: T, score: number, order: number }[] = [];
  items.forEach((item, order) => {
    const found = fuzzyMatch(query, text(item));
    if (found) scored.push({ item, score: found.score, order });
  });
  scored.sort((a, b) => b.score - a.score || a.order - b.order);
  return scored.map(entry => entry.item);
}
