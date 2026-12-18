import styles from "./Git.module.scss";
import { Show, createMemo, createSignal, onCleanup } from "solid-js";
import { ArrowLeft, ArrowLeftRight, ClipboardCopy, Files } from "@core/icons";
import useGitState from "@core/states/gitState";
import useContextMenuState from "@core/states/contextMenuState";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo, plural } from "@core/helpers";
import { CommitSummary } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import SegmentedControl from "@core/components/SegmentedControl/SegmentedControl";
import SuggestInput from "@core/components/SuggestInput/SuggestInput";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import { AuthorBadges, AuthorNames } from "./AuthorBadge";

const ROW_HEIGHT = 48;
const TICK_MS = 30_000;

// Two branches, tags or commits side by side: the commits only one of them has, and a row for the files that differ.
function CompareList(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const compare = createMemo(() => tab()?.compare ?? null);
  const result = createMemo(() => compare()?.result ?? null);
  const [side, setSide] = createSignal<"ahead" | "behind">("ahead");
  const commits = createMemo<CommitSummary[]>(() => (side() === "ahead" ? result()?.ahead : result()?.behind) ?? []);
  const total = createMemo(() => (side() === "ahead" ? result()?.aheadTotal : result()?.behindTotal) ?? 0);
  const names = createMemo(() => {
    const branches = (tab()?.branches ?? []).map(branch => branch.name);
    const tags = (tab()?.tags ?? []).map(tag => tag.name);
    return [...branches, ...tags];
  });
  const showingRange = createMemo(() => compare()?.showing !== "commit");
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  onCleanup(() => clearInterval(ticker));

  const sides = createMemo(() => {
    const current = compare();
    const shown = result();
    return [
      { value: "ahead" as const, label: `Only in ${current?.other || "the other"}`, count: shown?.aheadTotal },
      { value: "behind" as const, label: `Only in ${current?.base || "the base"}`, count: shown?.behindTotal },
    ];
  });

  function swap() {
    const current = compare();
    if (current) git.setCompare(props.tabId, { base: current.other, other: current.base });
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const list = commits();
    const at = showingRange() ? -1 : list.findIndex(commit => commit.id === tab()?.commit);
    const next = list[Math.max(0, Math.min(list.length - 1, at + (event.key === "ArrowDown" ? 1 : -1)))];
    if (next) git.showCompareCommit(props.tabId, next);
  }

  return (
    <div class={styles.Changes}>
      <div class={styles.ReflogHeader}>
        <button type="button" class={styles.ReflogBack} ref={tooltip(() => "Back to the commits")} aria-label="Back to the commits" onClick={() => git.closeCompare(props.tabId)}>
          <ArrowLeft size={14} />
        </button>
        <span class={styles.ReflogTitle}>Compare</span>
        <Show when={compare()?.loading}>
          <Spinner size={12} />
        </Show>
      </div>
      <div class={styles.CompareFields}>
        <SuggestInput class={styles.CompareField} value={compare()?.base ?? ""} suggestions={names()} placeholder="Branch, tag or commit" onCommit={base => git.setCompare(props.tabId, { base })} />
        <button type="button" class={styles.ReflogBack} ref={tooltip(() => "Swap them")} aria-label="Swap them" onClick={swap}>
          <ArrowLeftRight size={14} />
        </button>
        <SuggestInput class={styles.CompareField} value={compare()?.other ?? ""} suggestions={names()} placeholder="Branch, tag or commit" onCommit={other => git.setCompare(props.tabId, { other })} />
      </div>
      <div class={styles.CompareOptions}>
        <SegmentedControl
          fill
          value={compare()?.direct ?? false}
          options={[{ value: false, label: "Since they split" }, { value: true, label: "Directly" }]}
          onChange={direct => git.setCompare(props.tabId, { direct })}
        />
      </div>
      <Show when={compare()?.error}>
        {message => (
          <div class={styles.Center}>
            <span class={styles.Hint}>{message()}</span>
          </div>
        )}
      </Show>
      <Show when={!compare()?.error && (!compare()?.base.trim() || !compare()?.other.trim())}>
        <div class={styles.Center}>
          <span class={styles.Hint}>Name a branch, tag or commit on both sides</span>
        </div>
      </Show>
      <Show when={result()}>
        {shown => (
          <>
            <button type="button" class={[styles.CompareRange, { [styles.Selected]: showingRange() }]} onClick={() => git.showCompareRange(props.tabId)}>
              <Files size={14} />
              <span class={styles.CompareRangeText}>{plural(shown().files.length, "file")} {shown().files.length === 1 ? "differs" : "differ"}</span>
              <Show when={!shown().mergeBase}>
                <span class={styles.CompareHint}>No shared history</span>
              </Show>
            </button>
            <div class={styles.CompareOptions}>
              <SegmentedControl fill value={side()} options={sides()} onChange={setSide} />
            </div>
            <Show when={total() > commits().length}>
              <div class={styles.Stale}>The newest {commits().length.toLocaleString()} of {total().toLocaleString()} shown</div>
            </Show>
            <Show when={commits().length > 0} fallback={<div class={styles.Center}><span class={styles.Hint}>No commits only on this side</span></div>}>
              <VirtualList count={commits().length} rowHeight={ROW_HEIGHT} class={styles.List} label="Commits" floating onKeyDown={onKeyDown}>
                {index => {
                  const commit = createMemo(() => commits()[index()]);
                  const subject = createMemo(() => commit()?.subject ?? "");
                  const selected = createMemo(() => !showingRange() && commit()?.id === tab()?.commit);
                  return (
                    <div class={[styles.CommitRow, { [styles.Selected]: selected() }]} onMouseDown={event => event.button === 0 && commit() && git.showCompareCommit(props.tabId, commit()!)}
                      onContextMenu={event => commit() && useContextMenuState.openContextMenu(event, [{ label: "Copy commit id", icon: ClipboardCopy, onSelect: () => void copyText(commit()!.id) }])}
                    >
                      <Show when={commit()}>{shown => <AuthorBadges commit={shown()} repository={git.placeOf(props.tabId)} />}</Show>
                      <span class={styles.CommitText}>
                        <span class={styles.CommitLine}>
                          <span ref={fullTextTooltip(subject)} class={styles.CommitSubject}>{subject()}</span>
                        </span>
                        <span class={styles.CommitMeta}>
                          <Show when={commit()}>{shown => <AuthorNames commit={shown()} />}</Show> · {formatAgo((commit()?.authoredAt ?? 0) * 1000, now())}
                        </span>
                      </span>
                    </div>
                  );
                }}
              </VirtualList>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

export default CompareList;
