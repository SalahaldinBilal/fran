import styles from "./TitleBarMenu.module.scss";
import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import { Dynamic, Portal } from "@solidjs/web";
import { LayoutGrid, LucideIcon } from "@core/icons";
import { tooltip } from "../Tooltip/Tooltip";

export type BadgeTone = "good" | "warn" | "bad";

export type TitleBarPart = {
  id: string,
  label: string,
  icon: LucideIcon,
  // Shown on the button while there's something going on. Empty text shows just the icon.
  badge?: { text: string, tone: BadgeTone } | null,
  // In the tooltips, like "1 on".
  note?: string | null,
  // A dot on the tile for a state without a count, like the agents server running.
  dot?: BadgeTone | null,
  active?: boolean,
  // Opens a menu of its own, so the grid stays open under it.
  opensMenu?: boolean,
  onSelect: (event: MouseEvent) => void,
};

const GAP = 4;

// The title bar's buttons as one. It shows what's going on as counts, and opens a grid of all of them.
function TitleBarMenu(props: { parts: TitleBarPart[] }) {
  const [open, setOpen] = createSignal(false);
  const [place, setPlace] = createSignal({ top: 0, right: 0 });
  // Only counts and problems show on the button, a dot is for the grid.
  const busy = createMemo(() => props.parts.filter(part => part.badge));
  const tip = createMemo(() => busy().map(part => `${part.label}: ${part.note ?? part.badge?.text}`).join("\n") || undefined);
  const tipRef = tooltip(tip);
  let button!: HTMLButtonElement;
  let popover: HTMLDivElement | undefined;

  function toggle() {
    const box = button.getBoundingClientRect();
    setPlace({ top: box.bottom + GAP, right: window.innerWidth - box.right });
    setOpen(!open());
  }

  createEffect(open, shown => {
    if (!shown) return;
    // A menu a tile opened counts as inside.
    function onDown(event: PointerEvent) {
      const target = event.target;
      if (!(target instanceof Element)) return;
      if (popover?.contains(target) || button.contains(target) || target.closest("[role=menu], [data-keeps-popover]")) return;
      setOpen(false);
    }
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") setOpen(false);
    }
    const close = () => setOpen(false);
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
    };
  });

  return (
    <>
      <button
        ref={element => {
          button = element;
          tipRef(element);
        }}
        type="button"
        class={[styles.Button, { [styles.Open]: open() }]}
        aria-label="Menu"
        aria-expanded={open() ? "true" : "false"}
        onClick={toggle}
      >
        <For each={busy()} keyed={part => part.id}>
          {part => (
            <span class={[styles.Chip, styles[part().badge?.tone ?? "good"]]}>
              <Dynamic component={part().icon} size={12} />
              <Show when={part().badge?.text}>{text => <span>{text()}</span>}</Show>
            </span>
          )}
        </For>
        <LayoutGrid size={16} />
      </button>
      <Show when={open()}>
        <Portal>
          <div ref={popover} class={styles.Popover} data-title-bar-panel="" style={{ top: `${place().top}px`, right: `${place().right}px` }}>
            <For each={props.parts} keyed={part => part.id}>
              {part => {
                const tileTip = tooltip(() => part().note ?? undefined);
                return (
                  <button
                    ref={tileTip}
                    type="button"
                    class={[styles.Tile, { [styles.Active]: part().active ?? false }]}
                    onClick={event => {
                      if (!part().opensMenu) setOpen(false);
                      part().onSelect(event);
                    }}
                  >
                    <Show
                      when={part().badge?.text}
                      fallback={<Show when={part().dot}>{tone => <span class={[styles.Dot, styles[tone()]]} />}</Show>}
                    >
                      {text => <span class={[styles.Pill, styles[part().badge?.tone ?? "good"]]}>{text()}</span>}
                    </Show>
                    <Dynamic component={part().icon} size={16} />
                    <span>{part().label}</span>
                    <Show when={part().opensMenu}>
                      <svg class={styles.Opens} viewBox="0 0 16 6" aria-hidden="true">
                        <polyline points="1 1 8 5 15 1" />
                      </svg>
                    </Show>
                  </button>
                );
              }}
            </For>
          </div>
        </Portal>
      </Show>
    </>
  );
}

export default TitleBarMenu;
