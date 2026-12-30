import styles from "./HistoryFilters.module.scss";
import selectStyles from "@core/components/Select/Select.module.scss";
import { Show, createMemo, createSignal, snapshot } from "solid-js";
import { ChevronDown, Cloud, GitBranch, Layers, LucideIcon, Tag } from "@core/icons";
import useGitState, { emptyHistoryQuery } from "@core/states/gitState";
import { formatAgo } from "@core/helpers";
import { nameOfRef } from "@core/helpers/git/branchName";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { newestFirst } from "./BranchPicker";
import PickerPopover, { PickerGroup, PickerItem } from "./PickerPopover";

function HistoryBranchField(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const filter = createMemo(() => tab()?.historyFilter ?? emptyHistoryQuery());
  const [open, setOpen] = createSignal(false);
  let field!: HTMLButtonElement;

  const label = createMemo(() => {
    const { branch, allBranches } = filter();
    if (branch) return nameOfRef(branch);

    return allBranches ? "All branches" : "This branch";
  });

  function toggle() {
    if (open()) {
      setOpen(false);
      return;
    }

    setOpen(true);
    void git.loadBranches(props.tabId);
    void git.loadTags(props.tabId);
  }

  function refItem(fullName: string, icon: LucideIcon, seconds: number): PickerItem {
    return {
      id: fullName,
      label: nameOfRef(fullName),
      hint: () => formatAgo(seconds * 1000),
      icon,
      current: filter().branch === fullName,
      onSelect: () => git.setHistoryFilter(props.tabId, { allBranches: false, branch: fullName })
    };
  }

  const groups = createMemo<PickerGroup[]>(() => {
    // Read once as plain data. Tracking every branch of a large list would be slow.
    const branches = [...snapshot(tab()?.branches ?? [])].sort(newestFirst);
    const tags = snapshot(tab()?.tags ?? []).filter(tag => tag.commit);
    const local = branches.filter(branch => !branch.remote && !branch.current);
    const remote = branches.filter(branch => branch.remote);
    const { branch, allBranches } = filter();

    const general: PickerItem[] = [
      {
        id: "this",
        label: "This branch",
        hint: () => tab()?.status?.branch.name ?? undefined,
        icon: GitBranch,
        current: !branch && !allBranches,
        onSelect: () => git.setHistoryFilter(props.tabId, { allBranches: false, branch: null })
      },
      {
        id: "all",
        label: "All branches",
        icon: Layers,
        current: allBranches,
        onSelect: () => git.setHistoryFilter(props.tabId, { allBranches: true, branch: null })
      }
    ];

    return [
      { title: "Show", items: general },
      { title: "Other branches", items: local.map(item => refItem(`refs/heads/${item.name}`, GitBranch, item.committedAt)) },
      { title: "Remote branches", items: remote.map(item => refItem(`refs/remotes/${item.name}`, Cloud, item.committedAt)) },
      { title: "Tags", items: tags.map(item => refItem(`refs/tags/${item.name}`, Tag, item.createdAt)) }
    ];
  });

  return (
    <>
      <button
        ref={field}
        type="button"
        aria-label="Branches"
        aria-haspopup="listbox"
        aria-expanded={open() ? "true" : "false"}
        class={[selectStyles.Select, styles.BranchField, { [selectStyles.Open]: open() }]}
        onClick={toggle}
      >
        <span ref={fullTextTooltip(label)} class={selectStyles.Label}>{label()}</span>
        <ChevronDown class={selectStyles.Chevron} size={14} />
      </button>
      <Show when={open()}>
        <PickerPopover
          anchor={field}
          groups={groups()}
          placeholder="Find a branch or tag"
          empty="No branch matches"
          currentTooltip="Shown now"
          onClose={() => setOpen(false)}
        />
      </Show>
    </>
  );
}

export default HistoryBranchField;
