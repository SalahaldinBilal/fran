import styles from "./Git.module.scss";
import { Show, createEffect, createMemo, createSignal, createStore, untrack } from "solid-js";
import { Archive, ArrowDownUp, Box, Check, ChevronRight, RefreshCw, CircleCheck, ClipboardCopy, Copy, EyeOff, Folder, FolderOpen, List, ListTree, Minus, Search, Undo2 } from "@core/icons";
import useGitState, { fileKey, folderKey } from "@core/states/gitState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { plural } from "@core/helpers";
import { copyText } from "@core/helpers/clipboard";
import { IS_MAC } from "@core/helpers/platform";
import { fileMenuItems, folderEditorMenuItem, historyMenuItem, revealLabel } from "./fileMenu";
import { openMenuBelow } from "./RepoPicker";
import CheckBox from "./CheckBox";
import { VirtualScroll } from "@core/helpers/virtualScroll";
import { ChangesOrder, Included, LineCounts, ListRow, StatusPage, StatusRow } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import Input from "@core/components/Input/Input";
import Spinner from "@core/components/Spinner/Spinner";
import Switch from "@core/components/Switch/Switch";
import Highlight from "@core/components/Highlight/Highlight";
import { childCutsOff, fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";

const ROW_HEIGHT = 28;
const CHUNK = 100;
// The most rows one call returns, for picking a long range.
const RANGE_CHUNK = 1000;

type FileListRow = Extract<ListRow, { row: "file" }>;
type FolderListRow = Extract<ListRow, { row: "folder" }>;

type Cache = {
  rows: Record<number, ListRow>,
  // Rows shown, folders included. Null until the first page arrived.
  total: number | null,
  // Files among them.
  files: number | null,
  // The `cacheKey` of the last page put in.
  key: string | null,
  counts: Record<string, LineCounts | null>,
};

function emptyCache(): Cache {
  return { rows: {}, total: null, files: null, key: null, counts: {} };
}

const ORDERS: { value: ChangesOrder, label: string }[] = [
  { value: "path", label: "Path" },
  { value: "name", label: "File name" },
  { value: "change", label: "Kind of change" },
];

const TONES: Record<StatusRow["change"], string> = { A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, "!": styles.Conflict };

export function splitPath(path: string): { folder: string, name: string } {
  const trimmed = path.endsWith("/") ? path.slice(0, -1) : path;
  const cut = trimmed.lastIndexOf("/");
  return cut < 0 ? { folder: "", name: path } : { folder: trimmed.slice(0, cut + 1), name: path.slice(cut + 1) };
}

function keyOf(row: ListRow): string {
  return row.row === "folder" ? folderKey(row.path) : fileKey(row.path);
}

// Added and removed lines, each only when there are some.
function Lines(props: { lines: LineCounts }) {
  return (
    <span class={styles.Lines}>
      <Show when={props.lines.added > 0}><span class={styles.LinesAdded}>+{props.lines.added}</span></Show>
      <Show when={props.lines.removed > 0}><span class={styles.LinesRemoved}>-{props.lines.removed}</span></Show>
    </span>
  );
}

// Ctrl+click, Cmd+click on macOS.
function addsToPick(event: MouseEvent | KeyboardEvent): boolean {
  return IS_MAC ? event.metaKey : event.ctrlKey;
}

// Every changed file in one list, like GitHub Desktop, flat or in folders. A checked file goes into the next commit,
// and nothing is written to git until then. Several rows can be picked, and the menu, Space and Delete act on all of
// them.
function ChangesList(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const status = createMemo(() => tab()?.status ?? null);
  const filter = createMemo(() => tab()?.filter ?? "");
  const conflicts = createMemo(() => status()?.conflicts ?? 0);
  const conflictsOnly = createMemo(() => tab()?.conflictsOnly ?? false);
  const narrowed = createMemo(() => conflictsOnly() || filter() !== "");
  const order = createMemo(() => git.changesOrder());
  const inTree = createMemo(() => git.changesView() === "tree");
  const opened = createMemo(() => tab()?.opened ?? []);
  const orderLabel = createMemo(() => ORDERS.find(option => option.value === order())?.label ?? "Path");
  const cacheKey = createMemo(() => `${status()?.version ?? 0}|${filter()}|${conflictsOnly()}|${order()}|${tab()?.edits ?? 0}|${tab()?.picks ?? 0}|${inTree() ? opened().join("\n") : "-"}`);
  const [cache, writeCache] = createStore<Cache>(emptyCache());
  const [scroll, setScroll] = createSignal<VirtualScroll | null>(null, { ownedWrite: true });
  // Pages asked for under `askedKey`. Rows from before stay on screen until theirs arrive, so the list never blanks.
  // Plain values, since answers that arrive later only compare with them.
  const asked = new Set<number>();
  let askedKey = "";
  // Rows put in the cache for `loadedKey`. Picking ranges only trusts those, not the old rows still on screen.
  const loaded = new Set<number>();
  let loadedKey = "";

  // The whole flat list is as long as the list, so it's known before the first page.
  const exact = createMemo(() => !narrowed() && !inTree());
  const total = createMemo(() => (exact() ? status()?.all ?? 0 : cache.total ?? status()?.all ?? 0));
  const shownFiles = createMemo(() => (exact() ? status()?.all ?? 0 : cache.files ?? 0));
  const allState = createMemo<Included>(() => {
    const current = status();
    if (!current || current.included === 0) return "none";
    return current.included === current.all && current.partly === 0 ? "all" : "some";
  });
  const allLabel = createMemo(() => {
    const putIn = allState() !== "all";
    if (narrowed()) return putIn ? "Put the files shown in" : "Leave the files shown out";
    return putIn ? "Put every file in" : "Leave every file out";
  });
  const working = createMemo(() => {
    const busy = tab()?.busy;
    return busy?.kind === "files" ? busy.label : null;
  });
  const heading = createMemo(() => {
    const current = status();
    if (!current) return "";
    if (narrowed()) return `${plural(shownFiles(), "file")} shown of ${current.all}`;
    if (current.included === current.all) return plural(current.all, "changed file");
    return `${current.included} of ${plural(current.all, "changed file")}`;
  });
  const pickedNote = createMemo(() => ((tab()?.pickedCount ?? 0) > 1 ? `${tab()!.pickedCount} picked` : null));
  // The whole list's lines, kept with the checkout they're for so another repository's never show.
  const [totals, setTotals] = createSignal<{ checkout: string, lines: LineCounts } | null>(null);
  const shownTotals = createMemo(() => {
    const known = totals();
    const lines = known && known.checkout === tab()?.checkout ? known.lines : null;
    return lines && (lines.added > 0 || lines.removed > 0) ? lines : null;
  });
  let totalsKey = "";
  let countingTotals = false;

  // One count at a time, since the first one reads every file. A list that changed meanwhile is counted again after.
  async function loadTotals() {
    if (countingTotals) return;
    countingTotals = true;
    try {
      for (;;) {
        const key = totalsKey;
        const checkout = untrack(() => tab()?.checkout);
        if (!checkout) return;
        const lines = await safeInvoke("git_status_totals", { checkout }).catch(() => undefined);
        if (totalsKey !== key) continue;
        if (lines) setTotals({ checkout, lines });
        return;
      }
    } finally {
      countingTotals = false;
    }
  }

  createEffect(
    () => {
      const checkout = tab()?.checkout ?? null;
      return [checkout, `${checkout}|${status()?.version ?? 0}|${tab()?.edits ?? 0}`] as const;
    },
    ([checkout, key]) => {
      totalsKey = key;
      if (checkout) void loadTotals();
    },
  );

  function rowsAsk(from: number, count: number) {
    return untrack(() => {
      const current = tab();
      if (!current?.checkout) return null;
      return safeInvoke("git_status_rows", {
        checkout: current.checkout,
        section: "all",
        from,
        count,
        ...git.listShown(current),
        tree: inTree() ? [...opened()] : null,
      });
    });
  }

  async function loadChunk(key: string, chunk: number) {
    const checkout = untrack(() => tab()?.checkout);
    if (!checkout || asked.has(chunk)) return;
    asked.add(chunk);
    try {
      const page = await rowsAsk(chunk * CHUNK, CHUNK);
      if (!page || askedKey !== key) return;
      putPage(key, page, chunk * CHUNK);
      const paths = page.rows.filter(row => row.row === "file").map(row => row.path);
      const folders = page.rows.filter(row => row.row === "folder").map(row => row.path);
      void loadCounts(key, paths, () => safeInvoke("git_status_counts", { checkout, section: "all", paths }));
      void loadCounts(key, folders.map(folderKey), () => safeInvoke("git_folder_counts", { checkout, folders }));
    } catch {
      if (askedKey === key) asked.delete(chunk);
    }
  }

  // A row keeps its object when the same kind comes back, so what reads it doesn't run again.
  function putPage(key: string, page: StatusPage, from: number) {
    if (loadedKey !== key) {
      loadedKey = key;
      loaded.clear();
    }
    page.rows.forEach((_, offset) => loaded.add(from + offset));
    writeCache(state => {
      state.total = page.total;
      state.files = page.files;
      state.key = key;
      page.rows.forEach((row, offset) => {
        const kept = state.rows[from + offset];
        if (kept && kept.row === row.row) Object.assign(kept, row);
        else state.rows[from + offset] = row;
      });
    });
  }

  // Kept by a file's path, or a folder's `folderKey`, since a folded untracked folder is a file ending with "/" too.
  async function loadCounts(key: string, keys: string[], ask: () => Promise<(LineCounts | null)[]>) {
    if (keys.length === 0) return;
    const counts = await ask().catch(() => null);
    if (!counts || askedKey !== key) return;
    writeCache(state => {
      keys.forEach((at, offset) => {
        const kept = state.counts[at];
        const fresh = counts[offset];
        if (kept && fresh) Object.assign(kept, fresh);
        else state.counts[at] = fresh;
      });
    });
  }

  // Loads the rows near the screen, all of them again when the list or what's checked changed. The size of a filtered
  // list or a tree is only known from its first page.
  createEffect(
    () => {
      const current = scroll();
      return [cacheKey(), current?.position() ?? 0, current?.size().height ?? 0, total(), exact()] as const;
    },
    ([key, position, height, rows, known]) => {
      if (key !== askedKey) {
        askedKey = key;
        asked.clear();
      }
      if (!known) void loadChunk(key, 0);
      const first = Math.floor(position / ROW_HEIGHT);
      const last = Math.min(rows, Math.ceil((position + height) / ROW_HEIGHT) + 10);
      for (let chunk = Math.floor(first / CHUNK); chunk * CHUNK < last; chunk++) void loadChunk(key, chunk);
    },
  );

  // A row of the list as it is now, or undefined while only an older list's row is in its place.
  function currentRow(at: number): ListRow | undefined {
    return loadedKey === untrack(cacheKey) && loaded.has(at) ? cache.rows[at] : undefined;
  }

  function indexOf(key: string | null | undefined): number {
    if (!key) return -1;
    for (const at of loaded) {
      const row = currentRow(at);
      if (row && keyOf(row) === key) return at;
    }
    return -1;
  }

  // The keys of rows `from` to `to`, loading the ones not seen yet. Null when the list changed meanwhile.
  async function keysBetween(from: number, to: number): Promise<string[] | null> {
    const key = untrack(cacheKey);
    const keys: string[] = [];
    let at = from;
    while (at <= to) {
      const row = currentRow(at);
      if (row) {
        keys.push(keyOf(row));
        at += 1;
        continue;
      }
      const page = await (rowsAsk(at, Math.min(RANGE_CHUNK, to - at + 1)) ?? Promise.resolve(null)).catch(() => null);
      if (!page || untrack(cacheKey) !== key || page.rows.length === 0) return null;
      keys.push(...page.rows.map(keyOf));
      at += page.rows.length;
    }
    return keys;
  }

  function reveal(index: number) {
    scroll()?.revealSpan(index * ROW_HEIGHT, ROW_HEIGHT);
  }

  // A conflict picked from outside the list. Its row is only there once the list with its folders open came, and the
  // list only has a height while its view shows.
  createEffect(
    () => {
      const wanted = tab()?.reveal ?? null;
      const ready = cache.key === cacheKey() && (scroll()?.size().height ?? 0) > 0;
      return ready ? wanted : null;
    },
    wanted => {
      if (wanted === null) return;
      reveal(wanted);
      git.revealed(props.tabId);
    },
  );

  function pickOne(index: number) {
    const row = cache.rows[index];
    if (!row) return;
    git.pick(props.tabId, [keyOf(row)], keyOf(row));
    reveal(index);
    if (row.row === "file") prepareAround(index);
  }

  // From the anchor to this row. With Ctrl held the range is added to what's picked.
  async function pickRange(index: number, adding: boolean) {
    const current = tab();
    const anchor = current?.anchor ?? current?.focus ?? null;
    const from = indexOf(anchor);
    const row = cache.rows[index];
    if (!row || from < 0) {
      pickOne(index);
      return;
    }
    const keys = await keysBetween(Math.min(from, index), Math.max(from, index));
    if (!keys) return;
    const kept = adding ? Object.keys(tab()?.picked ?? {}) : [];
    git.pick(props.tabId, [...new Set([...kept, ...keys])], keyOf(row), anchor);
    reveal(index);
  }

  // The count on screen can still be an older list's, so Rust is asked.
  async function pickAll() {
    const first = await (rowsAsk(0, 1) ?? Promise.resolve(null)).catch(() => null);
    const count = first?.total ?? 0;
    if (count === 0) return;
    const keys = await keysBetween(0, count - 1);
    if (!keys) return;
    git.pick(props.tabId, keys, tab()?.focus ?? keys[0], tab()?.anchor ?? keys[0]);
  }

  // Shift+click and Ctrl+click pick rows, so the browser shouldn't select text with them too.
  function keepTextUnselected(event: MouseEvent) {
    if (event.shiftKey || addsToPick(event)) event.preventDefault();
  }

  function onRowClick(event: MouseEvent, index: number) {
    const row = cache.rows[index];
    if (!row) return;
    if (event.shiftKey) void pickRange(index, addsToPick(event));
    else if (addsToPick(event)) git.togglePick(props.tabId, keyOf(row));
    else pickOne(index);
  }

  // Compares the files next to the selected one, so going there with the arrow keys finds them ready.
  function prepareAround(index: number) {
    const checkout = tab()?.checkout;
    if (!checkout) return;
    const paths = [index + 1, index + 2, index - 1].map(near => cache.rows[near]).filter(row => row?.row === "file").map(row => row!.path);
    if (paths.length > 0) void safeInvoke("git_diff_prepare", { checkout, section: "all", paths, whitespace: "show" }).catch(() => undefined);
  }

  // The box answers at once. Rust's rows replace it right after.
  async function toggle(row: ListRow) {
    const included = !row.full;
    const index = indexOf(keyOf(row));
    writeCache(state => {
      if (!state.rows[index]) return;
      state.rows[index].included = included ? "all" : "none";
      state.rows[index].full = included;
    });
    if (row.row === "file") {
      void git.setIncluded(props.tabId, [row.path], included);
      return;
    }
    const found = await git.pickedRows(props.tabId, [folderKey(row.path)]);
    if (found) void git.setIncluded(props.tabId, found.paths, included);
  }

  // Space on picked rows: all in, unless all of them already are.
  async function togglePicked() {
    const current = tab();
    if (!current) return;
    const keys = Object.keys(current.picked);
    if (keys.length === 1) {
      const row = cache.rows[indexOf(keys[0])];
      if (row) void toggle(row);
      return;
    }
    const rows = keys.map(key => cache.rows[indexOf(key)]).filter((row): row is ListRow => Boolean(row));
    const included = !rows.every(row => row.full);
    const found = await git.pickedRows(props.tabId);
    if (found) void git.setIncluded(props.tabId, found.paths, included);
  }

  async function discardPicked() {
    const found = await git.pickedRows(props.tabId);
    if (found) void git.discard(props.tabId, found.paths);
  }

  function toggleAll() {
    void git.setAllIncluded(props.tabId, allState() !== "all");
  }

  // The folder a row is in: the nearest row above it that's less deep.
  function parentOf(index: number): number {
    const depth = cache.rows[index]?.depth ?? 0;
    for (let at = index - 1; at >= 0; at--) {
      const row = cache.rows[at];
      if (row?.row === "folder" && row.depth < depth) return at;
    }
    return -1;
  }

  function onKeyDown(event: KeyboardEvent) {
    const current = tab();
    if (!current) return;
    if (event.key === "a" && addsToPick(event)) {
      void pickAll();
      event.preventDefault();
      return;
    }
    const index = Math.max(0, indexOf(current.focus));
    const row = cache.rows[index];
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const next = Math.max(0, Math.min(total() - 1, current.focus ? index + (event.key === "ArrowDown" ? 1 : -1) : 0));
      if (event.shiftKey) void pickRange(next, false);
      else pickOne(next);
    } else if (event.key === "ArrowRight" && row?.row === "folder") {
      if (row.open) pickOne(index + 1);
      else git.toggleFolder(props.tabId, row.path);
    } else if (event.key === "ArrowLeft" && row && inTree()) {
      if (row.row === "folder" && row.open) git.toggleFolder(props.tabId, row.path);
      else if (parentOf(index) >= 0) pickOne(parentOf(index));
    } else if (event.key === "Enter" && row?.row === "folder") {
      git.toggleFolder(props.tabId, row.path);
    } else if (event.key === " " && current.pickedCount > 0) {
      void togglePicked();
    } else if (event.key === "Delete" && current.pickedCount > 0) {
      void discardPicked();
    } else if (event.key === "Escape" && current.pickedCount > 1 && current.focus) {
      git.pick(props.tabId, [current.focus], current.focus);
    } else {
      return;
    }
    event.preventDefault();
  }

  function openOrderMenu(event: MouseEvent) {
    openMenuBelow(event.currentTarget as HTMLElement, ORDERS.map(option => ({
      label: option.label,
      icon: option.value === order() ? Check : undefined,
      onSelect: () => void git.setChangesOrder(option.value),
    })));
  }

  function openRowMenu(event: MouseEvent, index: number) {
    const row = cache.rows[index];
    if (!row) return;
    if (!tab()?.picked[keyOf(row)]) pickOne(index);
    const current = tab();
    if (row.row === "file" && current?.pickedCount === 1) {
      openFileMenu(event, row);
      return;
    }
    void openPickedMenu(event, row.row === "folder" && current?.pickedCount === 1 ? row : null);
  }

  function sideItems(paths: string[]): MenuItem[] {
    const going = tab()?.status?.branch.operation;
    const ours = going?.ours ?? "Current";
    const theirs = going?.theirs ?? "Incoming";
    return [
      { label: `Use ${ours}'s version`, icon: Check, onSelect: () => void git.takeSide(props.tabId, paths, "ours") },
      { label: `Use ${theirs}'s version`, icon: Check, onSelect: () => void git.takeSide(props.tabId, paths, "theirs") },
    ];
  }

  function openFileMenu(event: MouseEvent, row: FileListRow) {
    const items: MenuItem[] = [];
    if (row.submodule) {
      items.push(
        { label: "Open the submodule", icon: Box, onSelect: () => void git.openSubmodule(props.tabId, row.path) },
        { label: "Check out the commit this repository has", icon: RefreshCw, onSelect: event => void git.checkOutRecordedCommit(props.tabId, row.path, event) },
        { separator: true },
      );
    }
    if (row.change === "!") items.push(...sideItems([row.path]), { label: "Mark as resolved", icon: CircleCheck, onSelect: () => void git.stage(props.tabId, [row.path]) });
    items.push({ label: "Discard changes", icon: Undo2, danger: true, onSelect: () => void git.discard(props.tabId, [row.path]) });
    if (row.change !== "!") items.push({ label: "Stash", icon: Archive, onSelect: () => git.openNewStash(props.tabId, [row.path]) });
    if (row.kind === "untracked") items.push({ label: "Ignore", icon: EyeOff, onSelect: () => void git.ignore(props.tabId, [row.path]) });
    // Blame needs the file on disk and a commit that had it.
    const blameAt = row.change === "D" || row.kind === "untracked" ? false : null;
    items.push({ separator: true }, ...fileMenuItems(props.tabId, row.path, blameAt));
    useContextMenuState.openContextMenu(event, items);
  }

  // For several rows, or a folder. Acts on every file they stand for.
  async function openPickedMenu(event: MouseEvent, folder: FolderListRow | null) {
    const found = await git.pickedRows(props.tabId);
    if (!found || found.paths.length === 0) return;
    const { paths, conflicts, untracked } = found;
    const files = plural(paths.length, "file");
    const items: MenuItem[] = [
      { label: `Put ${files} in the commit`, icon: Check, onSelect: () => void git.setIncluded(props.tabId, paths, true) },
      { label: `Leave ${files} out of the commit`, icon: Minus, onSelect: () => void git.setIncluded(props.tabId, paths, false) },
      { separator: true },
    ];
    if (conflicts.length > 0) items.push(...sideItems(conflicts), { label: `Mark ${plural(conflicts.length, "conflict")} as resolved`, icon: CircleCheck, onSelect: () => void git.stage(props.tabId, conflicts) });
    items.push({ label: `Discard changes to ${files}`, icon: Undo2, danger: true, onSelect: () => void git.discard(props.tabId, paths) });
    if (conflicts.length === 0) items.push({ label: `Stash ${files}`, icon: Archive, onSelect: () => git.openNewStash(props.tabId, paths) });
    if (untracked.length > 0) items.push({ label: `Ignore ${plural(untracked.length, "new file")}`, icon: EyeOff, onSelect: () => void git.ignore(props.tabId, untracked) });
    items.push({ separator: true });
    if (folder) {
      const path = folder.path.slice(0, -1);
      items.push(
        folderEditorMenuItem({ tabId: props.tabId, path }),
        { label: revealLabel, icon: FolderOpen, onSelect: () => void git.revealPath(props.tabId, path) },
        { separator: true },
        historyMenuItem(props.tabId, path, true),
        { separator: true },
        { label: "Copy path", icon: ClipboardCopy, onSelect: () => void copyText(path) },
        { label: "Copy full path", icon: Copy, onSelect: () => void copyText(git.fullPath(props.tabId, path)) },
      );
    } else {
      items.push(
        { label: "Copy paths", icon: ClipboardCopy, onSelect: () => void copyText(paths.join("\n")) },
        { label: "Copy full paths", icon: Copy, onSelect: () => void copyText(paths.map(path => git.fullPath(props.tabId, path)).join("\n")) },
      );
    }
    useContextMenuState.openContextMenu(event, items);
  }

  function fileRow(index: number, row: () => FileListRow) {
    const picked = createMemo(() => Boolean(tab()?.picked[fileKey(row().path)]));
    // In the tree the folders are rows of their own.
    const parts = createMemo(() => (inTree() ? { folder: "", name: splitPath(row().path).name } : splitPath(row().path)));
    const nameAt = createMemo(() => Array.from(splitPath(row().path).folder).length);
    const counts = createMemo(() => cache.counts[row().path]);
    const checkLabel = createMemo(() => {
      const current = row();
      if (current.workOnly) return "Can't be committed here: the changes are inside the submodule. Commit them in the submodule first.";
      if (current.submodule && current.included === "some") return "Its new commit goes in. The changes inside the submodule don't: commit them in the submodule first.";
      return current.full ? "Leave out of the commit" : "Put in the commit";
    });
    const tip = createMemo(() => {
      const current = row();
      if (current.change === "!") return `${current.path} has a conflict. Fran marks it resolved once its conflict markers are gone.`;
      return current.original ? `${current.path} from ${current.original}` : current.path;
    });

    return (
      <div
        class={[styles.FileRow, { [styles.Selected]: picked() }]}
        style={{ "--depth": row().depth }}
        role="option"
        aria-selected={picked() ? "true" : "false"}
        onMouseDown={keepTextUnselected}
        onClick={event => onRowClick(event, index)}
        onContextMenu={event => openRowMenu(event, index)}
      >
        <Show when={inTree()}>
          <span class={styles.Twisty} />
        </Show>
        <CheckBox state={row().included} label={checkLabel()} disabled={row().workOnly} onToggle={() => void toggle(row())} />
        <span class={[styles.Letter, TONES[row().change]]}>{row().change}</span>
        <span ref={fullTextTooltip(tip, childCutsOff)} class={styles.SplitPath}>
          <Show when={parts().folder}>
            <span class={styles.Folder}><Highlight text={parts().folder} matched={row().path} query={filter()} /></span>
          </Show>
          <span class={styles.Name}>
            <Highlight text={parts().name} matched={row().path} offset={nameAt()} query={filter()} />
          </span>
          <Show when={row().original}>
            {original => <span class={[styles.Folder, styles.Original]}>from {original()}</span>}
          </Show>
        </span>
        <Show when={counts()}>{lines => <Lines lines={lines()} />}</Show>
      </div>
    );
  }

  function folderRow(index: number, row: () => FolderListRow) {
    const picked = createMemo(() => Boolean(tab()?.picked[folderKey(row().path)]));
    const counts = createMemo(() => cache.counts[folderKey(row().path)]);
    const checkLabel = createMemo(() => (row().full ? "Leave the folder out of the commit" : "Put the folder in the commit"));
    const twistyLabel = createMemo(() => (row().open ? "Close" : "Open"));
    // Where the shown name starts in the whole path, for marking what the filter matched.
    const nameAt = createMemo(() => Array.from(row().path).length - Array.from(row().name).length - 1);

    return (
      <div
        class={[styles.FileRow, styles.FolderRow, { [styles.Selected]: picked() }]}
        style={{ "--depth": row().depth }}
        role="option"
        aria-selected={picked() ? "true" : "false"}
        aria-expanded={row().open ? "true" : "false"}
        onMouseDown={keepTextUnselected}
        onClick={event => onRowClick(event, index)}
        onDblClick={() => git.toggleFolder(props.tabId, row().path)}
        onContextMenu={event => openRowMenu(event, index)}
      >
        <button
          type="button"
          class={[styles.Twisty, { [styles.Open]: row().open }]}
          aria-label={twistyLabel()}
          onClick={event => {
            event.stopPropagation();
            git.toggleFolder(props.tabId, row().path);
          }}
          onDblClick={event => event.stopPropagation()}
        >
          <ChevronRight size={13} />
        </button>
        <CheckBox state={row().included} label={checkLabel()} onToggle={() => void toggle(row())} />
        <span class={styles.FolderIcon}><Folder size={14} /></span>
        <span ref={fullTextTooltip(() => row().path)} class={styles.Path}>
          <Highlight text={row().name} matched={row().path} offset={nameAt()} query={filter()} />
        </span>
        <Show when={row().conflicts > 0}>
          <span class={styles.FolderConflicts} ref={tooltip(() => `${plural(row().conflicts, "conflict")} inside`)}>!{row().conflicts}</span>
        </Show>
        <Show when={counts()}>{lines => <Lines lines={lines()} />}</Show>
        <span class={styles.FolderCount} ref={tooltip(() => plural(row().files, "changed file"))}>{row().files}</span>
      </div>
    );
  }

  function listRow(index: number) {
    const row = createMemo(() => cache.rows[index]);
    const file = createMemo(() => {
      const current = row();
      return current?.row === "file" ? current : null;
    });
    const folder = createMemo(() => {
      const current = row();
      return current?.row === "folder" ? current : null;
    });
    return (
      <Show when={file()} fallback={<Show when={folder()} fallback={<div class={styles.Placeholder} />}>{current => folderRow(index, current)}</Show>}>
        {current => fileRow(index, current)}
      </Show>
    );
  }

  const conflictsText = createMemo(() => `${plural(conflicts(), "file")} with conflicts`);
  const viewLabel = createMemo(() => (inTree() ? "Show as a list" : "Show in folders"));
  const listClass = createMemo(() => (inTree() ? `${styles.List} ${styles.Tree}` : styles.List));

  return (
    <div class={styles.Changes}>
      <div class={styles.Filter}>
        <Input
          value={filter()}
          onValue={value => git.narrowList(props.tabId, { filter: value })}
          placeholder="Filter files"
          clearable
          bare
          before={<Search size={14} />}
          after={
            <>
              <button type="button" class={styles.SortToggle} ref={tooltip(() => "Sort the files")} onClick={openOrderMenu}>
                <ArrowDownUp size={12} />
                {orderLabel()}
              </button>
              <button
                type="button"
                class={[styles.SortToggle, styles.ViewToggle]}
                ref={tooltip(viewLabel)}
                aria-label={viewLabel()}
                onClick={() => void git.setChangesView(inTree() ? "list" : "tree")}
              >
                <Show when={inTree()} fallback={<ListTree size={13} />}>
                  <List size={13} />
                </Show>
              </button>
            </>
          }
        />
      </div>
      <Show when={conflicts() > 0}>
        <div class={styles.ConflictsBar}>
          <span ref={fullTextTooltip(conflictsText)} class={styles.ConflictsText}>{conflictsText()}</span>
          <Switch label="Only these" checked={conflictsOnly()} onChange={on => git.narrowList(props.tabId, { conflictsOnly: on })} />
          <Button size="sm" variant="subtle" tooltip="Go to the next conflict" onClick={() => void git.nextConflict(props.tabId)}>Next</Button>
        </div>
      </Show>
      <Show when={(status()?.all ?? 0) > 0}>
        <div class={styles.AllRow}>
          <CheckBox state={allState()} label={allLabel()} onToggle={toggleAll} />
          <span class={styles.AllText}>{heading()}</span>
          <Show when={shownTotals()}>{lines => <Lines lines={lines()} />}</Show>
          <Show when={working()} fallback={<Show when={pickedNote()}>{note => <span class={styles.PickedNote}>{note()}</span>}</Show>}>
            {label => (
              <span class={styles.SectionWorking}>
                <Spinner size={12} />
                {label()}
              </span>
            )}
          </Show>
        </div>
      </Show>
      <Show when={status() && !status()!.fresh}>
        <div class={styles.Stale}>Looking for changes</div>
      </Show>
      <VirtualList
        count={total()}
        rowHeight={ROW_HEIGHT}
        label="Changed files"
        multiselectable
        class={listClass()}
        onReady={setScroll}
        onKeyDown={onKeyDown}
      >
        {index => (
          // A string, so the first row isn't taken for nothing and a row is only made again for another place.
          <Show when={String(index())} keyed>
            {at => listRow(Number(at))}
          </Show>
        )}
      </VirtualList>
    </div>
  );
}

export default ChangesList;
