import styles from "./PickerPopover.module.scss";
import { Show, createEffect, createMemo, createSignal, untrack } from "solid-js";
import { Dynamic, JSX, Portal } from "@solidjs/web";
import { Check, ChevronRight, LucideIcon, Search } from "@core/icons";
import { VirtualScroll } from "@core/helpers/virtualScroll";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Spinner from "@core/components/Spinner/Spinner";
import Highlight from "@core/components/Highlight/Highlight";
import { fuzzyFilter } from "@core/helpers/fuzzy";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";

export type PickerItem = {
  id: string,
  label: string,
  // Worked out only for the rows on screen.
  hint?: () => string | undefined,
  icon: LucideIcon,
  current?: boolean,
  onSelect: () => void,
  onContextMenu?: (event: MouseEvent) => void,
  // How far in a tree row sits, 0 at the top.
  depth?: number,
  // A row with rows under it.
  expander?: { open: boolean, toggle: () => void },
  // Dimmed, like a folder that isn't there.
  faint?: boolean,
  // Said when the icon is pointed at, like "Private".
  iconTooltip?: string,
  // The icon in the warning color, like a private repository's lock.
  iconStrong?: boolean,
  // A small icon after the label, like a fork's, said when pointed at.
  badge?: { icon: LucideIcon, tooltip: string },
  // A dot at the end, like a repository with changed files. Worked out only for the rows on screen.
  dot?: () => string | null,
};

// `kind` follows the title in a lighter tone, like "Yours" after an owner.
export type PickerGroup = { title: string, kind?: string | null, items: PickerItem[] };

export type PickerAction = { label: string, icon: LucideIcon, onSelect: () => void };

export type PickerPopoverProps = {
  anchor: HTMLElement,
  groups: PickerGroup[],
  actions?: PickerAction[],
  placeholder: string,
  empty: string,
  // Shown in place of the empty text while the list is still on its way.
  loading?: boolean,
  // As wide as the button and down to the bottom of the window, like a side panel.
  panel?: boolean,
  // Next to the search field.
  header?: JSX.Element,
  // Taller rows with larger text, for a list that's picked from often, like repositories.
  roomy?: boolean,
  onClose: () => void,
};

const ROW_HEIGHT = 28;
const ROOMY_ROW_HEIGHT = 30;
const MOST_LIST_HEIGHT = 360;
const GAP = 4;
const EDGE = 8;

type Row = { kind: "title", title: string, groupKind: string | null } | { kind: "item", item: PickerItem, index: number };

// A searchable list under a toolbar button. Only the rows on screen exist, so it opens at once with any number of items.
function PickerPopover(props: PickerPopoverProps) {
  const [query, setQuery] = createSignal("");
  const [highlight, setHighlight] = createSignal(0);
  const [scroll, setScroll] = createSignal<VirtualScroll | null>(null, { ownedWrite: true });
  let popover: HTMLDivElement | undefined;

  const rowHeight = untrack(() => (props.roomy ? ROOMY_ROW_HEIGHT : ROW_HEIGHT));
  const iconSize = untrack(() => (props.roomy ? 16 : 14));
  const place = untrack(() => props.anchor.getBoundingClientRect());
  const style = untrack((): JSX.CSSProperties => {
    if (props.panel) return { left: `${place.left}px`, top: `${place.bottom}px`, width: `${place.width}px`, bottom: "0" };
    const left = Math.max(EDGE, Math.min(place.left, window.innerWidth - EDGE - 360));
    return { left: `${left}px`, top: `${place.bottom + GAP}px` };
  });

  // Best matches first within each group.
  const rows = createMemo(() => {
    const words = query();
    const out: Row[] = [];
    let index = 0;
    for (const group of props.groups) {
      const items = fuzzyFilter(words, group.items, item => item.label);
      if (items.length === 0) continue;
      out.push({ kind: "title", title: group.title, groupKind: group.kind ?? null });
      for (const item of items) out.push({ kind: "item", item, index: index++ });
    }
    return out;
  });
  // Rows keep the arrow's room only when some row has an arrow, so their icons line up.
  const anyExpander = createMemo(() => props.groups.some(group => group.items.some(item => item.expander)));
  // Where each item sits among the rows, for the keyboard.
  const itemRows = createMemo(() => rows().flatMap((row, at) => (row.kind === "item" ? [at] : [])));
  const listHeight = createMemo(() => Math.min(rows().length * rowHeight, MOST_LIST_HEIGHT));

  createEffect(query, () => {
    setHighlight(0);
    // Scrolling writes and flushes, which does nothing inside an effect.
    queueMicrotask(() => scroll()?.scrollTo(0));
  });

  createEffect(() => true, () => {
    // A press that starts a drag cancels its mousedown, so presses are watched with pointerdown.
    function onDown(event: PointerEvent) {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (popover?.contains(target) || props.anchor.contains(target)) return;
      props.onClose();
    }
    const close = () => props.onClose();
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  });

  function choose(item: PickerItem) {
    props.onClose();
    item.onSelect();
  }

  function moveHighlight(step: number) {
    const count = itemRows().length;
    if (count === 0) return;
    const next = (highlight() + step + count) % count;
    setHighlight(next);
    scroll()?.revealSpan(itemRows()[next] * rowHeight, rowHeight);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      moveHighlight(event.key === "ArrowDown" ? 1 : -1);
    } else if (event.key === "Enter") {
      event.preventDefault();
      const row = rows()[itemRows()[highlight()]];
      if (row?.kind === "item") choose(row.item);
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      props.onClose();
    }
  }

  function drawRow(at: () => number) {
    const row = createMemo(() => rows()[at()]);
    return (
      <Show when={row()} keyed>
        {current => current.kind === "title"
          ? (
            <div class={styles.GroupTitle}>
              <span class={styles.GroupName}>{current.title}</span>
              <Show when={current.groupKind}>{groupKind => <span class={styles.GroupKind}>{groupKind()}</span>}</Show>
            </div>
          )
          : (
            <div
              role="option"
              aria-selected={current.item.current ? "true" : "false"}
              class={[styles.Item, { [styles.Highlighted]: current.index === highlight(), [styles.Faint]: current.item.faint ?? false }]}
              style={current.item.depth ? { "padding-left": `${8 + current.item.depth * 16}px` } : undefined}
              onMouseMove={() => {
                if (highlight() !== current.index) setHighlight(current.index);
              }}
              onClick={() => choose(current.item)}
              onContextMenu={event => current.item.onContextMenu?.(event)}
            >
              <Show when={current.item.expander} fallback={current.item.depth !== undefined && anyExpander() ? <span class={styles.ExpanderSpace} /> : null}>
                {expander => (
                  <button
                    type="button"
                    class={[styles.Expander, { [styles.ExpanderOpen]: expander().open }]}
                    aria-label={expander().open ? "Hide what's inside" : "Show worktrees and submodules"}
                    onClick={event => {
                      event.stopPropagation();
                      expander().toggle();
                    }}
                  >
                    <ChevronRight size={12} />
                  </button>
                )}
              </Show>
              <span class={[styles.Icon, { [styles.IconStrong]: !current.item.current && (current.item.iconStrong ?? false) }]} ref={tooltip(() => (current.item.current ? "Open here" : current.item.iconTooltip))}>
                <Show when={current.item.current} fallback={<Dynamic component={current.item.icon} size={iconSize} />}>
                  <Check size={iconSize} />
                </Show>
              </span>
              <span ref={fullTextTooltip(() => current.item.label)} class={styles.Label}>
                <Highlight text={current.item.label} query={query()} />
              </span>
              <Show when={current.item.badge}>
                {badge => (
                  <span class={styles.Badge} ref={tooltip(() => badge().tooltip)}>
                    <Dynamic component={badge().icon} size={iconSize - 2} />
                  </span>
                )}
              </Show>
              <Show when={current.item.hint?.()}>
                {hint => <span class={styles.Hint}>{hint()}</span>}
              </Show>
              <Show when={current.item.dot?.()}>
                {dot => <span class={styles.Dot} ref={tooltip(() => dot())} />}
              </Show>
            </div>
          )}
      </Show>
    );
  }

  return (
    <Portal>
      {/* A panel dims what's under the toolbar, which a click on closes it through `onDown`. */}
      <Show when={props.panel}>
        <div class={styles.Backdrop} style={{ top: `${place.bottom}px` }} />
      </Show>
      <div ref={popover} class={[styles.Popover, { [styles.Panel]: props.panel ?? false, [styles.Roomy]: props.roomy ?? false }]} style={style}>
        <div class={styles.Top}>
          <div class={styles.Search}>
            <Search size={14} />
            <input
              ref={element => queueMicrotask(() => element.focus())}
              class={styles.SearchInput}
              value={query()}
              placeholder={props.placeholder}
              spellcheck="false"
              onInput={event => setQuery(event.currentTarget.value)}
              onKeyDown={onKeyDown}
            />
          </div>
          {props.header}
        </div>
        <Show
          when={rows().length > 0}
          fallback={
            <div class={styles.Empty}>
              <Show when={props.loading} fallback={props.empty}>
                <Spinner size={14} />
                Loading
              </Show>
            </div>
          }
        >
          <div class={styles.List} style={props.panel ? undefined : { height: `${listHeight()}px` }}>
            <VirtualList count={rows().length} rowHeight={rowHeight} label={props.placeholder} onReady={setScroll}>
              {index => drawRow(index)}
            </VirtualList>
          </div>
        </Show>
        <Show when={(props.actions ?? []).length > 0}>
          <div class={styles.Actions}>
            {(props.actions ?? []).map(action => (
              <button
                type="button"
                class={styles.Action}
                onClick={() => {
                  props.onClose();
                  action.onSelect();
                }}
              >
                <Dynamic component={action.icon} size={14} />
                {action.label}
              </button>
            ))}
          </div>
        </Show>
      </div>
    </Portal>
  );
}

export default PickerPopover;
