import styles from "./VirtualList.module.scss";
import { For, Show, createEffect, createMemo, createSignal, onCleanup, onSettled } from "solid-js";
import { JSX } from "@solidjs/web";
import { VirtualScroll, createVirtualScroll } from "@core/helpers/virtualScroll";

const OVERSCAN = 6;
const SHORTEST_THUMB = 28;
const HIDE_AFTER_MS = 900;

export type VirtualListProps = {
  count: number,
  rowHeight: number,
  // Called once per shown row. `index` changes when the rows move.
  children: (index: () => number) => JSX.Element,
  class?: string,
  label: string,
  // A thin scrollbar drawn over the rows, shown while scrolling or hovered, instead of the native one beside them.
  floating?: boolean,
  multiselectable?: boolean,
  // Rows may draw outside their own box, like while they slide.
  unclipped?: boolean,
  onReady?: (scroll: VirtualScroll) => void,
  onKeyDown?: (event: KeyboardEvent) => void,
};

// Rows of one height. Only the ones on screen exist.
function VirtualList(props: VirtualListProps) {
  let viewport!: HTMLDivElement;
  const height = createMemo(() => props.count * props.rowHeight);
  const scroll = createVirtualScroll(height);

  const shown = createMemo(() => {
    const first = Math.max(0, Math.floor(scroll.position() / props.rowHeight) - OVERSCAN);
    const last = Math.min(props.count, Math.ceil((scroll.position() + scroll.size().height) / props.rowHeight) + OVERSCAN);
    return Array.from({ length: Math.max(0, last - first) }, (_, offset) => first + offset);
  });

  onSettled(() => {
    props.onReady?.(scroll);
    return scroll.attach(viewport);
  });

  return (
    <div class={[styles.Frame, props.class]}>
      <div
        ref={viewport}
        class={[styles.List, { [styles.NoNativeBar]: props.floating ?? false }]}
        tabindex="0"
        role="listbox"
        aria-label={props.label}
        aria-multiselectable={props.multiselectable ? "true" : undefined}
        onKeyDown={event => props.onKeyDown?.(event)}
      >
        <div class={styles.Canvas} style={{ height: `${scroll.canvasHeight()}px` }}>
          <For each={shown()}>
            {index => (
              <div class={[styles.Row, { [styles.Unclipped]: props.unclipped ?? false }]} style={{ height: `${props.rowHeight}px`, transform: `translateY(${index * props.rowHeight + scroll.origin()}px)` }}>
                {props.children(() => index)}
              </div>
            )}
          </For>
        </div>
      </div>
      <Show when={props.floating}>
        <FloatingBar scroll={scroll} contentHeight={height()} />
      </Show>
    </div>
  );
}

function FloatingBar(props: { scroll: VirtualScroll, contentHeight: number }) {
  const [moving, setMoving] = createSignal(false);
  const [dragging, setDragging] = createSignal(false);
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(hideTimer));

  const viewHeight = createMemo(() => props.scroll.size().height);
  const furthest = createMemo(() => Math.max(0, props.contentHeight - viewHeight()));
  const thumbHeight = createMemo(() => (props.contentHeight <= 0 ? 0 : Math.max(SHORTEST_THUMB, (viewHeight() * viewHeight()) / props.contentHeight)));
  const thumbTop = createMemo(() => (furthest() === 0 ? 0 : (props.scroll.position() / furthest()) * (viewHeight() - thumbHeight())));
  const needed = createMemo(() => furthest() > 0);

  // Shown for a moment after every scroll, not when the list first appears.
  let first = true;
  createEffect(
    () => props.scroll.position(),
    () => {
      if (first) {
        first = false;
        return;
      }
      setMoving(true);
      clearTimeout(hideTimer);
      hideTimer = setTimeout(() => setMoving(false), HIDE_AFTER_MS);
    },
  );

  // Track pixels to content pixels while dragging the thumb.
  function perPixel(): number {
    const free = viewHeight() - thumbHeight();
    return free <= 0 ? 0 : furthest() / free;
  }

  function startDrag(event: PointerEvent) {
    event.preventDefault();
    event.stopPropagation();
    const thumb = event.currentTarget as HTMLElement;
    thumb.setPointerCapture(event.pointerId);
    const startY = event.clientY;
    const startPosition = props.scroll.position();
    const ratio = perPixel();
    setDragging(true);
    function move(next: PointerEvent) {
      props.scroll.scrollTo(startPosition + (next.clientY - startY) * ratio);
    }
    function end() {
      setDragging(false);
      thumb.removeEventListener("pointermove", move);
      thumb.removeEventListener("pointerup", end);
      thumb.removeEventListener("pointercancel", end);
    }
    thumb.addEventListener("pointermove", move);
    thumb.addEventListener("pointerup", end);
    thumb.addEventListener("pointercancel", end);
  }

  // A click on the track moves a page toward it.
  function pageTo(event: PointerEvent) {
    const track = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const y = event.clientY - track.top;
    const page = viewHeight() * 0.9;
    props.scroll.scrollBy(y < thumbTop() ? -page : page);
  }

  return (
    <Show when={needed()}>
      <div class={[styles.Track, { [styles.Shown]: moving() || dragging(), [styles.Dragging]: dragging() }]} onPointerDown={pageTo}>
        <div class={styles.Thumb} style={{ height: `${thumbHeight()}px`, transform: `translateY(${thumbTop()}px)` }} onPointerDown={startDrag} />
      </div>
    </Show>
  );
}

export default VirtualList;
