import styles from "./Git.module.scss";
import { Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { CodeXml, Columns2, Contrast, FileClock, FileQuestion, Files, ImageIcon, Layers, Rows2, SquareSplitHorizontal, TextSelect } from "@core/icons";
import { MenuItem } from "@core/states/contextMenuState";
import useGitState, { FilesOf, filesOf } from "@core/states/gitState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import useToastState from "@core/states/toastState";
import useSettingsState from "@core/states/settingsState";
import { formatBytes, plural } from "@core/helpers";
import { DiffSource, openDiffSource } from "@core/helpers/git/diffSource";
import { DiffMode, DiffOptions, GitSection, LineRange, OpenedDiff, OpenedTextDiff, PickedLines } from "@core/types";
import DiffView from "@core/components/DiffView/DiffView";
import { firstDiffOptions } from "@core/components/DiffView/metrics";
import { ConflictMarks, Picking, SelectedLines } from "@core/components/DiffView/DiffBody";
import Button from "@core/components/Button/Button";
import EmptyState from "@core/components/EmptyState/EmptyState";
import SegmentedControl from "@core/components/SegmentedControl/SegmentedControl";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import NoChanges from "./NoChanges";
import ImageDiff, { ImageMode, isImagePath } from "./ImageDiff";
import AllFiles from "./AllFiles";
import PickedPane from "./PickedPane";
import SubmoduleDiff from "./SubmoduleDiff";
import ConflictPane from "./ConflictPane";
import { discardLines, holds, pickLines } from "./lines";
import { editorMenuItem } from "./fileMenu";

const TAB_WIDTH = 4;
const COMPUTING_AFTER_MS = 100;

type Shown = {
  // Section and path, to tell a new file from the same one opened again.
  key: string,
  checkout: string,
  // Null for a file of a commit.
  section: GitSection | null,
  path: string,
  opened: OpenedDiff,
  source: DiffSource | null,
  startAt: number,
  // Goes up when the file may have changed, so a picture is read again.
  version: number,
  commit: string | null,
};

type Wanted = { checkout: string, section: GitSection | null, commit: string | null, path: string, version: number, edits: number };

const MODES = [
  { value: "unified" as DiffMode, label: "Unified", icon: Rows2 },
  { value: "split" as DiffMode, label: "Split", icon: Columns2 },
];

const IMAGE_MODES = [
  { value: "twoUp" as ImageMode, label: "2-up", icon: Columns2 },
  { value: "swipe" as ImageMode, label: "Swipe", icon: SquareSplitHorizontal },
  { value: "onion" as ImageMode, label: "Onion skin", icon: Layers },
  { value: "difference" as ImageMode, label: "Difference", icon: Contrast },
];

const PICTURE_OR_TEXT = [
  { value: false, label: "Image", icon: ImageIcon },
  { value: true, label: "Text", icon: CodeXml },
];

// Whether each side has a file, as far as the opened diff tells.
function sidesOf(opened: OpenedDiff): { old: boolean, new: boolean } {
  if (opened.kind === "text") return { old: opened.oldBytes > 0, new: opened.newBytes > 0 };
  if (opened.kind === "binary") return { old: opened.old > 0, new: opened.new > 0 };
  return { old: false, new: false };
}

// Opening a file again after it changed gives a new diff. When nothing in it changed, the one on screen stays.
function sameDiff(a: OpenedDiff, b: OpenedDiff): boolean {
  if (a.kind !== "text" || b.kind !== "text") return JSON.stringify(a) === JSON.stringify(b);
  return a.added === b.added && a.removed === b.removed && a.changes === b.changes && a.oldBytes === b.oldBytes && a.newBytes === b.newBytes;
}

function closeDiff(checkout: string, opened: OpenedDiff) {
  if (opened.kind === "text") void safeInvoke("git_diff_close", { checkout, diff: opened.id }).catch(() => undefined);
}

type DiffPaneProps = {
  tabId: string,
  of?: FilesOf,
  path?: string,
  only?: string[],
  conflicts?: ConflictMarks,
  // Items for a line of the new side, in place of the ones the view would have.
  lineMenu?: (path: string, line: number, selected: SelectedLines | null) => MenuItem[],
};

// The selected changed file, or with `of` the selected file of the picked commit or stash. `path` shows that changed
// file instead of the selected one, and `only` keeps the all files view to these paths, for the picked rows' view.
// A folder or several picked rows are listed like a commit's files, each with its diff.
function DiffPane(props: DiffPaneProps) {
  const manyPicked = createMemo(() => {
    const current = useGitState.tab(props.tabId);
    return !props.of && props.path === undefined && current !== undefined && current.pickedCount > 0 && current.selected === null;
  });
  const [conflicted, setConflicted] = createSignal<Set<string>>(new Set(), { ownedWrite: true });
  createEffect(() => {
    const current = useGitState.tab(props.tabId);
    return { checkout: current?.checkout ?? null, version: current?.status?.version ?? 0, conflicts: current?.status?.conflicts ?? 0 };
  }, wanted => {
    if (props.of || !wanted.checkout || wanted.conflicts === 0) {
      setConflicted(new Set<string>());
      return;
    }
    safeInvoke("git_status_paths", { checkout: wanted.checkout, filter: null, order: null, conflictsOnly: true }).then(
      listed => setConflicted(new Set(listed.map(row => row.path))),
      () => setConflicted(new Set<string>()),
    );
  });
  const conflictPath = createMemo(() => {
    if (props.of || props.path !== undefined) return null;
    const path = useGitState.tab(props.tabId)?.selected?.path ?? null;
    return path !== null && conflicted().has(path) ? path : null;
  });
  return (
    <Show when={!manyPicked()} fallback={<PickedPane tabId={props.tabId} />}>
      <Show when={conflictPath()} fallback={<FileDiff {...props} />}>
        {path => <ConflictPane tabId={props.tabId} path={path()} diff={marks => <FileDiff {...props} conflicts={marks} />} />}
      </Show>
    </Show>
  );
}

function FileDiff(props: DiffPaneProps) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const shownFiles = createMemo(() => {
    const current = tab();
    return props.of && current ? filesOf(current, props.of) : null;
  });
  const [shown, setShown] = createSignal<Shown | null>(null, { ownedWrite: true });
  const [computing, setComputing] = createSignal(false, { ownedWrite: true });
  const [failed, setFailed] = createSignal<string | null>(null, { ownedWrite: true });
  const [mode, setMode] = createSignal<DiffMode>("unified");
  const wrap = createMemo(() => useSettingsState.settings.git.wrapLines);
  const [allFiles, setAllFiles] = createSignal(false);
  let request = 0;
  let position = 0;

  const showsAll = createMemo(() => {
    if (!allFiles()) return false;
    if (props.only) return props.only.length > 0;
    return props.of ? (shownFiles()?.files?.length ?? 0) > 0 : (tab()?.status?.all ?? 0) > 0;
  });

  const [stackCount, setStackCount] = createSignal<(() => number) | null>(null, { ownedWrite: true });
  const allCount = createMemo(() => stackCount()?.() ?? 0);

  const wanted = createMemo<Wanted | null>(() => {
    const current = tab();
    const checkout = current?.checkout;
    if (!checkout || showsAll()) return null;
    // A commit never changes. It's only opened again once renames are known, since an added file may turn out to be a moved one.
    const files = shownFiles();
    if (files) return files.id && files.file ? { checkout, section: null, commit: files.id, path: files.file, version: 0, edits: files.version } : null;
    const selected = props.path !== undefined ? { section: "all" as GitSection, path: props.path } : current.selected;
    if (!selected) return null;
    // Both only go up, so their sum changes whenever either does.
    return { checkout, section: selected.section, commit: null, path: selected.path, version: current.status?.version ?? 0, edits: current.edits + current.checks };
  });

  function openDiff(next: Wanted, options: DiffOptions): Promise<OpenedDiff> {
    if (next.commit) return safeInvoke("git_commit_diff_open", { checkout: next.checkout, commit: next.commit, path: next.path, whitespace: "show", options });
    return safeInvoke("git_diff_open", { checkout: next.checkout, path: next.path, section: next.section ?? "all", whitespace: "show", options });
  }

  async function load(next: Wanted) {
    const id = ++request;
    const key = `${next.commit ?? next.section}|${next.path}`;
    const current = untrack(shown);
    const options = untrack(() => firstDiffOptions(mode(), TAB_WIDTH, wrap()));
    const sameFile = current?.key === key && current.checkout === next.checkout;
    const timer = setTimeout(() => {
      if (id === request) setComputing(true);
    }, COMPUTING_AFTER_MS);
    try {
      const opened = await openDiff(next, options);
      if (id !== request) {
        closeDiff(next.checkout, opened);
        return;
      }
      setFailed(null);
      // Also when the diff on screen stays: the file's box may have been checked or unchecked meanwhile.
      setOff(opened.kind === "text" && opened.off ? opened.off : { old: [], new: [] });
      if (opened.kind === "text" && opened.reset) useToastState.pushToast(`A line you left out of ${next.path} was edited, so its new version is in`);
      // Counts say nothing about whether a picture changed.
      if (sameFile && current && !isImagePath(next.path) && sameDiff(current.opened, opened)) {
        closeDiff(next.checkout, opened);
        return;
      }
      const source = opened.kind === "text" ? openDiffSource(next.checkout, opened.id, options) : null;
      const version = next.version + next.edits;
      setShown({ key, checkout: next.checkout, section: next.section, path: next.path, opened, source, startAt: sameFile ? position : 0, version, commit: next.commit });
      if (current) closeDiff(current.checkout, current.opened);
    } catch (error) {
      if (id !== request) return;
      if (current) closeDiff(current.checkout, current.opened);
      setShown(null);
      setFailed(errorMessage(error));
    } finally {
      clearTimeout(timer);
      if (id === request) setComputing(false);
    }
  }

  // The viewer follows a change of mode by itself, so only another file or a change to it opens the diff again.
  createEffect(wanted, next => {
    if (next) {
      void load(next);
      return;
    }
    request += 1;
    const current = untrack(shown);
    if (current) closeDiff(current.checkout, current.opened);
    setShown(null);
    setFailed(null);
  });

  onCleanup(() => {
    const current = shown();
    if (current) closeDiff(current.checkout, current.opened);
  });

  // The open file's changed lines that are left out of the commit.
  const [off, setOff] = createSignal<PickedLines>({ old: [], new: [] });

  async function pick(lines: PickedLines, included: boolean) {
    const current = shown();
    if (!current || current.opened.kind !== "text") return;
    const left = await pickLines(props.tabId, current.checkout, current.opened.id, lines, included);
    if (left && shown() === current) setOff(left);
  }

  // Lines are picked in the one list's diffs. A conflict is resolved in the file first.
  const picking = createMemo<Picking | undefined>(() => {
    const current = shown();
    if (!current || current.opened.kind !== "text" || !current.opened.partial || current.opened.off === null) return undefined;
    const diff = current.opened.id;
    return {
      isIncluded: (side, line) => !holds(off()[side], line),
      onPick: (lines, included) => void pick(lines, included),
      onDiscard: lines => void discardLines(props.tabId, current.checkout, diff, lines),
    };
  });

  const nothingChanged = createMemo(() => {
    if (props.of) return false;
    const status = tab()?.status;
    return status !== null && status !== undefined && status.all === 0;
  });
  const changedCount = createMemo(() => (props.of || props.path !== undefined ? 0 : tab()?.status?.all ?? 0));

  // A changed file's new side is the file on disk, so its lines are where the editor opens, and its history starts at
  // the last commit's version of the line. A commit's lines have their history from that commit.
  const lineMenu = createMemo(() => {
    const current = shown();
    const path = current?.path;
    const own = props.lineMenu;
    if (path && own) return (line: number, _old: number | null, selected: SelectedLines | null) => own(path, line, selected);
    if (!path || (props.of && props.of !== "history")) return undefined;
    if (props.of === "history") {
      const commit = current.commit;
      if (!commit) return undefined;
      return (line: number, _old: number | null, selected: SelectedLines | null) => [
        selected ? lineHistoryItem({ path, from: selected.from, to: selected.to, commit }) : lineHistoryItem({ path, from: line, to: line, commit }),
      ];
    }
    const head = tab()?.status?.branch.commit ?? null;
    return (line: number, old: number | null, selected: SelectedLines | null) => {
      const shown = selected ? `History of lines ${selected.from} to ${selected.to}` : `History of line ${line}`;
      const range = selected ? selected.old : old === null ? null : { from: old, to: old };
      return [
        editorMenuItem(props.tabId, path, line),
        range && head ? lineHistoryItem({ path, ...range, commit: head }, shown) : { label: shown, icon: FileClock, hint: "Not committed yet", disabled: true, onSelect: () => undefined },
      ];
    };
  });

  function lineHistoryItem(lines: LineRange, label = lines.from === lines.to ? `History of line ${lines.from}` : `History of lines ${lines.from} to ${lines.to}`): MenuItem {
    return { label, icon: FileClock, onSelect: () => git.showLineHistory(props.tabId, lines) };
  }


  const [imageMode, setImageMode] = createSignal<ImageMode>("twoUp");
  const [asText, setAsText] = createSignal(false);

  // An SVG, or a picture kept in LFS, opens as text too and can be shown either way.
  const textOrPicture = createMemo(() => {
    const current = shown();
    return current !== null && current.opened.kind === "text" && isImagePath(current.path);
  });

  const asPicture = createMemo(() => {
    const current = shown();
    if (!current || !isImagePath(current.path)) return false;
    return current.opened.kind === "binary" || (current.opened.kind === "text" && !asText());
  });

  const bothSides = createMemo(() => {
    const current = shown();
    if (!current) return false;
    const sides = sidesOf(current.opened);
    return sides.old && sides.new;
  });

  const counts = createMemo(() => {
    const opened = shown()?.opened;
    return opened?.kind === "text" && !asPicture() ? { added: opened.added, removed: opened.removed } : null;
  });

  return (
    <div class={styles.Diff}>
      <Show when={showsAll() || shown() || computing()}>
        <div class={styles.DiffHeader}>
          <Show
            when={showsAll()}
            fallback={
              <span ref={fullTextTooltip(() => shown()?.path ?? tab()?.selected?.path)} class={styles.DiffPath}>
                {shown()?.path ?? tab()?.selected?.path}
              </span>
            }
          >
            <span class={styles.DiffPath}>{plural(allCount(), "file")}</span>
          </Show>
          <Show when={!showsAll() && counts()}>
            {lines => (
              <span class={styles.Lines}>
                <span class={styles.LinesAdded}>+{lines().added}</span>
                <span class={styles.LinesRemoved}>-{lines().removed}</span>
              </span>
            )}
          </Show>
          <div class={styles.Spacer} />
          <Show when={computing()}>
            <span class={styles.Busy}>
              <Spinner size={13} />
              Computing
            </span>
          </Show>
          <Show when={!showsAll() && textOrPicture()}>
            <SegmentedControl value={asText()} options={PICTURE_OR_TEXT} onChange={setAsText} />
          </Show>
          <Button icon size="sm" active={allFiles()} tooltip={allFiles() ? "Show one file" : "Show all files in one scroll"} onClick={() => setAllFiles(!allFiles())}>
            <Files size={15} />
          </Button>
          <Show
            when={!showsAll() && asPicture()}
            fallback={
              <>
                <SegmentedControl value={mode()} options={MODES} onChange={setMode} />
                <Button icon size="sm" active={wrap()} tooltip={wrap() ? "Don't wrap lines" : "Wrap lines"} onClick={() => void useSettingsState.updateGit({ wrapLines: !wrap() })}>
                  <TextSelect size={15} />
                </Button>
              </>
            }
          >
            <Show when={bothSides()}>
              <SegmentedControl value={imageMode()} options={IMAGE_MODES} onChange={setImageMode} />
            </Show>
          </Show>
        </div>
      </Show>
      <div class={styles.DiffBody}>
        <Switch>
          {/* Made again for another commit or stash, since the same path in both would keep the first one's diff. */}
          <Match when={showsAll() ? shownFiles()?.id ?? "changes" : null} keyed>
            {() => <AllFiles tabId={props.tabId} of={props.of} only={props.only} mode={mode()} wrap={wrap()} tab={TAB_WIDTH} countFrom={count => setStackCount(() => count)} />}
          </Match>
          <Match when={failed()}>
            {message => (
              <div class={styles.Center}>
                <EmptyState icon={FileQuestion} title="Nothing to show" description={message()} />
              </div>
            )}
          </Match>
          <Match when={shown()}>
            {current => (
              <Switch>
                <Match when={asPicture()}>
                  <ImageDiff checkout={current().checkout} path={current().path} commit={current().commit} version={current().version} mode={imageMode()} />
                </Match>
                <Match when={current().opened.kind === "text" && current().source ? current() : null} keyed>
                  {text => (
                    <DiffView
                      source={text.source!}
                      opened={text.opened as OpenedTextDiff}
                      path={text.path}
                      mode={mode()}
                      wrap={wrap()}
                      tab={TAB_WIDTH}
                      picking={props.conflicts ? undefined : picking()}
                      conflicts={props.conflicts}
                      lineMenu={lineMenu()}
                      startAt={text.startAt}
                      onScrolled={top => {
                        position = top;
                      }}
                    />
                  )}
                </Match>
                <Match when={current().opened.kind === "binary" || current().opened.kind === "tooLarge"}>
                  <div class={styles.Center}>
                    <EmptyState
                      icon={FileQuestion}
                      title={current().opened.kind === "binary" ? "Binary file" : "Too large to show"}
                      description={sizes(current().opened)}
                    />
                  </div>
                </Match>
                <Match when={current().opened.kind === "submodule" ? current().opened as Extract<OpenedDiff, { kind: "submodule" }> : null}>
                  {opened => <SubmoduleDiff tabId={props.tabId} path={current().path} old={opened().old} new={opened().new} mode={mode()} wrap={wrap()} changes={!props.of} />}
                </Match>
              </Switch>
            )}
          </Match>
          <Match when={!computing() && nothingChanged()}>
            <NoChanges tabId={props.tabId} />
          </Match>
          <Match when={!computing() && changedCount() > 0}>
            <NoChanges tabId={props.tabId} changed={changedCount()} />
          </Match>
          <Match when={!computing()}>
            <div class={styles.Center}>
              <span class={styles.Hint}>Pick a file to see its changes</span>
            </div>
          </Match>
        </Switch>
      </div>
    </div>
  );
}

function sizes(opened: OpenedDiff): string {
  if (opened.kind !== "binary" && opened.kind !== "tooLarge") return "";
  if (opened.old === 0) return formatBytes(opened.new);
  if (opened.new === 0) return `${formatBytes(opened.old)}, deleted`;
  return `${formatBytes(opened.old)} before, ${formatBytes(opened.new)} now`;
}

export default DiffPane;
