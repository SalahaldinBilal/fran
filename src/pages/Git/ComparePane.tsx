import styles from "./Git.module.scss";
import { Show, createMemo } from "solid-js";
import { ClipboardCopy, GitCompareArrows } from "@core/icons";
import useGitState, { CompareSlot } from "@core/states/gitState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { plural } from "@core/helpers";
import { copyText } from "@core/helpers/clipboard";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import DiffPane from "./DiffPane";
import { fileMenuItems } from "./fileMenu";

const ROW_HEIGHT = 28;

const TONES: Record<string, string> = { A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, C: styles.Renamed, T: styles.Modified };

// The files that differ between two compared branches, tags or commits, and the diff of one of them.
// `incoming` is a dialog's, named as the other going into the base.
function ComparePane(props: { tabId: string, of: CompareSlot }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const merging = createMemo(() => props.of === "incoming");
  const compare = createMemo(() => tab()?.[props.of] ?? null);
  const result = createMemo(() => compare()?.result ?? null);
  const files = createMemo(() => result()?.files ?? null);
  const title = createMemo(() => {
    const current = compare();
    if (!current) return "";
    if (merging()) return `${current.other} into ${current.base}`;
    return `${current.base} ${current.direct ? "and" : "to"} ${current.other}`;
  });
  const meta = createMemo(() => {
    const current = compare();
    const shown = result();
    if (!current || !shown) return "";
    const how = current.direct ? "Everything that differs" : `What ${current.other} changed since it split from ${current.base}`;
    return `${how} · ${plural(shown.files.length, "file")}`;
  });
  const selectedIndex = createMemo(() => files()?.findIndex(file => file.path === compare()?.file) ?? -1);

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const list = files() ?? [];
    const next = list[Math.max(0, Math.min(list.length - 1, selectedIndex() + (event.key === "ArrowDown" ? 1 : -1)))];
    if (next) git.selectCompareFile(props.tabId, props.of, next.path);
  }

  // A dialog covers the views that history and blame open in.
  function menuItems(path: string, deleted: boolean): MenuItem[] {
    if (merging()) return [{ label: "Copy path", icon: ClipboardCopy, onSelect: () => void copyText(path) }];
    return fileMenuItems(props.tabId, path, deleted ? false : result()?.otherId ?? false);
  }

  return (
    <Show
      when={result()}
      fallback={
        <div class={styles.Center}>
          <Show when={compare()?.loading} fallback={<span class={styles.Hint}>{merging() ? compare()?.error ?? "" : "Pick two branches, tags or commits to compare"}</span>}>
            <Spinner size={16} />
          </Show>
        </div>
      }
    >
      <div class={styles.Commit}>
        <div class={styles.CommitHeader}>
          <span class={styles.StashIcon}>
            <GitCompareArrows size={16} />
          </span>
          <span ref={fullTextTooltip(title)} class={styles.CommitTitle}>{title()}</span>
          <span ref={fullTextTooltip(meta)} class={styles.CommitMeta}>{meta()}</span>
        </div>
        <div class={styles.CommitBody}>
          <div class={styles.CommitFiles}>
            <Show when={result()?.renamesSkipped}>
              <div class={styles.RenameNote}>
                <span>Too many files to look for renames, so moved files show as deleted and added</span>
              </div>
            </Show>
            <Show when={(files()?.length ?? 0) > 0} fallback={<div class={styles.Center}><span class={styles.Hint}>No files differ</span></div>}>
              <VirtualList count={files()?.length ?? 0} rowHeight={ROW_HEIGHT} class={styles.List} label="Files that differ" onKeyDown={onKeyDown}>
                {index => {
                  const file = createMemo(() => files()?.[index()]);
                  const path = createMemo(() => file()?.path ?? "");
                  const tip = createMemo(() => (file()?.original ? `${path()}, from ${file()?.original}` : path()));
                  return (
                    <div
                      class={[styles.FileRow, { [styles.Selected]: index() === selectedIndex() }]}
                      onMouseDown={() => git.selectCompareFile(props.tabId, props.of, path())}
                      onContextMenu={event => {
                        git.selectCompareFile(props.tabId, props.of, path());
                        useContextMenuState.openContextMenu(event, menuItems(path(), file()?.status === "D"));
                      }}
                    >
                      <span class={[styles.Letter, TONES[file()?.status ?? ""] ?? ""]}>{file()?.status}</span>
                      <span ref={fullTextTooltip(tip)} class={styles.Path}>{path()}</span>
                    </div>
                  );
                }}
              </VirtualList>
            </Show>
          </div>
          <div class={styles.CommitDiff}>
            <DiffPane tabId={props.tabId} of={props.of} />
          </div>
        </div>
      </div>
    </Show>
  );
}

export default ComparePane;
