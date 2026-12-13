import { Accessor, createEffect, createMemo, createSignal, flush, onCleanup } from "solid-js";
import useTooltipState, { TooltipAnchor, TooltipOptions, TooltipValue } from "@core/states/tooltipState";

function toOptions(value: TooltipValue): TooltipOptions | null {
  if (value === null || value === undefined || value === "") return null;
  return typeof value === "string" ? { content: value } : value;
}

export function tooltip(value: Accessor<TooltipValue>) {
  const { isShowing, showTooltip, hideTooltip, cancelPendingTooltip } = useTooltipState;
  const options = createMemo(() => toOptions(value()));
  let anchor: TooltipAnchor | undefined;
  let hovered = false;
  const isActive = () => anchor !== undefined && isShowing(anchor.element);
  const hidden = createMemo(() => {
    const current = options();
    return current === null || current.blocked === true;
  });

  function onEnter() {
    hovered = true;
    if (anchor && !isActive() && !hidden()) showTooltip(anchor);
  }

  function onLeave() {
    hovered = false;
    if (isActive()) hideTooltip();
    else cancelPendingTooltip();
  }

  createEffect(hidden, isHidden => {
    if (isHidden && isActive()) hideTooltip();
    else if (!isHidden && hovered && anchor && !isActive()) showTooltip(anchor);
  }, { defer: true });

  onCleanup(() => {
    if (!anchor) return;
    anchor.element.removeEventListener("pointerenter", onEnter);
    anchor.element.removeEventListener("pointerleave", onLeave);
    anchor.element.removeEventListener("pointerdown", hideTooltip);
    if (isActive()) hideTooltip();
    else if (hovered) cancelPendingTooltip();
  });

  return (element: HTMLElement) => {
    anchor = { element, options };
    element.addEventListener("pointerenter", onEnter);
    element.addEventListener("pointerleave", onLeave);
    element.addEventListener("pointerdown", hideTooltip);
  };
}

export function cutsOff(element: HTMLElement): boolean {
  return element.scrollWidth > element.clientWidth;
}

// An element whose children shrink on their own: cut off when any of them is.
export function childCutsOff(element: HTMLElement): boolean {
  return Array.from(element.children).some(child => cutsOff(child as HTMLElement));
}

// The whole text on hover, only while the element cuts it off with an ellipsis.
export function fullTextTooltip(text: Accessor<string | null | undefined>, isClipped: (element: HTMLElement) => boolean = cutsOff) {
  const [clipped, setClipped] = createSignal(false, { ownedWrite: true });
  const attach = tooltip(() => (clipped() ? text() : null));
  return (element: HTMLElement) => {
    // Added before the tooltip's own listener, so it's measured by the time that one asks.
    element.addEventListener("pointerenter", () => flush(() => setClipped(isClipped(element))));
    attach(element);
  };
}
