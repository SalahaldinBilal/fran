import styles from "./Git.module.scss";
import { createEffect, createMemo, createSignal } from "solid-js";
import useGitState, { FilesOf, filesOf } from "@core/states/gitState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { openDiffSource } from "@core/helpers/git/diffSource";
import DiffStack, { StackedFile } from "@core/components/DiffView/DiffStack";
import { Picking } from "@core/components/DiffView/DiffBody";
import { DiffMode, DiffOptions, OpenedDiff, PickedLines } from "@core/types";
import { discardLines, holds, pickLines } from "./lines";

const TONES: Record<string, string> = { A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, C: styles.Renamed, T: styles.Modified, "!": styles.Conflict };

type Listed = { path: string, change: string };

// The changed files, or with `of` the picked commit's or stash's, all under each other in one scroll. `only` keeps
// the changed files to these paths, for a folder or several rows picked in the list.
// `countFrom` gets how many files the stack shows, which the filter can make fewer than the list's.
function AllFiles(props: { tabId: string, of?: FilesOf, only?: string[], mode: DiffMode, wrap: boolean, tab: number, countFrom: (count: () => number) => void }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const shownFiles = createMemo(() => {
    const current = tab();
    return props.of && current ? filesOf(current, props.of) : null;
  });
  const [changed, setChanged] = createSignal<Listed[]>([], { ownedWrite: true });
  // Per path, the open diff whose lines are picked and the lines left out of the commit.
  const [offs, setOffs] = createSignal<ReadonlyMap<string, { diff: number, off: PickedLines }>>(new Map(), { ownedWrite: true });
  let request = 0;

  // A new list, filter or order reads the paths again.
  const wantedList = createMemo(() => {
    const current = tab();
    if (props.of || !current?.checkout) return null;
    return { checkout: current.checkout, version: current.status?.version ?? 0, filter: current.filter, order: git.changesOrder() };
  });

  createEffect(wantedList, wanted => {
    if (!wanted) return;
    const ask = ++request;
    void safeInvoke("git_status_paths", { checkout: wanted.checkout, filter: wanted.filter || null, order: wanted.order })
      .then(found => {
        if (ask === request) setChanged(found);
      })
      .catch(error => git.reportError(props.tabId, error));
  });

  const only = createMemo(() => (props.only ? new Set(props.only) : null));

  const listed = createMemo<Listed[]>(() => {
    const kept = only();
    if (!props.of) return kept ? changed().filter(file => kept.has(file.path)) : changed();
    return (shownFiles()?.files ?? []).map(file => ({ path: file.path, change: file.status }));
  });

  const changes = createMemo(() => new Map(listed().map(file => [file.path, file.change])));

  props.countFrom(() => listed().length);

  // Both only go up, so their sum changes whenever either does. A commit is only opened again once renames are known.
  const version = createMemo(() => {
    const current = tab();
    if (!current) return 0;
    return props.of ? shownFiles()?.version ?? 0 : current.edits + current.checks;
  });

  function rememberOff(path: string, opened: OpenedDiff) {
    setOffs(known => {
      const next = new Map(known);
      if (opened.kind === "text" && opened.partial && opened.off) next.set(path, { diff: opened.id, off: opened.off });
      else next.delete(path);
      return next;
    });
  }

  async function pick(path: string, lines: PickedLines, included: boolean) {
    const checkout = tab()?.checkout;
    const known = offs().get(path);
    if (!checkout || !known) return;
    const left = await pickLines(props.tabId, checkout, known.diff, lines, included);
    if (left) {
      setOffs(current => {
        const still = current.get(path);
        return still?.diff === known.diff ? new Map(current).set(path, { diff: known.diff, off: left }) : current;
      });
    }
  }

  function pickingFor(path: string): Picking | undefined {
    if (props.of || !offs().has(path)) return undefined;
    return {
      isIncluded: (side, line) => !holds(offs().get(path)?.off[side] ?? [], line),
      onPick: (lines, included) => void pick(path, lines, included),
      onDiscard: lines => {
        const checkout = tab()?.checkout;
        const known = offs().get(path);
        if (checkout && known) void discardLines(props.tabId, checkout, known.diff, lines);
      },
    };
  }

  async function open(path: string, options: DiffOptions) {
    const current = tab();
    const checkout = current?.checkout;
    if (!checkout) throw new Error("This repository isn't open anymore");
    const commit = shownFiles()?.id;
    const opened = props.of && commit
      ? await safeInvoke("git_commit_diff_open", { checkout, commit, path, whitespace: "show", options })
      : await safeInvoke("git_diff_open", { checkout, path, section: "all", whitespace: "show", options });
    if (!props.of) rememberOff(path, opened);
    return { opened, source: opened.kind === "text" ? openDiffSource(checkout, opened.id) : null };
  }

  const files = createMemo<StackedFile[]>(() => {
    const at = version();
    return listed().map(file => ({
      key: file.path,
      version: at,
      path: file.path,
      changed: null,
      open: options => open(file.path, options),
      get picking() {
        return pickingFor(file.path);
      },
    }));
  });

  // The file picked in the list scrolls into view.
  const [api, setApi] = createSignal<{ showFile: (key: string) => void } | null>(null, { ownedWrite: true });
  const selectedPath = createMemo(() => (props.of ? shownFiles()?.file : tab()?.selected?.path) ?? null);
  createEffect(() => [api(), selectedPath(), files().length > 0] as const, ([ready, path, any]) => {
    if (ready && path && any) queueMicrotask(() => ready.showFile(path));
  });

  return (
    <DiffStack
      files={files()}
      mode={props.mode}
      wrap={props.wrap}
      tab={props.tab}
      onReady={setApi}
      header={file => (
        <span class={styles.StackHeader}>
          <span class={[styles.Letter, TONES[changes().get(file.path) ?? ""] ?? ""]}>{changes().get(file.path)}</span>
          <span class={styles.StackPath}>{file.path}</span>
        </span>
      )}
    />
  );
}

export default AllFiles;
