import { onCleanup } from "solid-js";

export function clickOutside(onOutsideClick: () => void) {
  let element: HTMLElement | undefined;

  // A press that starts a drag cancels its mousedown, so presses are watched with pointerdown.
  function onPointerDown(event: PointerEvent) {
    if (element && event.target instanceof Node && !element.contains(event.target)) onOutsideClick();
  }

  window.addEventListener("pointerdown", onPointerDown, { capture: true });
  window.addEventListener("blur", onOutsideClick);
  onCleanup(() => {
    window.removeEventListener("pointerdown", onPointerDown, { capture: true });
    window.removeEventListener("blur", onOutsideClick);
  });

  return (next: HTMLElement) => {
    element = next;
  };
}
