import { createMemo, createSignal, flush, untrack } from "solid-js";

// Browsers stop laying out elements somewhere past 16 million pixels, and place things unevenly before that.
const TALLEST_CANVAS = 8_000_000;
const LINE_SCROLL = 40;

export type VirtualScroll = ReturnType<typeof createVirtualScroll>;

// A scroller over content of any height. Up to a point it's a normal scroller. Past that the scrollbar stands for the whole
// content while the wheel still moves by as many pixels as it should.
export function createVirtualScroll(contentHeight: () => number) {
  const [position, setPosition] = createSignal(0, { ownedWrite: true });
  const [scrollTop, setScrollTop] = createSignal(0, { ownedWrite: true });
  const [left, setLeft] = createSignal(0, { ownedWrite: true });
  const [size, setSize] = createSignal({ width: 0, height: 0 }, { ownedWrite: true });
  let element: HTMLElement | undefined;

  const canvasHeight = createMemo(() => Math.min(contentHeight(), TALLEST_CANVAS));
  const scaled = createMemo(() => contentHeight() > TALLEST_CANVAS);
  // Added to a place in the content to get its place in the canvas.
  const origin = createMemo(() => (scaled() ? scrollTop() - position() : 0));

  function furthest(): number {
    return Math.max(0, untrack(contentHeight) - untrack(size).height);
  }

  function furthestScroll(): number {
    return Math.max(0, untrack(canvasHeight) - untrack(size).height);
  }

  function onScroll() {
    if (!element) return;
    const top = element.scrollTop;
    const scrolledLeft = element.scrollLeft;
    flush(() => {
      setLeft(scrolledLeft);
      if (!untrack(scaled)) {
        setPosition(top);
        setScrollTop(top);
      } else if (Math.abs(top - untrack(scrollTop)) > 1) {
        // The scrollbar was dragged. Moves made here are already accounted for.
        const free = furthestScroll();
        setPosition(free === 0 ? 0 : Math.round((top / free) * furthest()));
        setScrollTop(top);
      }
    });
  }

  function scrollTo(next: number) {
    if (!element) return;
    const target = Math.max(0, Math.min(furthest(), Math.round(next)));
    if (!untrack(scaled)) {
      element.scrollTop = target;
      onScroll();
      return;
    }
    const total = furthest();
    element.scrollTop = total === 0 ? 0 : (target / total) * furthestScroll();
    const top = element.scrollTop;
    flush(() => {
      setPosition(target);
      setScrollTop(top);
    });
  }

  function scrollBy(distance: number) {
    scrollTo(untrack(position) + distance);
  }

  // Content above the top changed height, and what's on screen should stay where it is.
  function keepInPlace(change: number) {
    if (change !== 0) queueMicrotask(() => scrollBy(change));
  }

  function onWheel(event: WheelEvent) {
    if (!untrack(scaled) || event.ctrlKey || event.deltaY === 0 || event.shiftKey) return;
    event.preventDefault();
    const unit = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? LINE_SCROLL : event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? untrack(size).height : 1;
    scrollBy(event.deltaY * unit);
    if (event.deltaX !== 0 && element) element.scrollLeft += event.deltaX * unit;
  }

  // Returns the cleanup.
  function attach(next: HTMLElement): () => void {
    element = next;
    function measure() {
      const measured = { width: next.clientWidth, height: next.clientHeight };
      const before = untrack(size);
      if (before.width !== measured.width || before.height !== measured.height) setSize(measured);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(next);
    next.addEventListener("scroll", onScroll, { passive: true });
    next.addEventListener("wheel", onWheel, { passive: false });
    queueMicrotask(measure);
    return () => {
      observer.disconnect();
      next.removeEventListener("scroll", onScroll);
      next.removeEventListener("wheel", onWheel);
      element = undefined;
    };
  }

  function revealSpan(top: number, height: number) {
    const start = untrack(position);
    const visible = untrack(size).height;
    if (top < start) scrollTo(top);
    else if (top + height > start + visible) scrollTo(top + height - visible);
  }

  return { position, left, size, canvasHeight, origin, attach, scrollTo, scrollBy, keepInPlace, revealSpan };
}
