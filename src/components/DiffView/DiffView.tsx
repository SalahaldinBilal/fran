import styles from "./DiffView.module.scss";
import { For, Show, createEffect, createMemo, createSignal, flush, onSettled, untrack } from "solid-js";
import { DiffMode, DiffOptions, DiffShape, OpenedTextDiff } from "@core/types";
import { DiffSource } from "@core/helpers/git/diffSource";
import { MenuItem } from "@core/states/contextMenuState";
import { createVirtualScroll } from "@core/helpers/virtualScroll";
import DiffBody, { ConflictMarks, DiffBodyApi, LINE_HEIGHT, Picking, SelectedLines } from "./DiffBody";
import { createCodeMetrics } from "./metrics";

const CONTEXT = 3;

export type DiffViewProps = {
  source: DiffSource,
  opened: OpenedTextDiff,
  path: string,
  mode: DiffMode,
  wrap: boolean,
  tab: number,
  picking?: Picking,
  conflicts?: ConflictMarks,
  lineMenu?: (line: number, old: number | null, selected: SelectedLines | null) => MenuItem[],
  // Where to start, for a diff opened again after it changed.
  startAt?: number,
  onScrolled?: (position: number) => void,
};

// The options a diff is opened with, before it's known how wide it will be.
export function firstDiffOptions(mode: DiffMode, tab: number): DiffOptions {
  return { mode, context: CONTEXT, tab, wrap: null };
}

function DiffView(props: DiffViewProps) {
  let viewport!: HTMLDivElement;
  let api: DiffBodyApi | undefined;
  const metrics = createCodeMetrics();
  const [shape, setShape] = createSignal<DiffShape>(untrack(() => props.opened.shape));
  const height = createMemo(() => shape().height * LINE_HEIGHT);
  const scroll = createVirtualScroll(height);

  const digits = createMemo(() => String(Math.max(props.opened.oldLines, props.opened.newLines)).length);
  const layout = createMemo(() => metrics.layout(scroll.size().width, digits(), props.mode));
  const options = createMemo<DiffOptions>(() => ({
    mode: props.mode,
    context: CONTEXT,
    tab: props.tab,
    // Until the width is known the diff stays as it was opened.
    wrap: props.wrap && scroll.size().width > 0 ? layout().columns : null,
  }));
  const overflow = createMemo(() => (props.wrap ? 0 : Math.max(0, shape().columns - layout().columns) * metrics.charWidth()));
  // What's drawn. It follows the scroll position as soon as the rows there are loaded, so nothing is ever blank.
  const [drawn, setDrawn] = createSignal(0, { ownedWrite: true });
  const from = createMemo(() => Math.floor(drawn() / LINE_HEIGHT));
  const to = createMemo(() => Math.min(shape().height, Math.ceil((drawn() + scroll.size().height) / LINE_HEIGHT) + 1));
  let wanted = 0;
  let arrived = 0;

  async function draw(position: number, height: number, total: number) {
    const request = ++wanted;
    const first = Math.floor(position / LINE_HEIGHT);
    const last = Math.min(total, Math.ceil((position + height) / LINE_HEIGHT) + 1);
    if (api && !api.has(first, last) && !await api.prepare(first, last)) {
      // The layout changed meanwhile, or loading failed and said so. Show what there is.
      if (request !== wanted) return;
    }
    if (request < arrived) return;
    arrived = request;
    flush(() => setDrawn(position));
  }

  createEffect(() => [scroll.position(), scroll.size().height, shape().height] as const, ([position, visible, total]) => {
    queueMicrotask(() => void draw(position, visible, total));
  });

  onSettled(() => {
    const detach = scroll.attach(viewport);
    const startAt = props.startAt;
    // After the size is measured, which attach queues too.
    if (startAt) queueMicrotask(() => scroll.scrollTo(startAt));
    return detach;
  });

  createEffect(() => [scroll.position(), props.onScrolled] as const, ([position, onScrolled]) => {
    onScrolled?.(position);
  });

  createEffect(() => props.wrap, wrapped => {
    if (wrapped) viewport.scrollLeft = 0;
  });

  // Where each conflict is drawn, asked again when the layout changes.
  const [conflictTops, setConflictTops] = createSignal<(number | null)[]>([], { ownedWrite: true });
  createEffect(() => ({ starts: props.conflicts?.starts() ?? [], shape: shape() }), ({ starts }) => {
    if (starts.length === 0) {
      setConflictTops([]);
      return;
    }
    props.source.lineTops(starts).then(setConflictTops, () => setConflictTops([]));
  });

  // The scrollbar's track, which the conflict marks are drawn over.
  const [track, setTrack] = createSignal({ width: 0, height: 0 }, { ownedWrite: true });
  createEffect(() => [scroll.size(), overflow()] as const, () => {
    queueMicrotask(() => setTrack({ width: viewport.offsetWidth - viewport.clientWidth, height: viewport.clientHeight }));
  });

  async function jump(forward: boolean) {
    const here = untrack(from) + (forward ? 2 : 0);
    const next = await api?.nextChange(here, forward);
    if (next !== null && next !== undefined) scroll.scrollTo(Math.max(0, next - 2) * LINE_HEIGHT);
  }

  function onKeyDown(event: KeyboardEvent) {
    const command = event.ctrlKey || event.metaKey;
    const page = scroll.size().height - LINE_HEIGHT * 2;
    if (command && event.key.toLowerCase() === "c") void api?.copy();
    else if (command && event.key.toLowerCase() === "a") api?.selectAll();
    else if (event.key === "Escape" && api?.hasSelection()) api.clearSelection();
    else if (event.key === "F7") void jump(!event.shiftKey);
    else if (event.key === "ArrowDown") scroll.scrollBy(LINE_HEIGHT * 2);
    else if (event.key === "ArrowUp") scroll.scrollBy(-LINE_HEIGHT * 2);
    else if (event.key === "PageDown") scroll.scrollBy(page);
    else if (event.key === "PageUp") scroll.scrollBy(-page);
    else if (event.key === "Home") scroll.scrollTo(0);
    else if (event.key === "End") scroll.scrollTo(height());
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <div class={styles.Frame}>
      <div ref={viewport} class={styles.Viewport} data-diff-viewport tabindex="0" onKeyDown={onKeyDown}>
        <div class={styles.Canvas} style={{ height: `${scroll.canvasHeight()}px`, width: overflow() > 0 ? `calc(100% + ${overflow()}px)` : "100%" }}>
          <div class={styles.Screen} style={{ width: `${scroll.size().width}px` }}>
            <DiffBody
              source={props.source}
              opened={props.opened}
              path={props.path}
              options={options()}
              shape={shape()}
              from={from()}
              to={to()}
              top={-drawn()}
              width={scroll.size().width}
              shift={scroll.left()}
              digits={digits()}
              picking={props.picking}
              conflicts={props.conflicts}
              lineMenu={props.lineMenu}
              onShape={setShape}
              onScrollBy={scroll.scrollBy}
              onFocus={() => viewport.focus({ preventScroll: true })}
              onReady={ready => {
                api = ready;
              }}
            />
          </div>
        </div>
      </div>
      <Show when={props.conflicts && conflictTops().length > 0 && track().width > 0}>
        <div class={styles.Ruler} style={{ width: `${track().width}px`, height: `${track().height}px` }}>
          <For each={conflictTops()} keyed={false}>
            {(top, conflict) => (
              <Show when={top() !== null}>
                <span
                  class={[styles.RulerMark, { [styles.RulerDone]: props.conflicts?.chosen(conflict) ?? false }]}
                  style={{ top: `${((top() ?? 0) / Math.max(1, shape().height)) * 100}%` }}
                />
              </Show>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

export default DiffView;
