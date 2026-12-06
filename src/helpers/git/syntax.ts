import { createSignal } from "solid-js";
import { DiffSide, OpenedTextDiff } from "@core/types";
import { DiffSource } from "./diffSource";
import { SYNTAX_CLASSES, SyntaxClass, SyntaxReply, SyntaxRequest } from "./syntaxTypes";

// Past this a file is colored in pieces around what's on screen. Until the worker has parsed it whole, a piece can't
// know it starts inside a comment, so the pieces are colored again from the whole file once it's there.
const WHOLE_FILE_BYTES = 2 * 1024 * 1024;
const PIECE_LINES = 2000;
const PIECES_KEPT = 24;

export type SyntaxToken = { from: number, to: number, kind: SyntaxClass };

type Asked = Exclude<SyntaxRequest, { kind: "drop" }>;
type WithoutId<T> = T extends unknown ? Omit<T, "id"> : never;

let worker: Worker | undefined;
let nextId = 1;
let nextKey = 1;
const waiting = new Map<number, (reply: SyntaxReply) => void>();

function theWorker(): Worker {
  if (!worker) {
    worker = new Worker(new URL("../../workers/syntax.worker.ts", import.meta.url), { type: "module" });
    worker.addEventListener("message", (event: MessageEvent<SyntaxReply>) => {
      waiting.get(event.data.id)?.(event.data);
      waiting.delete(event.data.id);
    });
  }
  return worker;
}

function ask(asked: WithoutId<Asked>, transfer: Transferable[] = []): Promise<SyntaxReply> {
  const request = { ...asked, id: nextId++ } as Asked;
  const reply = new Promise<SyntaxReply>(resolve => waiting.set(request.id, resolve));
  theWorker().postMessage(request, transfer);
  return reply;
}

type Piece = { first: number, reply: SyntaxReply };

export type DiffSyntax = {
  // Asks for the colors when they aren't there yet, and updates whoever reads them once they are.
  line: (side: DiffSide, line: number) => SyntaxToken[],
  stop: () => void,
};

const NO_TOKENS: SyntaxToken[] = [];

export function createDiffSyntax(source: DiffSource, opened: OpenedTextDiff, path: string): DiffSyntax {
  const pieces = new Map<string, Piece | "loading">();
  const lines = new Map<string, SyntaxToken[]>();
  const [version, setVersion] = createSignal(0, { ownedWrite: true });
  let stopped = false;
  // A large side's key in the worker, once it's asked to parse it whole, and whether that's done.
  const whole = new Map<DiffSide, { key: string, kept: boolean }>();

  function forgetSide(side: DiffSide) {
    for (const key of [...pieces.keys()]) if (key.startsWith(side)) pieces.delete(key);
    for (const key of [...lines.keys()]) if (key.startsWith(side)) lines.delete(key);
  }

  async function keepWhole(side: DiffSide) {
    const key = `${nextKey++}`;
    whole.set(side, { key, kept: false });
    try {
      const total = side === "old" ? opened.oldLines : opened.newLines;
      const bytes = await source.lines(side, 0, total);
      if (stopped) return;
      const reply = await ask({ kind: "keep", key, filename: path, bytes }, [bytes]);
      if (stopped || reply.missing) return;
      whole.set(side, { key, kept: true });
      forgetSide(side);
      setVersion(value => value + 1);
    } catch {
      // The pieces keep the colors they have.
    }
  }

  function pieceOf(side: DiffSide, line: number): [first: number, last: number] {
    const total = side === "old" ? opened.oldLines : opened.newLines;
    const bytes = side === "old" ? opened.oldBytes : opened.newBytes;
    if (bytes <= WHOLE_FILE_BYTES) return [0, total];
    const first = Math.floor(line / PIECE_LINES) * PIECE_LINES;
    return [first, Math.min(total, first + PIECE_LINES)];
  }

  async function load(key: string, side: DiffSide, first: number, last: number) {
    pieces.set(key, "loading");
    try {
      const kept = whole.get(side);
      let reply = kept?.kept ? await ask({ kind: "lines", key: kept.key, first, last }) : null;
      if (stopped) return;
      if (!reply || reply.missing) {
        // Kept files make room for newer ones, so this one stays colored a piece at a time.
        if (kept && reply?.missing) whole.set(side, { key: kept.key, kept: false });
        const bytes = await source.lines(side, first, last);
        if (stopped) return;
        reply = await ask({ kind: "color", filename: path, bytes }, [bytes]);
        if (stopped) return;
        // The whole file arrived meanwhile, and this piece is colored from it instead.
        if (whole.get(side)?.kept) {
          pieces.delete(key);
          setVersion(value => value + 1);
          return;
        }
      }
      // Scrolling through a huge file would otherwise keep the colors of all of it.
      if (pieces.size > PIECES_KEPT) {
        pieces.clear();
        lines.clear();
      }
      pieces.set(key, { first, reply });
      if (reply.tokens.length > 0) setVersion(value => value + 1);
    } catch {
      // Without colors the diff is still all there.
    }
  }

  function line(side: DiffSide, line: number): SyntaxToken[] {
    version();
    const [first, last] = pieceOf(side, line);
    const key = `${side}${first}`;
    const piece = pieces.get(key);
    if (!piece) {
      if (!stopped) queueMicrotask(() => {
        if (!pieces.has(key)) void load(key, side, first, last);
        if (first > 0 || last < (side === "old" ? opened.oldLines : opened.newLines)) {
          if (!whole.has(side)) void keepWhole(side);
        }
      });
      return NO_TOKENS;
    }
    if (piece === "loading" || piece.reply.starts.length === 0) return NO_TOKENS;

    const lineKey = `${side}${line}`;
    const known = lines.get(lineKey);
    if (known) return known;
    const { starts, tokens } = piece.reply;
    const found: SyntaxToken[] = [];
    for (let token = starts[line - piece.first]; token < (starts[line - piece.first + 1] ?? 0); token++) {
      found.push({ from: tokens[token * 3], to: tokens[token * 3 + 1], kind: SYNTAX_CLASSES[tokens[token * 3 + 2]] });
    }
    lines.set(lineKey, found);
    return found;
  }

  function stop() {
    stopped = true;
    pieces.clear();
    lines.clear();
    for (const { key } of whole.values()) theWorker().postMessage({ kind: "drop", key } satisfies SyntaxRequest);
    whole.clear();
  }

  return { line, stop };
}
