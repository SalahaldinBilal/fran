import styles from "./Git.module.scss";
import { Show, createMemo, createSignal, snapshot } from "solid-js";
import { Check, ChevronDown, ClipboardCopy, Cloud, CloudUpload, Combine, ExternalLink, GitBranch, GitBranchPlus, GitCompareArrows, GitMerge, GitPullRequest, History, ListOrdered, Pencil, Tag, Trash2 } from "@core/icons";
import useGitState from "@core/states/gitState";
import useChangeRequestState from "@core/states/changeRequestState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { forgeModule } from "@core/forges";
import { copyText } from "@core/helpers/clipboard";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { formatAgo } from "@core/helpers";
import { BranchInfo, TagInfo } from "@core/types";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import PickerPopover, { PickerAction, PickerGroup, PickerItem } from "./PickerPopover";

export function newestFirst(a: BranchInfo, b: BranchInfo): number {
  return b.committedAt - a.committedAt;
}

function BranchPicker(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const branch = createMemo(() => tab()?.status?.branch ?? null);
  const label = createMemo(() => {
    const current = branch();
    if (!current) return "";
    // HEAD is on no branch while a rebase runs.
    const rebasing = current.operation?.kind === "rebase" ? current.operation.branch : null;
    return current.name ?? rebasing ?? `Detached at ${current.commit?.slice(0, 7) ?? "nothing"}`;
  });
  // What's being done to branches right now, shown in place of the caption.
  const working = createMemo(() => {
    const busy = tab()?.busy;
    return busy?.kind === "branch" || busy?.kind === "operation" ? busy.label : null;
  });
  const requests = useChangeRequestState;
  const info = createMemo(() => requests.tab(props.tabId)?.info ?? null);
  const words = createMemo(() => (info() ? forgeModule(info()!.kind) : null));
  // The open change request of the checked out branch.
  const branchRequest = createMemo(() => (info() && branch()?.name ? requests.forBranch(props.tabId) ?? null : null));

  // What the forge has for the current branch: its change request, or a new one once it's pushed.
  function forgeItems(name: string): MenuItem[] {
    const forge = info();
    const module = words();
    if (!forge || !module) return [];
    const items: MenuItem[] = [];
    const upstream = requests.upstreamOf(props.tabId);
    if (upstream && upstream.remote === forge.remote) {
      items.push({ label: `View branch on ${module.label}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: module.branchUrl(forge.host, forge.owner, forge.name, upstream.branch) }) });
    }
    const found = branchRequest();
    if (found) {
      items.push(
        { label: `Show ${module.changeWord} ${module.numberPrefix}${found.number}`, icon: GitPullRequest, onSelect: () => void requests.showIn(props.tabId, found.number) },
        { label: `View ${module.changeWord} on ${module.label}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: found.webUrl }) },
      );
    } else if (upstream) {
      items.push({ label: `New ${module.changeWord} from ${name}`, icon: GitPullRequest, onSelect: () => requests.openCreate(props.tabId) });
    }
    return items.length > 0 ? [{ separator: true }, ...items] : [];
  }
  const [open, setOpen] = createSignal(false);
  let button!: HTMLButtonElement;

  // Opens with the list loaded ahead and looks again behind it.
  function toggle() {
    if (open()) {
      setOpen(false);
      return;
    }
    setOpen(true);
    void git.loadBranches(props.tabId);
    void git.loadTags(props.tabId);
  }

  function integrateItems(name: string): MenuItem[] {
    const into = branch()?.name;
    if (!into) return [];
    return [
      { label: `Merge into ${into}`, icon: GitMerge, onSelect: () => git.openMerge(props.tabId, name) },
      { label: `Squash and merge into ${into}`, icon: Combine, onSelect: () => git.openMerge(props.tabId, name, "squash") },
      { label: `Rebase ${into} onto ${name}`, icon: ListOrdered, onSelect: () => git.openMerge(props.tabId, name, "rebase") },
      { separator: true },
    ];
  }

  // The current branch, or the commit HEAD is on, which other branches and tags are compared with.
  function here(): string {
    return branch()?.name ?? branch()?.commit?.slice(0, 10) ?? "HEAD";
  }

  function compareItem(name: string, current: boolean): MenuItem {
    if (current) return { label: "Compare with another branch", icon: GitCompareArrows, onSelect: () => git.openCompare(props.tabId, name, "") };
    return { label: `Compare with ${here()}`, icon: GitCompareArrows, onSelect: () => git.openCompare(props.tabId, here(), name) };
  }

  function historyItem(fullName: string): MenuItem {
    return { label: "Show history", icon: History, onSelect: () => git.showBranchHistory(props.tabId, fullName) };
  }

  // The current branch's row has the same menu as the button.
  function branchMenuItems(name: string, current: boolean): MenuItem[] {
    return [
      ...(current ? [] : [...integrateItems(name), historyItem(`refs/heads/${name}`)]),
      compareItem(name, current),
      { separator: true },
      { label: "Rename", icon: Pencil, onSelect: () => void git.renameBranch(props.tabId, name) },
      { label: "Copy branch name", icon: ClipboardCopy, onSelect: () => void copyText(name) },
      { separator: true },
      { label: "Delete", icon: Trash2, danger: true, disabled: current, onSelect: () => void git.deleteBranch(props.tabId, name) },
    ];
  }

  function openBranchMenu(event: MouseEvent, item: BranchInfo) {
    useContextMenuState.openContextMenu(event, [...branchMenuItems(item.name, item.current), ...(item.current ? forgeItems(item.name) : [])]);
  }

  function openButtonMenu(event: MouseEvent) {
    const current = branch();
    if (!current) return;
    event.preventDefault();
    const reflog: MenuItem[] = [{ separator: true }, { label: "Show the reflog", icon: History, onSelect: () => git.showReflog(props.tabId) }];
    if (current.name) {
      useContextMenuState.openContextMenu(event, [...branchMenuItems(current.name, true), ...forgeItems(current.name), ...reflog]);
      return;
    }
    const commit = current.commit;
    useContextMenuState.openContextMenu(event, [
      { label: "Copy commit id", icon: ClipboardCopy, disabled: !commit, onSelect: () => void (commit && copyText(commit)) },
      { label: "New branch here", icon: GitBranchPlus, onSelect: () => void git.createBranch(props.tabId) },
      compareItem(here(), true),
      ...reflog,
    ]);
  }

  const groups = createMemo<PickerGroup[]>(() => {
    // Read once as plain data. Tracking every branch of a large list would be slow.
    const tracked = tab()?.branches;
    const all = tracked ? snapshot(tracked) : [];
    const local = all.filter(item => !item.remote).sort(newestFirst);
    // A remote branch that already has a local one is reached through it.
    const followed = new Set(local.map(item => item.upstream));
    const remote = all.filter(item => item.remote && !followed.has(item.name)).sort(newestFirst);
    const localItems: PickerItem[] = local.map(item => ({
      id: item.name,
      label: item.name,
      hint: () => formatAgo(item.committedAt * 1000),
      icon: GitBranch,
      current: item.current,
      onSelect: () => {
        if (!item.current) void git.switchBranch(props.tabId, item.name, false);
      },
      onContextMenu: event => openBranchMenu(event, item),
    }));
    const remoteItems: PickerItem[] = remote.map(item => ({
      id: item.name,
      label: item.name,
      hint: () => formatAgo(item.committedAt * 1000),
      icon: Cloud,
      onSelect: () => void git.switchBranch(props.tabId, item.name, true),
      onContextMenu: event => useContextMenuState.openContextMenu(event, [
        ...integrateItems(item.name),
        historyItem(`refs/remotes/${item.name}`),
        compareItem(item.name, false),
        { separator: true },
        { label: "Copy branch name", icon: ClipboardCopy, onSelect: () => void copyText(item.name) }
      ]),
    }));
    const trackedTags = tab()?.tags;
    const tags = trackedTags ? snapshot(trackedTags) : [];
    const detachedAt = branch()?.name ? null : branch()?.commit ?? null;
    const tagItems: PickerItem[] = tags.filter(item => item.commit).map(item => ({
      id: `tag:${item.name}`,
      label: item.name,
      hint: () => (item.keptLocal ? `Local · ${formatAgo(item.createdAt * 1000)}` : formatAgo(item.createdAt * 1000)),
      icon: Tag,
      current: item.commit === detachedAt,
      onSelect: () => {
        if (item.commit !== detachedAt) void git.checkoutTag(props.tabId, item);
      },
      onContextMenu: event => openTagMenu(event, item),
    }));
    return [{ title: "Branches", items: localItems }, { title: "Remote only", items: remoteItems }, { title: "Tags", items: tagItems }];
  });

  const actions = createMemo<PickerAction[]>(() => {
    const into = branch()?.name;
    return into ? [{ label: `Choose a branch to merge into ${into}`, icon: GitMerge, disabled: branch()?.operation != null, onSelect: () => git.openMerge(props.tabId) }] : [];
  });

  function newBranch() {
    setOpen(false);
    void git.createBranch(props.tabId);
  }

  function openTagMenu(event: MouseEvent, item: TagInfo) {
    const remote = tab()?.remotes?.default;
    useContextMenuState.openContextMenu(event, [
      { label: remote ? `Push to ${remote}` : "Push", icon: CloudUpload, disabled: !remote || item.onRemote === true, onSelect: () => void git.pushTags(props.tabId, item.name) },
      {
        label: "Keep on this computer",
        icon: item.keptLocal ? Check : undefined,
        onSelect: () => void git.keepTagLocal(props.tabId, item.name, !item.keptLocal),
      },
      { label: "Copy name", icon: ClipboardCopy, onSelect: () => void copyText(item.name) },
      historyItem(`refs/tags/${item.name}`),
      compareItem(item.name, false),
      { separator: true },
      { label: "Delete", icon: Trash2, danger: true, onSelect: () => void git.deleteTag(props.tabId, item.name) },
    ]);
  }

  return (
    <>
      <button ref={button} type="button" class={[styles.Picker, styles.BranchPicker, { [styles.PickerOpen]: open() }]} onClick={toggle} onContextMenu={openButtonMenu}>
        <span class={styles.PickerIcon}>
          <Show when={working()} fallback={<GitBranch size={16} />}>
            <Spinner size={16} />
          </Show>
        </span>
        <span class={styles.PickerText}>
          <span ref={fullTextTooltip(working)} class={styles.PickerCaption}>{working() ?? "Current branch"}</span>
          <span ref={fullTextTooltip(label)} class={styles.PickerLabel}>{label()}</span>
        </span>
        <Show when={branchRequest()}>
          {found => (
            <span
              class={[styles.Count, styles.RequestCount]}
              ref={tooltip(() => `${words()?.changeWord ?? ""} ${words()?.numberPrefix ?? ""}${found().number}: ${found().title}`)}
              onClick={event => {
                event.stopPropagation();
                void requests.showIn(props.tabId, found().number);
              }}
            >
              <GitPullRequest size={12} />
              {found().number}
            </span>
          )}
        </Show>
        <ChevronDown size={14} class={styles.PickerChevron} />
      </button>
      <Show when={open()}>
        <PickerPopover
          anchor={button}
          groups={groups()}
          actions={actions()}
          header={
            <Button variant="subtle" size="sm" tooltip="New branch" style={{ height: "var(--control-height)" }} onClick={newBranch}>
              <GitBranchPlus size={14} />
              New
            </Button>
          }
          placeholder="Find a branch or tag"
          empty="No branch matches"
          loading={tab()?.branches === null}
          onClose={() => setOpen(false)}
        />
      </Show>
    </>
  );
}

export default BranchPicker;
