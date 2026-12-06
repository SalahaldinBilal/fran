import styles from "./Git.module.scss";
import { Show, createEffect, createMemo, createSignal, untrack } from "solid-js";
import useGitState from "@core/states/gitState";
import useContextMenuState from "@core/states/contextMenuState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { fileMenuItems } from "./fileMenu";
import DiffPane from "./DiffPane";

const ROW_HEIGHT = 28;

const TONES: Record<string, string> = { A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, C: styles.Renamed, T: styles.Modified, "!": styles.Conflict };

type Listed = { path: string, change: string };

// A folder or several rows picked in the changes list: their files listed like a commit's, and the diff of one.
function PickedPane(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const [files, setFiles] = createSignal<Listed[] | null>(null, { ownedWrite: true });
  const [chosen, setChosen] = createSignal<string | null>(null, { ownedWrite: true });
  let request = 0;

  // The picked rows, a new list, the filter or the order read the files again.
  const wanted = createMemo(() => {
    const current = tab();
    if (!current?.checkout) return null;
    return [current.checkout, Object.keys(current.picked).join("\n"), current.status?.version ?? 0, current.picks, current.filter, git.changesOrder()].join("|");
  });

  createEffect(wanted, key => {
    if (key === null) return;
    const ask = ++request;
    void untrack(async () => {
      const current = tab();
      const checkout = current?.checkout;
      const rows = await git.pickedRows(props.tabId);
      if (!checkout || !rows) return null;
      const all = await safeInvoke("git_status_paths", { checkout, filter: current.filter || null, order: git.changesOrder() });
      const picked = new Set(rows.paths);
      return all.filter(file => picked.has(file.path));
    })
      .then(found => {
        if (ask !== request || !found) return;
        setFiles(found);
        // The file looked at stays while it's still picked.
        const before = chosen();
        if (!before || !found.some(file => file.path === before)) setChosen(found[0]?.path ?? null);
      })
      .catch(error => git.reportError(props.tabId, error));
  });

  const paths = createMemo(() => (files() ?? []).map(file => file.path));
  const chosenIndex = createMemo(() => paths().indexOf(chosen() ?? ""));

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const list = paths();
    const next = list[Math.max(0, Math.min(list.length - 1, chosenIndex() + (event.key === "ArrowDown" ? 1 : -1)))];
    if (next) setChosen(next);
  }

  return (
    <div class={styles.Commit}>
      <div class={styles.CommitBody}>
        <div class={styles.CommitFiles}>
          <Show when={files()} fallback={<div class={styles.Center}><Spinner size={16} /></div>}>
            {list => (
              <VirtualList count={list().length} rowHeight={ROW_HEIGHT} class={styles.List} label="Picked files" onKeyDown={onKeyDown}>
                {index => {
                  const file = createMemo(() => list()[index()]);
                  const path = createMemo(() => file()?.path ?? "");
                  return (
                    <div
                      class={[styles.FileRow, { [styles.Selected]: index() === chosenIndex() }]}
                      onMouseDown={() => setChosen(path())}
                      onContextMenu={event => {
                        setChosen(path());
                        useContextMenuState.openContextMenu(event, fileMenuItems(props.tabId, path()));
                      }}
                    >
                      <span class={[styles.Letter, TONES[file()?.change ?? ""] ?? ""]}>{file()?.change}</span>
                      <span ref={fullTextTooltip(path)} class={styles.Path}>{path()}</span>
                    </div>
                  );
                }}
              </VirtualList>
            )}
          </Show>
        </div>
        <div class={styles.CommitDiff}>
          <Show when={chosen()} fallback={<div class={styles.Center}><span class={styles.Hint}>No files picked</span></div>}>
            {path => <DiffPane tabId={props.tabId} path={path()} only={paths()} />}
          </Show>
        </div>
      </div>
    </div>
  );
}

export default PickedPane;
