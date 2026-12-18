import styles from "./Git.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { Box, ClipboardCopy, FileQuestion, Files, FolderGit, RefreshCw } from "@core/icons";
import useGitState from "@core/states/gitState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo, plural } from "@core/helpers";
import { DiffSource, openDiffSource } from "@core/helpers/git/diffSource";
import { CommitFileRow, DiffMode, OpenedDiff, OpenedTextDiff, SubmoduleChanges } from "@core/types";
import DiffView from "@core/components/DiffView/DiffView";
import { firstDiffOptions } from "@core/components/DiffView/metrics";
import Button from "@core/components/Button/Button";
import EmptyState from "@core/components/EmptyState/EmptyState";
import Spinner from "@core/components/Spinner/Spinner";
import { childCutsOff, fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import { AuthorBadges, AuthorNames } from "./AuthorBadge";
import { splitPath } from "./ChangesList";
import { fileMenuItems } from "./fileMenu";

const TAB_WIDTH = 4;
const TICK_MS = 30_000;
const TONES: Record<string, string> = { A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, C: styles.Renamed, T: styles.Modified, "!": styles.Conflict };

type Picked = { kind: "committed" | "uncommitted", path: string };
type Row = Picked & { change: string, original: string | null };
type Shown = { checkout: string, path: string, opened: OpenedDiff, source: DiffSource | null };
// One commit's files, and the opened submodule they were read from.
type CommitFiles = { inner: string, commit: string, files: CommitFileRow[] };
type Moved = { before: string, ids: string[], after: string };

function short(id: string | null): string {
  return id ? id.slice(0, 7) : "nothing";
}

function committedRows(files: CommitFileRow[]): Row[] {
  return files.map(file => ({ kind: "committed", path: file.path, change: file.status, original: file.original }));
}

function allRows(changes: SubmoduleChanges): Row[] {
  return [...committedRows(changes.files), ...changes.uncommitted.map(file => ({ kind: "uncommitted" as const, path: file.path, change: file.change, original: null }))];
}

function sameRow(a: Picked | null, b: Picked | null): boolean {
  return a?.kind === b?.kind && a?.path === b?.path;
}

function CommitId(props: { id: string }) {
  return (
    <button type="button" class={styles.CopyId} ref={tooltip(() => "Copy the commit's id")} onClick={() => void copyText(props.id)}>
      {short(props.id)}
    </button>
  );
}

// What a submodule moved by: the commits between its old and new commit, the files they changed together or the ones
// of the commit picked, and work in its folder that isn't committed there. Diffs open here from the submodule's own
// repository. `changes` is true in the one list, where it can be opened and updated.
function SubmoduleDiff(props: { tabId: string, path: string, old: string | null, new: string | null, mode: DiffMode, wrap: boolean, changes: boolean }) {
  const git = useGitState;
  const checkout = createMemo(() => git.tab(props.tabId)?.checkout ?? null);
  const [found, setFound] = createSignal<SubmoduleChanges | null>(null, { ownedWrite: true });
  const [failed, setFailed] = createSignal<string | null>(null, { ownedWrite: true });
  // Null shows all of them together.
  const [commit, setCommit] = createSignal<string | null>(null, { ownedWrite: true });
  const [commitFiles, setCommitFiles] = createSignal<CommitFiles | null>(null, { ownedWrite: true });
  const [picked, setPicked] = createSignal<Picked | null>(null, { ownedWrite: true });
  const [shown, setShown] = createSignal<Shown | null>(null, { ownedWrite: true });
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  let request = 0;
  let side: HTMLDivElement | undefined;

  function closeInner(changes: SubmoduleChanges | null) {
    if (changes?.inner) void safeInvoke("git_close", { checkout: changes.inner }).catch(() => undefined);
  }

  // The file picked stays picked while it's still listed.
  function keepPicked(rows: Row[]) {
    const before = picked();
    if (rows.some(row => sameRow(row, before))) return;
    setPicked(rows[0] ? { kind: rows[0].kind, path: rows[0].path } : null);
  }

  // In the one list, work inside the submodule shows up as edits.
  const edits = createMemo(() => (props.changes ? git.tab(props.tabId)?.edits ?? 0 : 0));

  createEffect(() => [checkout(), props.path, props.old, props.new, edits()] as const, ([parent, path, old, next]) => {
    if (!parent) return;
    const ask = ++request;
    void safeInvoke("git_submodule_changes", { checkout: parent, path, old, new: next })
      .then(changes => {
        if (ask !== request) {
          closeInner(changes);
          return;
        }
        closeInner(found());
        setFound(changes);
        setFailed(null);
        if (changes.commits.some(item => item.id === commit())) return;
        setCommit(null);
        keepPicked(allRows(changes));
      })
      .catch(error => {
        if (ask === request) setFailed(errorMessage(error));
      });
  });

  // Read again with each opened submodule, since the diffs open from its list.
  createEffect(() => [found()?.inner ?? null, commit()] as const, ([inner, id]) => {
    if (!inner || !id) return undefined;
    let current = true;
    void safeInvoke("git_commit_files", { checkout: inner, commit: id, renames: "limited" })
      .then(list => {
        if (!current) return;
        setCommitFiles({ inner, commit: id, files: list.files });
        keepPicked(committedRows(list.files));
      })
      .catch(error => {
        if (current) git.reportError(props.tabId, error);
      });
    return () => {
      current = false;
    };
  });

  onCleanup(() => {
    clearInterval(ticker);
    request++;
    fileRequest++;
    closeShown(shown());
    closeInner(found());
  });

  function closeShown(current: Shown | null) {
    if (current?.opened.kind === "text") void safeInvoke("git_diff_close", { checkout: current.checkout, diff: current.opened.id }).catch(() => undefined);
  }

  // Null while the picked commit's files are read.
  const rows = createMemo<Row[] | null>(() => {
    const changes = found();
    const id = commit();
    if (!changes) return null;
    if (!id) return allRows(changes);
    const files = commitFiles();
    return files?.commit === id ? committedRows(files.files) : null;
  });
  const committed = createMemo(() => rows()?.filter(row => row.kind === "committed") ?? []);
  const uncommitted = createMemo(() => rows()?.filter(row => row.kind === "uncommitted") ?? []);

  let fileRequest = 0;
  createEffect(() => [found(), commit(), commitFiles(), picked()] as const, ([changes, id, files, file]) => {
    const inner = changes?.inner;
    // The diff on screen stays while a commit's files are read.
    if (inner && id && (files?.commit !== id || files.inner !== inner)) return;
    const ask = ++fileRequest;
    if (!inner || !file) {
      closeShown(untrack(shown));
      setShown(null);
      return;
    }
    const options = untrack(() => firstDiffOptions(props.mode, TAB_WIDTH, props.wrap));
    const opening = file.kind === "committed"
      ? safeInvoke("git_commit_diff_open", { checkout: inner, commit: id ?? changes.range, path: file.path, whitespace: "show", options })
      : safeInvoke("git_diff_open", { checkout: inner, path: file.path, section: "all", whitespace: "show", options });
    void opening.then(opened => {
      if (ask !== fileRequest) {
        closeShown({ checkout: inner, path: file.path, opened, source: null });
        return;
      }
      closeShown(shown());
      setShown({ checkout: inner, path: file.path, opened, source: opened.kind === "text" ? openDiffSource(inner, opened.id, options) : null });
    }).catch(error => {
      if (ask === fileRequest) git.reportError(props.tabId, error);
    });
  });

  const moved = createMemo<Moved>(() => {
    const changes = found();
    if (!changes) return { before: failed() ?? "Reading the submodule", ids: [], after: "" };
    const next = props.new ?? (changes.range.split("..")[1] || null);
    const old = props.old ? [props.old] : [];
    if (!props.old) return { before: "Added at", ids: next ? [next] : [], after: "" };
    if (!props.new && !changes.setUp) return { before: "Removed, it was at", ids: old, after: "" };
    if (changes.missing.length > 0) return { before: "It doesn't have", ids: changes.missing, after: " yet. Fetch in it to see what moved." };
    const count = changes.commits.length;
    if (count === 0) return { before: changes.uncommitted.length > 0 ? "On the same commit, with work that isn't committed" : "On the same commit", ids: [], after: "" };
    const ids = next ? [...old, next] : old;
    return { before: `${plural(count, "commit")} ${changes.back ? "back" : "ahead"},`, ids, after: changes.onRemote || changes.back ? "" : ", not on its remote yet" };
  });
  const joint = createMemo(() => (found()?.missing.length ? " and " : " to "));

  // Only when the submodule sits on another commit, and never when that would strand commits that are only here.
  const canReset = createMemo(() => {
    const changes = found();
    if (!changes?.setUp || !props.old) return false;
    if (changes.missing.length > 0) return true;
    return changes.commits.length > 0 && (changes.back || changes.onRemote);
  });
  const resetLabel = createMemo(() => {
    const changes = found();
    if (changes?.setUp === false) return "Set up";
    return `${changes?.commits.length && !changes.back ? "Go back to" : "Check out"} ${short(props.old)}`;
  });

  function open() {
    void git.openSubmodule(props.tabId, props.path);
  }

  function pickCommit(id: string | null) {
    if (id === commit()) return;
    setCommit(id);
    const changes = found();
    if (!id && changes) keepPicked(allRows(changes));
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const list = rows() ?? [];
    const at = list.findIndex(row => sameRow(row, picked()));
    const next = Math.max(0, Math.min(list.length - 1, at + (event.key === "ArrowDown" ? 1 : -1)));
    if (!list[next]) return;
    setPicked({ kind: list[next].kind, path: list[next].path });
    side?.querySelectorAll("[role=option]")[next]?.scrollIntoView({ block: "nearest" });
  }

  function openFileMenu(event: MouseEvent, row: Row) {
    const opener: MenuItem[] = props.changes ? [{ label: "Open the submodule", icon: FolderGit, onSelect: open }, { separator: true }] : [];
    useContextMenuState.openContextMenu(event, [...opener, ...fileMenuItems(props.tabId, `${props.path}/${row.path}`, false, false)]);
  }

  function fileRow(row: () => Row) {
    const selected = createMemo(() => sameRow(row(), picked()));
    const parts = createMemo(() => splitPath(row().path));
    const tip = createMemo(() => (row().original ? `${row().path}, from ${row().original}` : row().path));
    return (
      <div
        class={[styles.FileRow, styles.SubmoduleRow, { [styles.Selected]: selected() }]}
        role="option"
        aria-selected={selected() ? "true" : "false"}
        onMouseDown={event => event.button === 0 && setPicked({ kind: row().kind, path: row().path })}
        onContextMenu={event => openFileMenu(event, row())}
      >
        <span class={[styles.Letter, TONES[row().change] ?? ""]}>{row().change}</span>
        <span ref={fullTextTooltip(tip, childCutsOff)} class={styles.SplitPath}>
          <Show when={parts().folder}>
            <span class={styles.Folder}>{parts().folder}</span>
          </Show>
          <span class={styles.Name}>{parts().name}</span>
        </span>
      </div>
    );
  }

  return (
    <div class={styles.Commit}>
      <div class={styles.SubmoduleHeader}>
        <Box size={15} class={styles.SubmoduleIcon} />
        <span class={styles.CommitText}>
          <span ref={fullTextTooltip(() => props.path)} class={styles.CommitTitle}>{props.path}</span>
          <span class={styles.CommitMeta}>
            {moved().before}
            <For each={moved().ids}>
              {(id, index) => <>{index() === 0 ? " " : joint()}<CommitId id={id} /></>}
            </For>
            {moved().after}
          </span>
        </span>
        <Show when={props.changes}>
          <Show when={found()?.setUp}>
            <Button size="sm" onClick={open}>
              <FolderGit size={14} />
              Open
            </Button>
          </Show>
          <Show when={found()?.setUp === false || canReset()}>
            <Button
              size="sm"
              tooltip={found()?.setUp === false ? undefined : `Puts ${props.path} back on ${short(props.old)}, the commit this repository has for it`}
              onClick={event => void (found()?.setUp === false ? git.updateSubmodules(props.tabId, [props.path]) : git.checkOutRecordedCommit(props.tabId, props.path, event))}
            >
              <RefreshCw size={14} />
              {resetLabel()}
            </Button>
          </Show>
        </Show>
      </div>
      <Switch>
        <Match when={found()?.setUp === false}>
          <div class={styles.Center}>
            <EmptyState icon={Box} title={`${props.path} isn't set up`} description="Its repository isn't cloned into its folder yet, so what moved can't be read." />
          </div>
        </Match>
        <Match when={found()}>
          {changes => (
            <div class={styles.CommitBody}>
              <div
                ref={element => {
                  side = element;
                }}
                class={[styles.CommitFiles, styles.SubmoduleList]}
                tabindex="0"
                role="listbox"
                aria-label="Files changed in the submodule"
                onKeyDown={onKeyDown}
              >
                <Show when={changes().commits.length > 0}>
                  <div class={[styles.CompareRange, styles.SubmoduleAll, { [styles.Selected]: commit() === null }]} onMouseDown={event => event.button === 0 && pickCommit(null)}>
                    <Files size={14} />
                    <span class={styles.CompareRangeText}>All changes</span>
                  </div>
                  <div class={styles.SubmoduleGroup}>{changes().back ? "Commits dropped" : "Commits"}</div>
                  <For each={changes().commits} keyed={item => item.id}>
                    {item => (
                      <div class={[styles.CommitRow, styles.SubmoduleCommit, { [styles.Selected]: commit() === item().id }]} onMouseDown={event => event.button === 0 && pickCommit(item().id)}
                        onContextMenu={event => useContextMenuState.openContextMenu(event, [{ label: "Copy commit id", icon: ClipboardCopy, onSelect: () => void copyText(item().id) }])}
                      >
                        <AuthorBadges commit={item()} repository={changes().place} />
                        <span class={styles.CommitText}>
                          <span ref={fullTextTooltip(() => item().subject)} class={styles.CommitSubject}>{item().subject}</span>
                          <span class={styles.CommitMeta}><AuthorNames commit={item()} /> · {formatAgo(item().authoredAt * 1000, now())}</span>
                        </span>
                      </div>
                    )}
                  </For>
                </Show>
                <Show when={committed().length > 0}>
                  <div class={styles.SubmoduleGroup}>{commit() ? "Files it changed" : "Files they changed"}</div>
                  <For each={committed()} keyed={row => row.path}>{fileRow}</For>
                </Show>
                <Show when={uncommitted().length > 0}>
                  <div class={styles.SubmoduleGroup}>Not committed in it</div>
                  <For each={uncommitted()} keyed={row => row.path}>{fileRow}</For>
                </Show>
              </div>
              <div class={styles.CommitDiff}>
                <Switch>
                  <Match when={shown()?.opened.kind === "text" && shown()?.source ? shown() : null} keyed>
                    {text => <DiffView source={text.source!} opened={text.opened as OpenedTextDiff} path={text.path} mode={props.mode} wrap={props.wrap} tab={TAB_WIDTH} />}
                  </Match>
                  <Match when={shown()}>
                    <div class={styles.Center}>
                      <EmptyState icon={FileQuestion} title="No text to compare" description={shown()?.path} />
                    </div>
                  </Match>
                  <Match when={picked() || rows() === null}>
                    <div class={styles.Center}>
                      <Spinner size={16} />
                    </div>
                  </Match>
                  <Match when={true}>
                    <div class={styles.Center}>
                      <span class={styles.Hint}>No files changed</span>
                    </div>
                  </Match>
                </Switch>
              </div>
            </div>
          )}
        </Match>
      </Switch>
    </div>
  );
}

export default SubmoduleDiff;
