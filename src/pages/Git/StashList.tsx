import styles from "./Git.module.scss";
import { Show, createMemo, createSignal, onCleanup } from "solid-js";
import { Archive, ArchiveRestore, ClipboardCopy, FolderTree, GitBranchPlus, Pencil, Plus, Trash2 } from "@core/icons";
import useGitState, { stashTitle } from "@core/states/gitState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { formatAgo, plural } from "@core/helpers";
import { StashInfo } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";

const ROW_HEIGHT = 48;
const TICK_MS = 30_000;

export function stashMenuItems(tabId: string, stash: StashInfo): MenuItem[] {
  const git = useGitState;
  return [
    { label: "Pop", icon: ArchiveRestore, onSelect: () => void git.applyStash(tabId, stash, true) },
    { label: "Apply and keep it", icon: ArchiveRestore, onSelect: () => void git.applyStash(tabId, stash, false) },
    { label: "New branch from it", icon: GitBranchPlus, onSelect: () => void git.stashToBranch(tabId, stash) },
    { label: "New worktree from it", icon: FolderTree, onSelect: () => git.openNewWorktree(tabId, stash) },
    { separator: true },
    { label: "Rename", icon: Pencil, onSelect: () => void git.renameStash(tabId, stash) },
    { label: "Copy as a patch", icon: ClipboardCopy, onSelect: () => void git.copyStashPatch(tabId, stash.id) },
    { separator: true },
    { label: "Drop", icon: Trash2, danger: true, onSelect: () => void git.dropStash(tabId, stash) },
  ];
}

// The repository's stashes, newest first, like `git stash list`.
function StashList(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const rows = createMemo(() => tab()?.stashes ?? []);
  const count = createMemo(() => rows().length);
  const selectedIndex = createMemo(() => rows().findIndex(stash => stash.id === tab()?.stash));
  const changed = createMemo(() => tab()?.status?.all ?? 0);
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  onCleanup(() => clearInterval(ticker));

  function selectAt(index: number) {
    const stash = rows()[index];
    if (stash) void git.selectStash(props.tabId, stash.id);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    selectAt(Math.max(0, Math.min(count() - 1, selectedIndex() + (event.key === "ArrowDown" ? 1 : -1))));
  }

  return (
    <div class={styles.Changes}>
      <div class={styles.StashBar}>
        <Button size="sm" disabled={changed() === 0} onClick={() => git.openNewStash(props.tabId)}>
          <Plus size={14} />
          Stash changes
        </Button>
      </div>
      <Show when={tab()?.stashes?.length === 0}>
        <div class={styles.Center}>
          <span class={styles.Hint}>No stashes</span>
        </div>
      </Show>
      <Show when={count() > 0}>
        <VirtualList count={count()} rowHeight={ROW_HEIGHT} class={styles.List} label="Stashes" floating onKeyDown={onKeyDown}>
          {index => {
            const stash = createMemo(() => rows()[index()]);
            const title = createMemo(() => (stash() ? stashTitle(stash()!) : ""));
            const meta = createMemo(() => {
              const current = stash();
              if (!current) return "";
              const where = current.branch ? `${current.branch} · ` : "";
              return `${where}${formatAgo(current.createdAt * 1000, now())} · ${plural(current.files, "file")}`;
            });
            return (
              <div
                class={[styles.CommitRow, { [styles.Selected]: index() === selectedIndex() }]}
                onMouseDown={() => selectAt(index())}
                onContextMenu={event => {
                  const current = stash();
                  if (!current) return;
                  selectAt(index());
                  useContextMenuState.openContextMenu(event, stashMenuItems(props.tabId, current));
                }}
              >
                <span class={styles.StashIcon}>
                  <Archive size={16} />
                </span>
                <span class={styles.CommitText}>
                  <span ref={fullTextTooltip(title)} class={styles.CommitSubject}>{title()}</span>
                  <span class={styles.CommitMeta}>{meta()}</span>
                </span>
              </div>
            );
          }}
        </VirtualList>
      </Show>
    </div>
  );
}

export default StashList;
