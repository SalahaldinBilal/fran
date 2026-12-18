import styles from "./Git.module.scss";
import { Show, createMemo } from "solid-js";
import { Archive, ArchiveRestore, Ellipsis, FileInput } from "@core/icons";
import useGitState, { stashTitle } from "@core/states/gitState";
import useContextMenuState from "@core/states/contextMenuState";
import { plural } from "@core/helpers";
import { formatDateTime } from "@core/helpers/dates";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import DiffPane from "./DiffPane";
import { fileMenuItems } from "./fileMenu";
import { stashMenuItems } from "./StashList";
import { openMenuBelow } from "./RepoPicker";

const ROW_HEIGHT = 28;

const TONES: Record<string, string> = { A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, C: styles.Renamed, T: styles.Modified };

// The picked stash: its name, where and when it was made, its files and the diff of one of them.
function StashPane(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const stash = createMemo(() => tab()?.stashes?.find(item => item.id === tab()?.stash) ?? null);
  const files = createMemo(() => tab()?.stashFiles ?? null);
  const title = createMemo(() => (stash() ? stashTitle(stash()!) : ""));
  const meta = createMemo(() => {
    const current = stash();
    if (!current) return "";
    const where = current.branch ? `On ${current.branch} · ` : "";
    return `${where}${formatDateTime(current.createdAt * 1000)} · ${plural(current.files, "file")}`;
  });
  const selectedIndex = createMemo(() => files()?.findIndex(file => file.path === tab()?.stashFile) ?? -1);

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const list = files() ?? [];
    const next = list[Math.max(0, Math.min(list.length - 1, selectedIndex() + (event.key === "ArrowDown" ? 1 : -1)))];
    if (next) git.selectStashFile(props.tabId, next.path);
  }

  return (
    <Show
      when={stash()}
      fallback={
        <div class={styles.Center}>
          <span class={styles.Hint}>{tab()?.stashes?.length === 0 ? "Stashed changes show here" : "Pick a stash to see what's in it"}</span>
        </div>
      }
    >
      {shown => (
        <div class={styles.Commit}>
          <div class={styles.CommitHeader}>
            <span class={styles.StashIcon}>
              <Archive size={16} />
            </span>
            <span ref={fullTextTooltip(title)} class={styles.CommitTitle}>{title()}</span>
            <span class={styles.CommitMeta}>
              {meta()} · <span class={styles.CommitId}>{shown().id.slice(0, 7)}</span>
            </span>
            <div class={styles.StashActions}>
              <Button size="sm" variant="primary" onClick={() => void git.applyStash(props.tabId, shown(), true)}>
                <ArchiveRestore size={14} />
                Pop
              </Button>
              <Button size="sm" onClick={() => void git.applyStash(props.tabId, shown(), false)}>Apply</Button>
              <Button icon size="sm" tooltip="More" onClick={event => openMenuBelow(event.currentTarget as HTMLElement, stashMenuItems(props.tabId, shown()))}>
                <Ellipsis size={14} />
              </Button>
            </div>
          </div>
          <div class={styles.CommitBody}>
            <div class={styles.CommitFiles}>
              <Show when={files()} fallback={<div class={styles.Center}><Spinner size={16} /></div>}>
                {list => (
                  <VirtualList count={list().length} rowHeight={ROW_HEIGHT} class={styles.List} label="Files in the stash" onKeyDown={onKeyDown}>
                    {index => {
                      const file = createMemo(() => list()[index()]);
                      const path = createMemo(() => file()?.path ?? "");
                      const tip = createMemo(() => (file()?.original ? `${path()}, from ${file()?.original}` : path()));
                      return (
                        <div
                          class={[styles.FileRow, { [styles.Selected]: index() === selectedIndex() }]}
                          onMouseDown={() => git.selectStashFile(props.tabId, path())}
                          onContextMenu={event => {
                            git.selectStashFile(props.tabId, path());
                            useContextMenuState.openContextMenu(event, [
                              { label: "Apply this file", icon: FileInput, onSelect: () => void git.applyStashFiles(props.tabId, shown(), [path()]) },
                              { separator: true },
                              ...fileMenuItems(props.tabId, path(), file()?.status === "D" ? false : shown().id),
                            ]);
                          }}
                        >
                          <span class={[styles.Letter, TONES[file()?.status ?? ""] ?? ""]}>{file()?.status}</span>
                          <span ref={fullTextTooltip(tip)} class={styles.Path}>{path()}</span>
                        </div>
                      );
                    }}
                  </VirtualList>
                )}
              </Show>
            </div>
            <div class={styles.CommitDiff}>
              <DiffPane tabId={props.tabId} of="stash" />
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

export default StashPane;
