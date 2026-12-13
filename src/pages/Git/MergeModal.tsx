import styles from "./MergeModal.module.scss";
import pickerStyles from "./PickerPopover.module.scss";
import { Match, Show, Switch, createEffect, createMemo, createSignal, snapshot } from "solid-js";
import { Dynamic } from "@solidjs/web";
import { Check, ChevronDown, CircleAlert, Cloud, GitBranch, LucideIcon, Search, Tag, TriangleAlert } from "@core/icons";
import useGitState from "@core/states/gitState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { formatAgo, plural } from "@core/helpers";
import { errorMessage } from "@core/helpers/errors";
import { fuzzyFilter } from "@core/helpers/fuzzy";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { VirtualScroll } from "@core/helpers/virtualScroll";
import { BranchInfo, JoinHow, MergePreview, ReflogEntry } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Highlight from "@core/components/Highlight/Highlight";
import Input from "@core/components/Input/Input";
import Spinner from "@core/components/Spinner/Spinner";
import VirtualList from "@core/components/VirtualList/VirtualList";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import ComparePane from "./ComparePane";
import { DEFAULT_BASES, RECENT_SHOWN } from "./CreateRequestModal";
import { openMenuBelow } from "./RepoPicker";

const ROW_HEIGHT = 30;
const REFLOG_READ = 200;
// Moving through the list with the arrow keys doesn't start git for every branch on the way.
const PREVIEW_SETTLE_MS = 120;
const CONFLICTS_NAMED = 4;
const CONFLICTS_IN_TOOLTIP = 30;

type Choice = { id: string, name: string, at: number, icon: LucideIcon };
type Row = { title: string } | { choice: Choice };

function branchChoice(branch: BranchInfo): Choice {
  return { id: branch.name, name: branch.name, at: branch.committedAt, icon: branch.remote ? Cloud : GitBranch };
}

// The branches HEAD was on, last one first.
function branchesVisited(entries: ReflogEntry[]): string[] {
  return [...new Set(entries.flatMap(entry => {
    const moved = entry.action === "checkout" ? /^moving from (.+) to (.+)$/.exec(entry.note) : null;
    return moved ? [moved[2], moved[1]] : [];
  }))];
}

// Picks a branch or tag and says what merging it brings before anything happens. Squash and rebase are in the
// button's menu.
function MergeModal() {
  const git = useGitState;
  const target = createMemo(() => git.mergeFor());
  const tab = createMemo(() => (target() ? git.tab(target()!.tabId) : undefined));
  const into = createMemo(() => tab()?.status?.branch.name ?? "this commit");
  const [query, setQuery] = createSignal("");
  const [picked, setPicked] = createSignal<string | null>(null);
  const [how, setHow] = createSignal<JoinHow>("merge");
  const [visited, setVisited] = createSignal<string[]>([]);
  const [scroll, setScroll] = createSignal<VirtualScroll | null>(null, { ownedWrite: true });
  const [preview, setPreview] = createSignal<{ key: string, result: MergePreview | null, error: string | null } | null>(null);

  createEffect(target, opened => {
    if (!opened) return;
    setQuery("");
    setPicked(opened.branch);
    setHow(opened.how);
    setVisited([]);
    git.clearIncoming(opened.tabId);
    const checkout = git.tab(opened.tabId)?.checkout;
    if (!checkout) return;
    let current = true;
    // Without it the list only has no recent branches.
    void safeInvoke("git_reflog", { checkout, skip: 0, count: REFLOG_READ }).then(entries => current && setVisited(branchesVisited(entries))).catch(() => undefined);
    return () => {
      current = false;
    };
  });

  const groups = createMemo(() => {
    if (!target()) return [];
    const all = snapshot(tab()?.branches ?? []);
    // A remote branch at the same commit as the local one that follows it is the same merge.
    const same = new Set(all.filter(branch => !branch.remote).map(branch => `${branch.upstream} ${branch.commit}`));
    const branches = all.filter(branch => !branch.current && !(branch.remote && same.has(`${branch.name} ${branch.commit}`))).sort((a, b) => b.committedAt - a.committedAt);
    const local = branches.filter(branch => !branch.remote);
    // A remote added by hand may not say what its default branch is.
    const guessed = all.some(branch => branch.isDefault) ? null : DEFAULT_BASES.find(name => all.some(branch => branch.name === name));
    const isDefault = (branch: BranchInfo) => branch.isDefault || branch.name === guessed;
    const defaults = [...local.filter(isDefault), ...branches.filter(branch => branch.remote && isDefault(branch))];
    const recent = visited().flatMap(name => local.filter(branch => branch.name === name && !defaults.includes(branch))).slice(0, RECENT_SHOWN);
    const others = branches.filter(branch => !defaults.includes(branch) && !recent.includes(branch));
    const tags = snapshot(tab()?.tags ?? []).filter(tag => tag.commit);
    return [
      { title: "Default branch", items: defaults.map(branchChoice) },
      { title: "Recent branches", items: recent.map(branchChoice) },
      { title: "Other branches", items: others.filter(branch => !branch.remote).map(branchChoice) },
      { title: "Remote branches", items: others.filter(branch => branch.remote).map(branchChoice) },
      { title: "Tags", items: tags.map((tag): Choice => ({ id: `tag:${tag.name}`, name: tag.name, at: tag.createdAt, icon: Tag })) },
    ];
  });
  const rows = createMemo(() => groups().flatMap((group): Row[] => {
    const items = fuzzyFilter(query(), group.items, item => item.name);
    return items.length > 0 ? [{ title: group.title }, ...items.map(choice => ({ choice }))] : [];
  }));
  const choices = createMemo(() => rows().flatMap(row => ("choice" in row ? [row.choice] : [])));
  const chosen = createMemo(() => choices().find(choice => choice.id === picked()) ?? choices()[0] ?? null);
  const chosenRow = createMemo(() => rows().findIndex(row => "choice" in row && row.choice === chosen()));

  createEffect(() => ({ list: scroll(), height: scroll()?.size().height ?? 0, row: chosenRow() }), ({ list, height, row }) => {
    // Scrolling writes and flushes, which does nothing inside an effect. The first row brings its title along.
    if (list && height > 0 && row > 0) queueMicrotask(() => (row === 1 ? list.scrollTo(0) : list.revealSpan(row * ROW_HEIGHT, ROW_HEIGHT)));
  });

  // A string, so a status refresh that changes nothing here doesn't ask again.
  const asked = createMemo(() => {
    const checkout = tab()?.checkout;
    const choice = chosen();
    return checkout && choice ? [checkout, choice.name, how() === "rebase" ? "rebase" : "merge", choice.at, tab()?.status?.branch.commit].join("\n") : null;
  });
  createEffect(asked, key => {
    if (!key) return;
    const [checkout, branch, kind] = key.split("\n");
    let current = true;
    const timer = setTimeout(() => {
      safeInvoke("git_merge_preview", { checkout, branch, rebase: kind === "rebase" })
        .then(result => current && setPreview({ key, result, error: null }))
        .catch(error => current && setPreview({ key, result: null, error: errorMessage(error) }));
    }, PREVIEW_SETTLE_MS);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  });
  // The files the picked one changed, which are the same however it's merged.
  const compared = createMemo(() => {
    const opened = target();
    const choice = chosen();
    const here = tab()?.status?.branch;
    return opened && choice && here ? [opened.tabId, here.name ?? "HEAD", choice.name, choice.at, here.commit].join("\n") : null;
  });
  createEffect(compared, key => {
    if (!key) return;
    const [tabId, base, other] = key.split("\n");
    const timer = setTimeout(() => git.showIncoming(tabId, base, other), PREVIEW_SETTLE_MS);
    return () => clearTimeout(timer);
  });
  const shown = createMemo(() => (preview()?.key === asked() ? preview() : null));
  const result = createMemo(() => shown()?.result ?? null);
  const conflicts = createMemo(() => result()?.conflicts ?? []);
  const namedConflicts = createMemo(() => {
    const more = conflicts().length - CONFLICTS_NAMED;
    return conflicts().slice(0, CONFLICTS_NAMED).join(", ") + (more > 0 ? ` and ${more.toLocaleString()} more` : "");
  });
  const pushedNote = createMemo(() => {
    const found = result();
    if (!found || found.pushed === 0) return null;
    return `${found.pushed === found.outgoing ? "They're" : `${found.pushed.toLocaleString()} of them are`} pushed already, so the next push has to force.`;
  });
  const ready = createMemo(() => (result()?.incoming ?? 0) > 0 && !tab()?.busy && !tab()?.status?.branch.operation);
  const labels = createMemo<Record<JoinHow, string>>(() => ({
    merge: result()?.outgoing === 0 ? "Merge" : "Create a merge commit",
    squash: "Squash and merge",
    rebase: "Rebase",
  }));

  function move(step: number) {
    const at = choices().findIndex(choice => choice === chosen());
    const next = choices()[Math.max(0, Math.min(choices().length - 1, at + step))];
    if (next) setPicked(next.id);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      move(event.key === "ArrowDown" ? 1 : -1);
    } else if (event.key === "Enter") {
      event.preventDefault();
      start();
    }
  }

  function start() {
    const opened = target();
    const choice = chosen();
    if (!opened || !choice || !ready()) return;
    git.closeMerge();
    void git.joinBranch(opened.tabId, choice.name, how());
  }

  // Escape with the button's menu open only closes the menu.
  function hide() {
    if (!useContextMenuState.menu()) git.closeMerge();
  }

  function openHow(event: MouseEvent) {
    const option = (value: JoinHow, label: string): MenuItem => ({ label, icon: how() === value ? Check : undefined, onSelect: () => setHow(value) });
    openMenuBelow(event.currentTarget as HTMLElement, [option("merge", "Merge"), option("squash", "Squash and merge"), option("rebase", `Rebase ${into()} onto it`)]);
  }

  function drawRow(index: () => number) {
    const row = createMemo(() => rows()[index()]);
    return (
      <Show when={row()} keyed>
        {current => ("title" in current
          ? <div class={pickerStyles.GroupTitle}><span class={pickerStyles.GroupName}>{current.title}</span></div>
          : (
            <div
              role="option"
              aria-selected={current.choice === chosen() ? "true" : "false"}
              class={[pickerStyles.Item, styles.Row, { [styles.Picked]: current.choice === chosen() }]}
              onClick={() => setPicked(current.choice.id)}
            >
              <span class={pickerStyles.Icon}><Dynamic component={current.choice.icon} size={14} /></span>
              <span ref={fullTextTooltip(() => current.choice.name)} class={pickerStyles.Label}><Highlight text={current.choice.name} query={query()} /></span>
              <span class={pickerStyles.Hint}>{formatAgo(current.choice.at * 1000)}</span>
            </div>
          ))}
      </Show>
    );
  }

  const commits = createMemo(() => plural(result()?.incoming ?? 0, "commit"));
  const name = createMemo(() => chosen()?.name ?? "");

  function Summary() {
    return (
      <Switch>
        <Match when={!chosen()}>Pick what to merge into {into()}</Match>
        <Match when={!shown()}>
          <Spinner size={16} />
          <span>Checking {name()}</span>
        </Match>
        <Match when={shown()?.error}>
          <CircleAlert size={18} class={styles.Problem} />
          <span>{shown()?.error}</span>
        </Match>
        <Match when={result()?.incoming === 0}>
          <Check size={18} />
          <span><b>{into()}</b> {how() === "rebase" ? "is already on top of" : "already has everything in"} <b>{name()}</b></span>
        </Match>
        <Match when={how() === "rebase" && result()?.outgoing === 0}>
          <Check size={18} class={styles.Fine} />
          <span><b>{into()}</b> has no commits of its own, so it moves ahead by <b>{commits()}</b> to <b>{name()}</b></span>
        </Match>
        <Match when={how() === "rebase"}>
          <Check size={18} class={styles.Fine} />
          <span>Makes <b>{plural(result()?.outgoing ?? 0, "commit")}</b> of <b>{into()}</b> again on top of <b>{plural(result()?.incoming ?? 0, "new commit")}</b> from <b>{name()}</b></span>
          <Show when={pushedNote()}><span class={styles.Warning}>{pushedNote()}</span></Show>
        </Match>
        <Match when={conflicts().length > 0}>
          <TriangleAlert size={18} class={styles.Warning} />
          <span><b>{plural(conflicts().length, "file")}</b> will conflict when merging <b>{commits()}</b> from <b>{name()}</b> into <b>{into()}</b></span>
          <span ref={tooltip(() => (conflicts().length > CONFLICTS_NAMED ? conflicts().slice(0, CONFLICTS_IN_TOOLTIP).join("\n") : undefined))}>{namedConflicts()}</span>
        </Match>
        <Match when={true}>
          <Check size={18} class={styles.Fine} />
          <span>Merges <b>{commits()}</b> from <b>{name()}</b> into <b>{into()}</b>{how() === "squash" ? " as one commit" : ""}</span>
          <Show when={how() === "merge" && result()?.outgoing === 0}><span>{into()} has no commits of its own, so there's no merge commit</span></Show>
        </Match>
      </Switch>
    );
  }

  return (
    <Modal
      show={target() !== null}
      onHide={hide}
      title={how() === "rebase" ? `Choose a branch to rebase ${into()} onto` : `Choose a branch to merge into ${into()}`}
      width={1180}
    >
      <div class={styles.Body}>
        <div class={styles.Side}>
          <div class={styles.Search}>
            <Input value={query()} onValue={setQuery} before={<Search size={14} />} placeholder="Find a branch or tag" clearable autofocus onKeyDown={onKeyDown} />
          </div>
          <Show
            when={rows().length > 0}
            fallback={
              <div class={pickerStyles.Empty}>
                <Show when={tab()?.branches === null} fallback={query().trim() ? "No branch matches" : "There's no other branch to merge"}>
                  <Spinner size={14} />
                  Loading
                </Show>
              </div>
            }
          >
            <VirtualList class={styles.List} count={rows().length} rowHeight={ROW_HEIGHT} label="Branches and tags" floating onReady={setScroll} onKeyDown={onKeyDown}>
              {index => drawRow(index)}
            </VirtualList>
          </Show>
          <div class={styles.Footer}>
            <div class={styles.Summary}><Summary /></div>
            <div class={styles.Buttons}>
              <Button variant="primary" class={styles.Go} disabled={!ready()} onClick={start}>{labels()[how()]}</Button>
              <Button variant="primary" icon class={styles.More} tooltip="Other ways to merge" onClick={openHow}>
                <ChevronDown size={14} />
              </Button>
            </div>
          </div>
        </div>
        <div class={styles.Files}>
          <div class={styles.FilesInner}>
            <Show when={chosen() && target()}>{opened => <ComparePane tabId={opened().tabId} of="incoming" />}</Show>
          </div>
        </div>
      </div>
    </Modal>
  );
}

export default MergeModal;
