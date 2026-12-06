import styles from "./Git.module.scss";
import { Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { ArrowLeft, ClipboardCopy, GitBranchPlus, GitCommit, RotateCcw } from "@core/icons";
import useGitState from "@core/states/gitState";
import useContextMenuState from "@core/states/contextMenuState";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo } from "@core/helpers";
import { VirtualScroll } from "@core/helpers/virtualScroll";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";

const ROW_HEIGHT = 48;
const LOAD_AHEAD = 60;
const TICK_MS = 30_000;

// Where HEAD has been, newest first: every commit, checkout, reset and rebase, with the commit it left HEAD on. Picking
// one shows that commit, so work a reset or a rebase left behind can be found and brought back.
function ReflogList(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const entries = createMemo(() => tab()?.reflog ?? null);
  const count = createMemo(() => entries()?.length ?? 0);
  // Entries repeat commits, so the row picked is kept by place.
  const [picked, setPicked] = createSignal(-1);
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  onCleanup(() => clearInterval(ticker));
  let scroll: VirtualScroll | undefined;

  createEffect(entries, () => {
    setPicked(-1);
  });

  function pickAt(index: number) {
    const entry = entries()?.[index];
    if (!entry) return;
    setPicked(index);
    if (tab()?.blame?.view === "history") git.closeBlame(props.tabId);
    void git.selectCommit(props.tabId, entry);
    scroll?.revealSpan(index * ROW_HEIGHT, ROW_HEIGHT);
  }

  function openMenu(event: MouseEvent, index: number) {
    const entry = entries()?.[index];
    if (!entry) return;
    pickAt(index);
    const status = tab()?.status;
    const here = status?.branch.commit === entry.id;
    useContextMenuState.openContextMenu(event, [
      { label: "Check out commit", icon: GitCommit, disabled: here && !status?.branch.name, onSelect: clicked => void git.checkoutCommit(props.tabId, entry, clicked) },
      { label: "Create branch here", icon: GitBranchPlus, onSelect: () => void git.createBranch(props.tabId, entry.id) },
      { label: status?.branch.name ? `Reset ${status.branch.name} to here` : "Reset to here", icon: RotateCcw, disabled: here || Boolean(status?.branch.operation), onSelect: clicked => void git.resetTo(props.tabId, entry, clicked) },
      { separator: true },
      { label: "Copy commit id", icon: ClipboardCopy, onSelect: () => void copyText(entry.id) },
    ]);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    pickAt(Math.max(0, Math.min(count() - 1, picked() + (event.key === "ArrowDown" ? 1 : -1))));
  }

  return (
    <div class={styles.Changes}>
      <div class={styles.ReflogHeader}>
        <button type="button" class={styles.ReflogBack} ref={tooltip(() => "Back to the commits")} aria-label="Back to the commits" onClick={() => git.closeReflog(props.tabId)}>
          <ArrowLeft size={14} />
        </button>
        <span class={styles.ReflogTitle}>Reflog</span>
        <span class={styles.ReflogHint}>Where HEAD has been</span>
      </div>
      <Show when={entries()} fallback={<div class={styles.Center}><Spinner size={16} /></div>}>
        <Show when={count() > 0} fallback={<div class={styles.Center}><span class={styles.Hint}>Nothing in the reflog</span></div>}>
          <VirtualList count={count()} rowHeight={ROW_HEIGHT} class={styles.List} label="Reflog" floating onKeyDown={onKeyDown} onReady={ready => (scroll = ready)}>
            {index => {
              const entry = createMemo(() => entries()?.[index()]);
              const note = createMemo(() => entry()?.note || entry()?.subject || "");
              createEffect(
                () => index() >= count() - LOAD_AHEAD,
                near => {
                  if (near) queueMicrotask(() => void git.loadReflog(props.tabId, false));
                },
              );
              return (
                <div
                  class={[styles.CommitRow, { [styles.Selected]: index() === picked() }]}
                  onMouseDown={() => pickAt(index())}
                  onContextMenu={event => openMenu(event, index())}
                >
                  <span class={styles.CommitText}>
                    <span class={styles.CommitLine}>
                      <span class={styles.ReflogAction}>{entry()?.action}</span>
                      <span ref={fullTextTooltip(note)} class={styles.CommitSubject}>{note()}</span>
                    </span>
                    <span class={styles.CommitMeta}>
                      <span class={styles.CommitId}>{entry()?.id.slice(0, 7)}</span> · {entry()?.subject} · {formatAgo((entry()?.movedAt ?? 0) * 1000, now())}
                    </span>
                  </span>
                </div>
              );
            }}
          </VirtualList>
        </Show>
      </Show>
    </div>
  );
}

export default ReflogList;
