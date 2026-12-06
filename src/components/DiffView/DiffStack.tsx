import styles from "./DiffStack.module.scss";
import viewStyles from "./DiffView.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, flush, onCleanup, onSettled, untrack } from "solid-js";
import { JSX } from "@solidjs/web";
import { DiffMode, DiffOptions, DiffShape, OpenedDiff, OpenedTextDiff } from "@core/types";
import { DiffSource } from "@core/helpers/git/diffSource";
import { createVirtualScroll } from "@core/helpers/virtualScroll";
import { errorMessage } from "@core/helpers/errors";
import DiffBody, { DiffBodyApi, LINE_HEIGHT, Picking } from "./DiffBody";
import { createCodeMetrics } from "./metrics";
import { firstDiffOptions } from "./DiffView";

const HEADER_HEIGHT = 34;
const FILE_GAP = 12;
const NOTE_HEIGHT = 56;
// Guessed for a file that wasn't reached yet, on top of its changed lines.
const CONTEXT_GUESS = 8;
const GUESS_WITHOUT_COUNTS = 30;
// A file that takes longer to open shows its faint lines instead of holding the screen back.
const READY_WAIT_MS = 1000;

// Resolves once a file can draw these rows of its own.
type Readiness = (first: number, last: number) => Promise<void>;

export type StackedFile = {
  key: string,
  // Goes up when the file changed, so it's opened again. Its height is kept meanwhile.
  version?: number,
  path: string,
  // Added and removed lines, when they've been counted.
  changed: number | null,
  open: (options: DiffOptions) => Promise<{ opened: OpenedDiff, source: DiffSource | null }>,
  picking?: Picking,
};

export type DiffStackProps = {
  files: StackedFile[],
  mode: DiffMode,
  wrap: boolean,
  tab: number,
  header: (file: StackedFile) => JSX.Element,
  onReady?: (api: { showFile: (key: string) => void }) => void,
};

type Loaded = { opened: OpenedDiff, source: DiffSource | null };

function idOf(file: StackedFile): string {
  return `${file.key}|${file.version ?? 0}`;
}

function noteFor(opened: Exclude<OpenedDiff, { kind: "text" }>): string {
  switch (opened.kind) {
    case "binary": return "Binary file, not shown as text";
    case "tooLarge": return "Too large to show";
    case "submodule": return "Submodule";
  }
}

// All files under each other in one scroll. Only the ones near the screen are open.
function DiffStack(props: DiffStackProps) {
  let viewport!: HTMLDivElement;
  const metrics = createCodeMetrics();
  // Measured heights by file, kept after the file scrolls away.
  const [heights, setHeights] = createSignal<ReadonlyMap<string, number>>(new Map());
  const [widest, setWidest] = createSignal(0);
  const [activeFile, setActiveFile] = createSignal<string | null>(null);
  let activeApi: DiffBodyApi | undefined;

  function guess(file: StackedFile): number {
    return (file.changed === null ? GUESS_WITHOUT_COUNTS : Math.max(1, file.changed) + CONTEXT_GUESS) * LINE_HEIGHT;
  }

  const places = createMemo(() => {
    const known = heights();
    let top = 0;
    const tops = props.files.map(file => {
      const place = { file, top, height: known.get(file.key) ?? guess(file) };
      top += HEADER_HEIGHT + place.height + FILE_GAP;
      return place;
    });
    return { tops, total: Math.max(0, top - FILE_GAP), byKey: new Map(tops.map(place => [place.file.key, place])) };
  });
  const total = createMemo(() => places().total);
  const scroll = createVirtualScroll(total);
  type Places = ReturnType<typeof places>;
  // What's drawn: a place and the file heights it was worked out with, since files measured meanwhile move the ones
  // below them. It follows the scroll position once the files there can draw their rows, so nothing goes blank.
  const [shown, setShown] = createSignal<{ position: number, places: Places }>({ position: 0, places: untrack(places) }, { ownedWrite: true });
  const drawn = createMemo(() => shown().position);
  const drawnPlaces = createMemo(() => shown().places);

  function filesBetween(layout: Places, from: number, to: number): StackedFile[] {
    const all = layout.tops;
    let low = 0;
    let high = all.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      const place = all[middle];
      if (place.top + HEADER_HEIGHT + place.height < from) low = middle + 1;
      else high = middle;
    }
    const found: StackedFile[] = [];
    for (let index = low; index < all.length && all[index].top < to; index++) found.push(all[index].file);
    return found;
  }

  type Target = { position: number, height: number, places: Places };
  // The place being made ready, whose files stay open until it's drawn.
  const [target, setTarget] = createSignal<Target | null>(null, { ownedWrite: true });

  // Around what's drawn and around the target, so the files there open before they're drawn.
  const near = createMemo(() => {
    const margin = scroll.size().height;
    const around = (layout: Places, position: number) => filesBetween(layout, position - margin, position + scroll.size().height + margin);
    const keys = new Set<string>();
    const order = new Map(places().tops.map((place, index) => [place.file.key, index]));
    const next = target();
    return [...around(drawnPlaces(), drawn()), ...(next ? around(next.places, next.position) : [])]
      .filter(file => !keys.has(idOf(file)) && keys.add(idOf(file)))
      .sort((a, b) => (order.get(a.key) ?? 0) - (order.get(b.key) ?? 0));
  });

  const readiness = new Map<string, Readiness>();
  const mounting = new Map<string, (() => void)[]>();

  function readyAt(key: string, first: number, last: number): Promise<void> {
    const ready = readiness.get(key);
    if (ready) return ready(first, last);
    return new Promise<void>(resolve => mounting.set(key, [...(mounting.get(key) ?? []), resolve])).then(() => readyAt(key, first, last));
  }

  function setReadiness(key: string, ready: Readiness) {
    readiness.set(key, ready);
    for (const resolve of mounting.get(key) ?? []) resolve();
    mounting.delete(key);
  }

  // Places asked for while one is being made ready wait, and only the newest of them is drawn next.
  let latest: Target | null = null;
  let drawing = false;

  function ready(next: Target): Promise<unknown> {
    const files = filesBetween(next.places, next.position, next.position + next.height).map(file => {
      const start = (next.places.byKey.get(file.key)?.top ?? 0) + HEADER_HEIGHT;
      const first = Math.max(0, Math.floor((next.position - start) / LINE_HEIGHT));
      const last = Math.max(first, Math.ceil((next.position + next.height - start) / LINE_HEIGHT) + 1);
      return readyAt(idOf(file), first, last).catch(() => undefined);
    });
    const waited = new Promise<void>(resolve => setTimeout(resolve, READY_WAIT_MS));
    return Promise.race([Promise.all(files), waited]);
  }

  async function drawLatest() {
    drawing = true;
    while (latest) {
      const next = latest;
      latest = null;
      flush(() => setTarget(next));
      await ready(next);
      flush(() => {
        setShown({ position: next.position, places: next.places });
        setTarget(null);
      });
    }
    drawing = false;
  }

  createEffect(() => [scroll.position(), scroll.size().height, places()] as const, ([position, height, layout]) => {
    queueMicrotask(() => {
      latest = { position, height, places: layout };
      if (!drawing) void drawLatest();
    });
  });

  const overflow = createMemo(() => (props.wrap ? 0 : Math.max(0, widest() - scroll.size().width)));

  // The file at the top stays where it is when one above it turns out taller or shorter than guessed.
  function setHeight(file: StackedFile, height: number) {
    const place = untrack(places).byKey.get(file.key);
    if (!place || (place.height === height && untrack(heights).has(file.key))) return;
    const above = place.top + HEADER_HEIGHT + place.height <= untrack(scroll.position);
    const change = height - place.height;
    flush(() => setHeights(known => new Map(known).set(file.key, height)));
    if (above) scroll.keepInPlace(change);
  }

  onSettled(() => {
    props.onReady?.({
      showFile(key) {
        const place = untrack(places).byKey.get(key);
        if (place) scroll.scrollTo(place.top);
      },
    });
    return scroll.attach(viewport);
  });

  function onKeyDown(event: KeyboardEvent) {
    const command = event.ctrlKey || event.metaKey;
    const page = scroll.size().height - HEADER_HEIGHT - LINE_HEIGHT;
    if (command && event.key.toLowerCase() === "c") void activeApi?.copy();
    else if (command && event.key.toLowerCase() === "a") activeApi?.selectAll();
    else if (event.key === "Escape" && activeApi?.hasSelection()) activeApi.clearSelection();
    else if (event.key === "ArrowDown") scroll.scrollBy(LINE_HEIGHT * 2);
    else if (event.key === "ArrowUp") scroll.scrollBy(-LINE_HEIGHT * 2);
    else if (event.key === "PageDown") scroll.scrollBy(page);
    else if (event.key === "PageUp") scroll.scrollBy(-page);
    else if (event.key === "Home") scroll.scrollTo(0);
    else if (event.key === "End") scroll.scrollTo(total());
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  function TextDiff(text: { file: StackedFile, opened: OpenedTextDiff, source: DiffSource, top: number, onApi: (api: DiffBodyApi) => void }) {
    const [shape, setShape] = createSignal<DiffShape>(untrack(() => text.opened.shape));
    const digits = createMemo(() => String(Math.max(text.opened.oldLines, text.opened.newLines)).length);
    const layout = createMemo(() => metrics.layout(scroll.size().width, digits(), props.mode));
    const options = createMemo<DiffOptions>(() => ({
      ...firstDiffOptions(props.mode, props.tab),
      wrap: props.wrap && scroll.size().width > 0 ? layout().columns : null,
    }));
    const from = createMemo(() => Math.max(0, Math.floor((drawn() - text.top) / LINE_HEIGHT)));
    const to = createMemo(() => Math.max(0, Math.min(shape().height, Math.ceil((drawn() + scroll.size().height - text.top) / LINE_HEIGHT) + 1)));
    let api: DiffBodyApi | undefined;

    const neededWidth = createMemo(() => scroll.size().width + (shape().columns - layout().columns) * metrics.charWidth());

    createEffect(() => [text.file, shape().height, neededWidth()] as const, ([file, height, width]) => {
      queueMicrotask(() => {
        setHeight(file, height * LINE_HEIGHT);
        setWidest(known => Math.max(known, width));
      });
    });

    const isActive = createMemo(() => activeFile() === text.file.key);
    createEffect(isActive, active => {
      if (!active) queueMicrotask(() => api?.clearSelection());
    });

    return (
      <DiffBody
        source={text.source}
        opened={text.opened}
        path={text.file.path}
        options={options()}
        shape={shape()}
        from={from()}
        to={to()}
        top={text.top - drawn()}
        width={scroll.size().width}
        shift={scroll.left()}
        digits={digits()}
        picking={text.file.picking}
        onShape={setShape}
        onScrollBy={scroll.scrollBy}
        onFocus={() => {
          viewport.focus({ preventScroll: true });
          activeApi = api;
          setActiveFile(text.file.key);
        }}
        onReady={ready => {
          api = ready;
          text.onApi(ready);
        }}
      />
    );
  }

  function File(stacked: { file: StackedFile }) {
    const [loaded, setLoaded] = createSignal<Loaded | null>(null, { ownedWrite: true });
    const [failure, setFailure] = createSignal<unknown>(null, { ownedWrite: true });
    const place = createMemo(() => drawnPlaces().byKey.get(stacked.file.key));
    const top = createMemo(() => place()?.top ?? 0);
    const bottom = createMemo(() => top() + HEADER_HEIGHT + (place()?.height ?? 0));
    // The header stays at the top of the screen while its file is on it.
    const headerTop = createMemo(() => Math.max(top(), Math.min(drawn(), bottom() - HEADER_HEIGHT)));
    const bodyTop = createMemo(() => top() + HEADER_HEIGHT - drawn());
    // Faint lines where rows haven't arrived yet, only as tall as needed around the screen.
    const pending = createMemo(() => {
      const from = Math.max(top() + HEADER_HEIGHT, drawn() - scroll.size().height);
      const aligned = from - ((from - top() - HEADER_HEIGHT) % LINE_HEIGHT);
      const to = Math.min(bottom(), drawn() + scroll.size().height * 2);
      return { top: aligned - drawn(), height: Math.max(0, to - aligned) };
    });
    const text = createMemo(() => {
      const current = loaded();
      return current?.opened.kind === "text" && current.source ? { opened: current.opened, source: current.source } : null;
    });
    const note = createMemo(() => {
      const current = loaded()?.opened;
      return current && current.kind !== "text" ? noteFor(current) : null;
    });
    let gone = false;
    let opened!: () => void;
    const loading = new Promise<void>(resolve => {
      opened = resolve;
    });
    let gotApi!: (api: DiffBodyApi) => void;
    const bodyApi = new Promise<DiffBodyApi>(resolve => {
      gotApi = resolve;
    });

    const key = untrack(() => idOf(stacked.file));
    setReadiness(key, async (first, last) => {
      await loading;
      // Not drawn after all, so the file's next turn on screen is waited for.
      if (gone) return readyAt(key, first, last);
      if (!untrack(text)) return;
      const api = await bodyApi;
      if (!api.has(first, last)) await api.prepare(first, last);
    });

    async function load(file: StackedFile, options: DiffOptions) {
      try {
        const result = await file.open(options);
        if (gone) void result.source?.close().catch(() => undefined);
        else {
          setLoaded(result);
          if (result.opened.kind !== "text") setHeight(file, NOTE_HEIGHT);
        }
      } catch (error) {
        if (gone) return;
        setFailure(() => error);
        setHeight(file, NOTE_HEIGHT);
      } finally {
        opened();
      }
    }

    onSettled(() => {
      const file = stacked.file;
      const options = firstDiffOptions(props.mode, props.tab);
      queueMicrotask(() => void load(file, options));
    });

    onCleanup(() => {
      gone = true;
      readiness.delete(key);
      void untrack(loaded)?.source?.close().catch(() => undefined);
    });

    return (
      <>
        <Show when={failure() === null && note() === null}>
          <div class={styles.Pending} style={{ transform: `translateY(${pending().top}px)`, height: `${pending().height}px`, width: `${scroll.size().width}px` }} />
        </Show>
        <div class={styles.Header} style={{ transform: `translateY(${headerTop() - drawn()}px)`, width: `${scroll.size().width}px` }}>
          {props.header(stacked.file)}
        </div>
        <Switch>
          <Match when={text()}>
            {diff => <TextDiff file={stacked.file} opened={diff().opened} source={diff().source} top={top() + HEADER_HEIGHT} onApi={gotApi} />}
          </Match>
          <Match when={failure()}>
            <div class={styles.Note} style={{ transform: `translateY(${bodyTop()}px)`, width: `${scroll.size().width}px` }}>{errorMessage(failure())}</div>
          </Match>
          <Match when={note()}>
            <div class={styles.Note} style={{ transform: `translateY(${bodyTop()}px)`, width: `${scroll.size().width}px` }}>{note()}</div>
          </Match>
        </Switch>
      </>
    );
  }

  return (
    <div ref={viewport} class={viewStyles.Viewport} data-diff-viewport tabindex="0" onKeyDown={onKeyDown}>
      <div class={viewStyles.Canvas} style={{ height: `${scroll.canvasHeight()}px`, width: overflow() > 0 ? `calc(100% + ${overflow()}px)` : "100%" }}>
        <Show when={props.files.length > 0} fallback={<div class={styles.Empty}>No changes</div>}>
          <div class={styles.Files} style={{ width: `${scroll.size().width}px`, height: `${scroll.size().height}px` }}>
            <For each={near()} keyed={file => idOf(file)}>{file => <File file={file()} />}</For>
          </div>
        </Show>
      </div>
    </div>
  );
}

export default DiffStack;
