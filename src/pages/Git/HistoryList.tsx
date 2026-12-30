import styles from "./Git.module.scss";
import { For, Show, createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { Portal } from "@solidjs/web";
import { ArrowDownUp, ArrowUp, Cherry, CircleStop, ClipboardCopy, Combine, GitBranch, GitBranchPlus, GitCommit, GitCompareArrows, GitGraph, ListFilter, ListOrdered, RotateCcw, Search, SquarePen, Tag, TagPlus, Trash2, Undo2, X } from "@core/icons";
import useGitState, { emptyHistoryQuery, historyCut, plainHistory } from "@core/states/gitState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo, plural } from "@core/helpers";
import { searchLoaded, wordsIn } from "@core/helpers/git/commitSearch";
import { VirtualScroll } from "@core/helpers/virtualScroll";
import { BranchInfo, HistoryRow } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Input from "@core/components/Input/Input";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import Highlight from "@core/components/Highlight/Highlight";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import { AuthorBadges, AuthorNames } from "./AuthorBadge";
import CommitGraph, { MOST_LANES } from "./CommitGraph";
import HistoryFilters, { filterChips } from "./HistoryFilters";

const ROW_HEIGHT = 48;
// Rows from the end of what's loaded at which the next page is asked for.
const LOAD_AHEAD = 60;
const TICK_MS = 30_000;
const DRAG_THRESHOLD = 4;
const SCROLL_EDGE = 32;
const SCROLL_STEP = 8;
// The middle of a row squashes into it, the quarter at each edge places the commit between rows.
const EDGE_SHARE = 0.25;

// `before` is a place between rows, as the row it ends up above (the row count for the end). `onto` squashes into a row.
type DropTarget = { kind: "before" | "onto", index: number };

type HistoryDrag = { from: number, commit: HistoryRow, target: DropTarget | null, x: number, y: number };

// The commits a drop rewrites, newest first, from HEAD down to the oldest one it moves. They have to be one line of
// single-parent commits, as the branch's own history is.
function rewrittenRange(commits: HistoryRow[], head: string | null, deepest: number): HistoryRow[] | null {
  if (commits[0]?.id !== head || deepest >= commits.length) return null;
  for (let index = 0; index <= deepest; index++) {
    const commit = commits[index];
    if (commit.parents.length > 1) return null;
    if (index < deepest && commit.parents[0] !== commits[index + 1].id) return null;
  }
  return commits.slice(0, deepest + 1);
}

function deepestOf(from: number, target: DropTarget): number {
  if (target.kind === "onto") return Math.max(from, target.index);
  return target.index > from ? target.index - 1 : from;
}

// The branch's commits, or every branch's, newest first with their graph, loaded in pages as the list scrolls. The
// filters cut the list in git, and the search ranks the whole of what's left.
function HistoryList(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const query = createMemo(() => tab()?.historyQuery ?? "");
  const searching = createMemo(() => query().trim() !== "");
  const filter = createMemo(() => tab()?.historyFilter ?? emptyHistoryQuery());
  const chips = createMemo(() => filterChips(filter()));
  const filtered = createMemo(() => chips().length > 0);
  const [filtersOpen, setFiltersOpen] = createSignal(false);
  let filterButton: HTMLButtonElement | undefined;
  const filterTip = tooltip(() => "Filter by branch, author, date, path, message or changed code");
  // Until Rust has read the whole list, the commits loaded so far are matched here.
  const waiting = createMemo(() => searching() && tab()?.found === null);
  const graphed = createMemo(() => git.historyGraph() && !searching() && !historyCut(filter()));
  const graphTip = createMemo(() => (git.historyGraph() ? "Hide the graph" : "Show the graph"));
  const lanes = createMemo(() => (graphed() ? Math.min(tab()?.historyLanes ?? 0, MOST_LANES) : 0));
  // Git reads every change for these, so the list fills in slowly and can be stopped.
  const slowRead = createMemo(() => Boolean(tab()?.historyReading) && historyCut(filter()));
  const loadedCount = createMemo(() => tab()?.commits?.length ?? 0);
  const rows = createMemo<HistoryRow[]>(() => {
    const current = tab();
    if (!searching()) return current?.commits ?? [];
    if (current?.found) return current.found;
    return searchLoaded(query(), current?.commits ?? [], git.historyOrder() === "best");
  });
  const orderLabel = createMemo(() => (git.historyOrder() === "best" ? "Best match" : "Newest"));
  const orderTip = createMemo(() => (git.historyOrder() === "best" ? "Best matches first. Click for newest first." : "Newest first. Click for best matches first."));
  const count = createMemo(() => rows().length);
  const tagsByCommit = createMemo(() => {
    const found = new Map<string, string[]>();
    for (const tag of tab()?.tags ?? []) {
      if (tag.commit) found.set(tag.commit, [...found.get(tag.commit) ?? [], tag.name]);
    }
    return found;
  });
  const selectedIndex = createMemo(() => {
    const id = tab()?.commit;
    return id ? rows().findIndex(commit => commit.id === id) : -1;
  });
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  onCleanup(() => clearInterval(ticker));
  let scroll: VirtualScroll | undefined;
  const [drag, setDrag] = createSignal<HistoryDrag | null>(null);
  const dragHint = createMemo(() => {
    const target = drag()?.target;
    if (!target) return null;
    if (target.kind === "before") return "Move here";
    return `Squash into ${rows()[target.index]?.subject ?? "this commit"}`;
  });
  let gesture: { pointerId: number, startX: number, startY: number, x: number, y: number, from: number, commit: HistoryRow, frame: HTMLElement, started: boolean } | null = null;
  let scrollFrame = 0;
  // A right-click whose row shows another commit by the time its menu opens is dropped, since the list moved under it.
  let pressed: { id: string, at: number } | null = null;

  // Clearing the search keeps the selection and brings it into view.
  createEffect(() => ({ searching: searching(), index: selectedIndex() }), (current, before) => {
    if (current.searching || !before?.searching || current.index < 0) return;
    queueMicrotask(() => scroll?.revealSpan(current.index * ROW_HEIGHT, ROW_HEIGHT));
  });

  function loadMore() {
    if (searching()) void git.searchHistory(props.tabId, false);
    else void git.loadHistory(props.tabId, false);
  }

  function selectAt(index: number) {
    const commit = rows()[index];
    if (!commit) return;
    // A commit picked here shows on the right, which blame opened from History would cover.
    if (tab()?.blame?.view === "history") git.closeBlame(props.tabId);
    void git.selectCommit(props.tabId, commit);
    scroll?.revealSpan(index * ROW_HEIGHT, ROW_HEIGHT);
  }

  function onRowMouseDown(event: MouseEvent, index: number) {
    const commit = rows()[index];
    pressed = commit ? { id: commit.id, at: event.timeStamp } : null;
    selectAt(index);
  }

  function openCommitMenu(event: MouseEvent, index: number) {
    const commit = rows()[index];
    if (!commit) return;
    const justPressed = pressed && event.timeStamp - pressed.at < 1000;
    if (justPressed && pressed?.id !== commit.id) return;
    selectAt(index);
    const branch = tab()?.status?.branch;
    const detachedHere = !branch?.name && branch?.commit === commit.id;
    const here = branch?.name ?? branch?.commit?.slice(0, 10) ?? "HEAD";
    const tags = tagsByCommit().get(commit.id) ?? [];
    const copyTag: MenuItem[] = tags.length === 1
      ? [{ label: `Copy tag ${tags[0]}`, icon: Tag, onSelect: () => void copyText(tags[0]) }]
      : tags.length > 1
        ? [{ label: "Copy tag", icon: Tag, children: tags.map(name => ({ label: name, onSelect: () => void copyText(name) })) }]
        : [];
    const deleteTag: MenuItem[] = tags.length === 1
      ? [{ separator: true }, { label: `Delete tag ${tags[0]}`, icon: Trash2, danger: true, onSelect: () => void git.deleteTag(props.tabId, tags[0]) }]
      : tags.length > 1
        ? [{ separator: true }, { label: "Delete tag", icon: Trash2, danger: true, children: tags.map(name => ({ label: name, onSelect: () => void git.deleteTag(props.tabId, name) })) }]
        : [];
    useContextMenuState.openContextMenu(event, [
      ...changeItems(commit),
      { label: "Create branch from commit", icon: GitBranchPlus, onSelect: () => void git.createBranch(props.tabId, commit.id) },
      { label: "Create tag", icon: TagPlus, onSelect: () => git.openNewTag(props.tabId, commit) },
      { label: "Check out commit", icon: GitCommit, disabled: detachedHere, onSelect: clicked => void git.checkoutCommit(props.tabId, commit, clicked) },
      { label: `Compare with ${here}`, icon: GitCompareArrows, disabled: branch?.commit === commit.id, onSelect: () => git.openCompare(props.tabId, commit.id.slice(0, 10), here) },
      { separator: true },
      { label: "Copy commit id", icon: ClipboardCopy, onSelect: () => void copyText(commit.id) },
      ...copyTag,
      ...deleteTag,
    ]);
  }

  function changeItems(commit: HistoryRow): MenuItem[] {
    const status = tab()?.status;
    const going = Boolean(status?.branch.operation);
    const atHead = status?.branch.commit === commit.id;
    const onBranch = Boolean(status?.branch.name);
    const parent = commit.parents[0] ?? null;
    const merge = commit.parents.length > 1;
    // Squashing into the commit before starts the plan at that commit's parent, so it has to be loaded.
    const before = parent ? (tab()?.commits ?? []).find(loaded => loaded.id === parent) : undefined;
    const beforeBase = before ? before.parents[0] ?? null : undefined;
    const viewed = filter().branch;
    const planned = !going && onBranch && !merge && !viewed;
    // From another branch's list, the current branch is one to pick onto.
    const listed = (item: BranchInfo) => (viewed ? viewed === `refs/heads/${item.name}` : item.current);
    const others = (tab()?.branches ?? []).filter(item => !item.remote && !listed(item)).map(item => item.name);
    const plan = (action: "reword" | "drop") => git.openPlan(props.tabId, parent, { commit: commit.id, action, message: null });
    const into = (action: "squash" | "fixup") => git.openPlan(props.tabId, beforeBase ?? null, { commit: commit.id, action, message: null });
    return [
      ...(atHead && onBranch && parent ? [{ label: "Undo commit", icon: Undo2, disabled: going, onSelect: () => void git.undoCommit(props.tabId, commit) }] : []),
      { label: "Reset to this commit", icon: RotateCcw, disabled: going || atHead, onSelect: clicked => void git.resetTo(props.tabId, commit, clicked) },
      { label: "Revert this commit", icon: Undo2, disabled: going, onSelect: () => void git.revertCommit(props.tabId, commit) },
      {
        label: "Cherry-pick onto",
        icon: Cherry,
        disabled: going || others.length === 0,
        children: others.map(name => ({ label: name, onSelect: () => void git.cherryPick(props.tabId, commit, name) })),
      },
      { separator: true },
      { label: "Reword", icon: SquarePen, disabled: !planned, onSelect: () => plan("reword") },
      { label: "Squash into the commit before", icon: Combine, disabled: !planned || beforeBase === undefined, onSelect: () => into("squash") },
      { label: "Fix up into the commit before", icon: Combine, disabled: !planned || beforeBase === undefined, onSelect: () => into("fixup") },
      { label: "Drop", icon: Trash2, disabled: !planned, onSelect: () => plan("drop") },
      { label: "Edit history from here", icon: ListOrdered, disabled: !planned, onSelect: () => git.openPlan(props.tabId, parent) },
      { separator: true },
    ];
  }

  function draggable(commit: HistoryRow | undefined): commit is HistoryRow {
    const branch = tab()?.status?.branch;
    return Boolean(commit && !searching() && plainHistory(filter()) && branch?.name && !branch.operation && commit.parents.length <= 1);
  }

  function beginDrag(event: PointerEvent, index: number) {
    const commit = rows()[index];
    if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || !draggable(commit)) return;
    const frame = (event.currentTarget as HTMLElement).closest<HTMLElement>(`.${styles.List}`);
    if (!frame) return;
    gesture = { pointerId: event.pointerId, startX: event.clientX, startY: event.clientY, x: event.clientX, y: event.clientY, from: index, commit, frame, started: false };
    window.addEventListener("pointermove", moveDrag);
    window.addEventListener("pointerup", endDrag);
    window.addEventListener("pointercancel", cancelDrag);
    window.addEventListener("keydown", escapeDrag, true);
    window.addEventListener("selectstart", stopSelecting);
    window.addEventListener("dragstart", stopSelecting);
  }

  function moveDrag(event: PointerEvent) {
    if (!gesture || event.pointerId !== gesture.pointerId) return;
    gesture.x = event.clientX;
    gesture.y = event.clientY;
    if (!gesture.started) {
      if (Math.hypot(gesture.x - gesture.startX, gesture.y - gesture.startY) < DRAG_THRESHOLD) return;
      gesture.started = true;
      window.getSelection()?.removeAllRanges();
      scrollFrame = requestAnimationFrame(scrollWhileDragging);
    }
    updateDrag();
  }

  function targetAt(current: NonNullable<typeof gesture>): DropTarget | null {
    const bounds = current.frame.getBoundingClientRect();
    if (current.x < bounds.left || current.x > bounds.right) return null;
    const place = ((scroll?.position() ?? 0) + current.y - bounds.top) / ROW_HEIGHT;
    const row = Math.floor(place);
    const share = place - row;
    const target: DropTarget = row < 0 ? { kind: "before", index: 0 }
      : row >= count() ? { kind: "before", index: count() }
      : share < EDGE_SHARE ? { kind: "before", index: row }
      : share > 1 - EDGE_SHARE ? { kind: "before", index: row + 1 }
      : { kind: "onto", index: row };
    const from = current.from;
    if (target.kind === "onto" ? target.index === from : target.index === from || target.index === from + 1) return null;
    return rewrittenRange(rows(), tab()?.status?.branch.commit ?? null, deepestOf(from, target)) ? target : null;
  }

  function updateDrag() {
    if (!gesture?.started) return;
    setDrag({ from: gesture.from, commit: gesture.commit, target: targetAt(gesture), x: gesture.x, y: gesture.y });
  }

  function scrollWhileDragging() {
    if (!gesture?.started) return;
    const bounds = gesture.frame.getBoundingClientRect();
    const step = gesture.y < bounds.top + SCROLL_EDGE ? -SCROLL_STEP : gesture.y > bounds.bottom - SCROLL_EDGE ? SCROLL_STEP : 0;
    if (step !== 0 && scroll) {
      const before = scroll.position();
      scroll.scrollBy(step);
      if (scroll.position() !== before) updateDrag();
    }
    scrollFrame = requestAnimationFrame(scrollWhileDragging);
  }

  function finishDrag(apply: boolean) {
    window.removeEventListener("pointermove", moveDrag);
    window.removeEventListener("pointerup", endDrag);
    window.removeEventListener("pointercancel", cancelDrag);
    window.removeEventListener("keydown", escapeDrag, true);
    window.removeEventListener("selectstart", stopSelecting);
    window.removeEventListener("dragstart", stopSelecting);
    cancelAnimationFrame(scrollFrame);
    const done = untrack(drag);
    gesture = null;
    setDrag(null);
    if (apply && done?.target) drop(done.from, done.commit, done.target);
  }

  function drop(from: number, commit: HistoryRow, target: DropTarget) {
    const range = rewrittenRange(rows(), tab()?.status?.branch.commit ?? null, deepestOf(from, target));
    if (!range || range[from]?.id !== commit.id) return;
    const base = range[range.length - 1].parents[0] ?? null;
    const order = range.map(item => item.id).filter(id => id !== commit.id);
    if (target.kind === "before") {
      order.splice(target.index > from ? target.index - 1 : target.index, 0, commit.id);
      const steps = order.reverse().map(id => ({ commit: id, action: "pick" as const, message: null }));
      void git.runPlan(props.tabId, base, steps, range.length);
      return;
    }
    const into = rows()[target.index].id;
    order.splice(order.indexOf(into), 0, commit.id);
    git.openPlan(props.tabId, base, { commit: commit.id, action: "squash", message: null }, order.reverse());
  }

  function endDrag(event: PointerEvent) {
    if (event.pointerId === gesture?.pointerId) finishDrag(true);
  }

  function cancelDrag(event: PointerEvent) {
    if (event.pointerId === gesture?.pointerId) finishDrag(false);
  }

  function escapeDrag(event: KeyboardEvent) {
    if (event.key !== "Escape" || !gesture) return;
    event.preventDefault();
    event.stopPropagation();
    finishDrag(false);
  }

  // Selecting text, or the browser dragging text already selected, would cancel the pointer and lose the drop.
  function stopSelecting(event: Event) {
    if (gesture) event.preventDefault();
  }

  onCleanup(() => finishDrag(false));

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    selectAt(Math.max(0, Math.min(count() - 1, selectedIndex() + (event.key === "ArrowDown" ? 1 : -1))));
  }

  return (
    <div class={styles.Changes}>
      <div class={styles.Filter}>
        <Input
          value={query()}
          onValue={value => git.setHistoryQuery(props.tabId, value)}
          placeholder="Search commits"
          clearable
          bare
          before={<Search size={14} />}
          after={
            <>
              <Show when={searching()}>
                <button
                  type="button"
                  class={styles.SortToggle}
                  ref={tooltip(() => orderTip())}
                  onClick={() => git.setHistoryOrder(git.historyOrder() === "best" ? "newest" : "best")}
                >
                  <ArrowDownUp size={12} />
                  {orderLabel()}
                </button>
              </Show>
              <button
                type="button"
                ref={tooltip(() => graphTip())}
                class={[styles.FilterToggle, { [styles.Active]: git.historyGraph() }]}
                aria-label={graphTip()}
                aria-pressed={git.historyGraph() ? "true" : "false"}
                onClick={() => void git.setHistoryGraph(!git.historyGraph())}
              >
                <GitGraph size={14} />
              </button>
              <button
                ref={element => {
                  filterButton = element;
                  filterTip(element);
                }}
                type="button"
                class={[styles.FilterToggle, { [styles.Active]: filtered() || filtersOpen() }]}
                aria-label="Filter commits"
                onClick={() => setFiltersOpen(!filtersOpen())}
              >
                <ListFilter size={14} />
                <Show when={chips().length > 0}>
                  <span class={styles.FilterCount}>{chips().length}</span>
                </Show>
              </button>
            </>
          }
          onKeyDown={onKeyDown}
        />
      </div>
      <Show when={filtersOpen() && filterButton}>
        {anchor => <HistoryFilters tabId={props.tabId} anchor={anchor()} onClose={() => setFiltersOpen(false)} />}
      </Show>
      <Show when={chips().length > 0}>
        <div class={styles.FilterChips}>
          <For each={chips()}>
            {chip => (
              <span class={styles.FilterChip}>
                <span ref={fullTextTooltip(() => chip.label)} class={styles.FilterChipText}>{chip.label}</span>
                <button type="button" class={styles.FilterChipClear} aria-label={`Clear ${chip.label}`} onClick={() => git.setHistoryFilter(props.tabId, chip.clear)}>
                  <X size={11} />
                </button>
              </span>
            )}
          </For>
        </div>
      </Show>
      <Show when={slowRead()}>
        <div class={styles.ReadingBar}>
          <Spinner size={12} />
          <span class={styles.ReadingText}>Reading every change, {plural(loadedCount(), "commit")} found</span>
          <Button size="sm" variant="subtle" onClick={() => void git.stopHistory(props.tabId)}>
            <CircleStop size={13} />
            Stop
          </Button>
        </div>
      </Show>
      <Show when={tab()?.historyStopped}>
        <div class={styles.Stale}>Stopped, so older commits may match too</div>
      </Show>
      <Show when={waiting()}>
        <div class={styles.Stale}>Searching the whole list</div>
      </Show>
      <Show when={tab()?.historyError}>
        {message => (
          <div class={styles.Center}>
            <span class={styles.Hint}>{message()}</span>
          </div>
        )}
      </Show>
      <Show when={tab()?.commits?.length === 0 && !tab()?.historyError && !tab()?.historyReading}>
        <div class={styles.Center}>
          <span class={styles.Hint}>{filtered() ? "No commit matches these filters" : "No commits yet"}</span>
        </div>
      </Show>
      <Show when={searching() && !waiting() && count() === 0}>
        <div class={styles.Center}>
          <span class={styles.Hint}>No commit matches</span>
        </div>
      </Show>
      <Show when={count() > 0}>
        <VirtualList count={count()} rowHeight={ROW_HEIGHT} class={styles.List} label="Commits" floating onKeyDown={onKeyDown} onReady={ready => (scroll = ready)}>
          {index => {
            const commit = createMemo(() => rows()[index()]);
            const subject = createMemo(() => commit()?.subject ?? "");
            const subjectWords = createMemo(() => wordsIn(query(), subject()));
            const tags = createMemo(() => tagsByCommit().get(commit()?.id ?? "") ?? []);
            const tagText = createMemo(() => tags().join(", "));
            const branches = createMemo(() => (git.historyGraph() ? commit()?.branches ?? [] : []));
            const branchText = createMemo(() => branches().join(", "));
            // The checked out branch first, since it's the one most often looked for.
            const firstBranch = createMemo(() => {
              const current = tab()?.status?.branch.name;
              return branches().find(name => name === current) ?? branches()[0] ?? "";
            });
            const isHead = createMemo(() => Boolean(commit()?.head) && firstBranch() === (tab()?.status?.branch.name ?? ""));
            const graph = createMemo(() => (graphed() ? commit()?.graph ?? null : null));
            const merge = createMemo(() => (commit()?.parents.length ?? 0) > 1);
            const unpushed = createMemo(() => Boolean(tab()?.unpushed[commit()?.id ?? ""]));
            createEffect(
              () => index() >= count() - LOAD_AHEAD,
              near => {
                // Started after the effect, since it reads the tab's state.
                if (near) queueMicrotask(loadMore);
              },
            );
            const dropAbove = createMemo(() => {
              const target = drag()?.target;
              return target?.kind === "before" && target.index === index();
            });
            const dropBelow = createMemo(() => {
              const target = drag()?.target;
              return target?.kind === "before" && target.index === count() && index() === count() - 1;
            });
            const dropOnto = createMemo(() => {
              const target = drag()?.target;
              return target?.kind === "onto" && target.index === index();
            });
            const dragged = createMemo(() => drag() !== null && drag()?.from === index());
            return (
              <div
                class={[styles.CommitRow, { [styles.Selected]: index() === selectedIndex(), [styles.DropAbove]: dropAbove(), [styles.DropBelow]: dropBelow(), [styles.DropOnto]: dropOnto(), [styles.Dragged]: dragged() }]}
                onPointerDown={event => beginDrag(event, index())}
                onMouseDown={event => onRowMouseDown(event, index())}
                onContextMenu={event => openCommitMenu(event, index())}
              >
                <Show when={graph()}>
                  {shown => <CommitGraph graph={shown()} lanes={lanes()} height={ROW_HEIGHT} merge={merge()} />}
                </Show>
                <Show when={commit()}>{shown => <AuthorBadges commit={shown()} repository={git.placeOf(props.tabId)} />}</Show>
                <span class={styles.CommitText}>
                  <span class={styles.CommitLine}>
                    <span ref={fullTextTooltip(subject)} class={styles.CommitSubject}>
                      <Highlight text={subject()} query={subjectWords()} />
                    </span>
                    <Show when={branches().length > 0}>
                      <span ref={tooltip(branchText)} class={[styles.BranchChip, { [styles.Head]: isHead() }]}>
                        <GitBranch size={10} />
                        <span class={styles.TagName}>{firstBranch()}</span>
                        <Show when={branches().length > 1}>
                          <span>+{branches().length - 1}</span>
                        </Show>
                      </span>
                    </Show>
                    <Show when={tags().length > 0}>
                      <span ref={tooltip(tagText)} class={styles.TagChip}>
                        <Tag size={10} />
                        <span class={styles.TagName}>{tags()[0]}</span>
                        <Show when={tags().length > 1}>
                          <span>+{tags().length - 1}</span>
                        </Show>
                      </span>
                    </Show>
                  </span>
                  <span class={styles.CommitMeta}>
                    <Show when={commit()}>{shown => <AuthorNames commit={shown()} query={query()} />}</Show> · {formatAgo((commit()?.authoredAt ?? 0) * 1000, now())}
                  </span>
                </span>
                <Show when={unpushed()}>
                  <span class={styles.Unpushed} ref={tooltip(() => "Not pushed yet")}>
                    <ArrowUp size={12} />
                  </span>
                </Show>
              </div>
            );
          }}
        </VirtualList>
      </Show>
      <Show when={drag()}>
        {current => (
          <Portal>
            <div class={styles.DragChip} style={{ transform: `translate(${current().x + 14}px, ${current().y + 10}px)` }}>
              <span class={styles.DragSubject}>{current().commit.subject}</span>
              <Show when={dragHint()}>
                {hint => <span class={styles.DragHint}>{hint()}</span>}
              </Show>
            </div>
          </Portal>
        )}
      </Show>
    </div>
  );
}

export default HistoryList;
