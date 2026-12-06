import { createSignal } from "solid-js";
import { DiffMode } from "@core/types";

// Must match `.Text`, `.Numbers` and `.Sign` in the stylesheet.
const FONT_SIZE = 12.5;
const CODE_PADDING = 8;
const NUMBER_PADDING = 8;
const SIGN_CHARS = 2;
const MEASURED = 200;

function measureChar(): number {
  const probe = document.createElement("span");
  probe.style.cssText = `position:absolute;visibility:hidden;white-space:pre;font:${FONT_SIZE}px var(--font-mono)`;
  probe.textContent = "0".repeat(MEASURED);
  document.body.append(probe);
  const width = probe.getBoundingClientRect().width / MEASURED;
  probe.remove();
  return width;
}

// How much code fits next to the line numbers.
export function createCodeMetrics() {
  const [charWidth, setCharWidth] = createSignal(measureChar(), { ownedWrite: true });
  // The first measure can be of a fallback font.
  void document.fonts.ready.then(() => setCharWidth(measureChar()));

  function layout(width: number, digits: number, mode: DiffMode): { columns: number } {
    const numbers = (digits + 1) * charWidth() + NUMBER_PADDING;
    const gutters = mode === "unified" ? numbers * 2 + SIGN_CHARS * charWidth() : numbers + SIGN_CHARS * charWidth();
    const room = mode === "unified" ? width - gutters : Math.floor(width / 2) - gutters;
    return { columns: Math.max(20, Math.floor((room - CODE_PADDING * 2) / charWidth())) };
  }

  return { charWidth, layout };
}
