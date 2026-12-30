import styles from "./PickerPopover.module.scss";
import { Show, createEffect, createMemo, createSignal, untrack } from "solid-js";
import { Dynamic, JSX, Portal } from "@solidjs/web";
import { Check, ChevronRight, LucideIcon, Search } from "@core/icons";
import { VirtualScroll } from "@core/helpers/virtualScroll";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Spinner from "@core/components/Spinner/Spinner";
import Highlight from "@core/components/Highlight/Highlight";
import SectionToggle from "@core/components/SectionToggle/SectionToggle";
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
  // A small icon after the label, like a fork's, said when pointed at.
  badge?: { icon: LucideIcon, tooltip: string },
  // A dot at the end, like a repository with changed files. Worked out only for the rows on screen.
  dot?: () => string | null,
};

// `kind` follows the title in a lighter tone, like "Yours" after an owner. A group with `closable` closes from its title,
// and shows its items anyway while searching.
export type PickerGroup = { title: string, kind?: string | null, items: PickerItem[], closable?: Closable };

type Closable = { key: string, open: boolean, toggle: () => void };

export type PickerAction = { label: string, icon: LucideIcon, disabled?: boolean, onSelect: () => void };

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
  // Said when the check mark is pointed at. "Open here" by default.
  currentTooltip?: string,
  onClose: () => void,
};

const ROW_HEIGHT = 28;
const ROOMY_ROW_HEIGHT = 30;
const MOST_LIST_HEIGHT = 360;
const GAP = 4;
const EDGE = 8;

type Row = { kind: "title", group: PickerGroup, open: boolean, count: number } | { kind: "item", item: PickerItem, index: number };

function fastDuration(): number {
  return parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--duration-fast")) || 0;
}

// A searchable list under a toolbar button. Only the rows on screen exist, so it opens at once with any number of items.
function PickerPopover(props: PickerPopoverProps) {
  const [query, setQuery] = createSignal("");
  const [highlight, setHighlight] = createSignal(0);
  const [scroll, setScroll] = createSignal<VirtualScroll | null>(null, { ownedWrite: true });
  // The group whose rows are unfolding or folding.
  const [moving, setMoving] = createSignal<{ key: string, opening: boolean, toggle: () => void } | null>(null);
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
      const open = !group.closable || group.closable.open || words.trim() !== "";
      out.push({ kind: "title", group, open, count: items.filter(item => !item.depth).length });
      if (!open) continue;
      for (const item of items) out.push({ kind: "item", item, index: index++ });
    }
    return out;
  });
  // Where the moving group's title is and how many rows it has, which are on the list for the whole move.
  const motion = createMemo(() => {
    const now = moving();
    if (!now) return null;
    const title = rows().findIndex(row => row.kind === "title" && row.group.closable?.key === now.key);
    if (title < 0) return null;
    const next = rows().findIndex((row, at) => at > title && row.kind === "title");
    return { ...now, title, count: (next < 0 ? rows().length : next) - title - 1 };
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

  // The group's rows unfold from under its title and the rows below move with them. A closing group leaves the list once
  // its rows are folded away. While searching every group shows open, so nothing moves.
  function toggleGroup(closable: Closable) {
    if (moving()) return;
    if (query().trim() !== "") return closable.toggle();
    const opening = !closable.open;
    if (opening) closable.toggle();
    const move = { key: closable.key, opening, toggle: closable.toggle };
    setMoving(move);
    // In case no row's animation ends, like when the picker closes meanwhile.
    setTimeout(() => finishMove(move), fastDuration() * 2);
  }

  function finishMove(move: ReturnType<typeof moving>) {
    if (!move || moving() !== move) return;
    if (!move.opening) move.toggle();
    setMoving(null);
  }

  function choose(item: PickerItem) {
    props.onClose();
    item.onSelect();
  }

  function moveHighlight(step: number) {
    const count = itemRows().length;
    if (count === 0) return;
    // With no row marked, up starts from the last one.
    const next = (Math.max(highlight(), step < 0 ? 0 : -1) + step + count) % count;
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
    // How far the row is from its place while folded: the group's own rows under its title, the rows below by its height.
    const fold = createMemo(() => {
      const now = motion();
      if (!now || at() <= now.title) return null;
      const inGroup = at() <= now.title + now.count;
      return { shift: -(inGroup ? at() - now.title : now.count) * rowHeight, inGroup, opening: now.opening };
    });
    return (
      <div
        class={[styles.Slot, { [styles.Unfolding]: fold()?.opening === true, [styles.Folding]: fold()?.opening === false, [styles.InGroup]: fold()?.inGroup ?? false }]}
        style={{ "--fold": `${fold()?.shift ?? 0}px` }}
        onAnimationEnd={event => {
          const now = motion();
          if (event.target === event.currentTarget && now && at() === now.title + 1) finishMove(moving());
        }}
      >
        {rowBody(at)}
      </div>
    );
  }

  function rowBody(at: () => number) {
    const row = createMemo(() => rows()[at()]);
    return (
      <Show when={row()} keyed>
        {current => current.kind === "title"
          ? (
            <Show
              when={current.group.closable}
              fallback={
                <div class={styles.GroupTitle}>
                  <span class={styles.GroupName}>{current.group.title}</span>
                  <Show when={current.group.kind}>{groupKind => <span class={styles.GroupKind}>{groupKind()}</span>}</Show>
                </div>
              }
            >
              {closable => {
                const shownOpen = createMemo(() => current.open && !(moving()?.key === closable().key && moving()?.opening === false));
                return <SectionToggle class={styles.GroupTitle} title={current.group.title} kind={current.group.kind} open={shownOpen()} count={current.count} onToggle={() => toggleGroup(closable())} />;
              }}
            </Show>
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
              <span class={styles.Icon} ref={tooltip(() => (current.item.current ? props.currentTooltip ?? "Open here" : current.item.iconTooltip))}>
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
      <div ref={popover} data-keeps-popover="" class={[styles.Popover, { [styles.Panel]: props.panel ?? false, [styles.Roomy]: props.roomy ?? false }]} style={style}>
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
            <VirtualList count={rows().length} rowHeight={rowHeight} label={props.placeholder} unclipped floating onReady={setScroll}>
              {index => drawRow(index)}
            </VirtualList>
          </div>
        </Show>
        <Show when={(props.actions ?? []).length > 0}>
          <div class={styles.Actions} onMouseEnter={() => setHighlight(-1)}>
            {(props.actions ?? []).map(action => (
              <button
                type="button"
                class={styles.Action}
                disabled={action.disabled}
                onClick={() => {
                  props.onClose();
                  action.onSelect();
                }}
              >
                <Dynamic component={action.icon} size={14} />
                <span ref={fullTextTooltip(() => action.label)} class={styles.Label}>{action.label}</span>
              </button>
            ))}
          </div>
        </Show>
      </div>
    </Portal>
  );
}

export default PickerPopover;
