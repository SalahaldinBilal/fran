import styles from "./Git.module.scss";
import { Show, createMemo, createSignal } from "solid-js";
import { Box, ChevronDown, Download, FolderGit, FolderInput, FolderPlus, FolderTree, GitBranch, GitFork, Globe, Info, Lock, LockOpen, Pencil, Plus, RefreshCw, Server, Trash2 } from "@core/icons";
import useGitState, { Inside } from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import useSettingsState from "@core/states/settingsState";
import { repositorySections } from "@core/helpers/git/repositorySections";
import { Repository, RepositoryChild } from "@core/types";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import PickerPopover, { PickerGroup, PickerItem } from "./PickerPopover";
import { repositoryMenuItems } from "./repositoryMenu";

const MENU_GAP = 4;
const RECENT_SHOWN = 5;

// Opens a menu right under the element, wherever on it the click landed. `centered` lines up their middles, and `below`
// is what the menu goes under when that's lower, like the panel the element sits in.
export function openMenuBelow(element: HTMLElement, items: MenuItem[], centered = false, below: HTMLElement | null = null) {
  const rect = element.getBoundingClientRect();
  const bottom = Math.max(rect.bottom, below?.getBoundingClientRect().bottom ?? 0);
  useContextMenuState.openMenuAt({ x: centered ? rect.left + rect.width / 2 : rect.left, y: bottom + MENU_GAP }, items, centered);
}

function RepoPicker(props: { tabId: string }) {
  const git = useGitState;
  const current = createMemo(() => git.repository(git.tab(props.tabId)?.repositoryId ?? null));
  // A worktree or submodule shows as a breadcrumb from its repository.
  const label = createMemo(() => {
    const name = current()?.name ?? "None picked";
    const inside = git.tab(props.tabId)?.insideLabel;
    return inside ? `${name} / ${inside}` : name;
  });
  const opening = createMemo(() => git.tab(props.tabId)?.opening ?? false);
  const [open, setOpen] = createSignal(false);
  let button!: HTMLButtonElement;

  function togglePicker() {
    if (!open()) git.reloadChildren();
    setOpen(!open());
  }

  function openRepositoryMenu(event: MouseEvent, id: string) {
    useContextMenuState.openContextMenu(event, repositoryMenuItems(id, props.tabId, () => setOpen(false)));
  }

  function openButtonMenu(event: MouseEvent) {
    const id = git.tab(props.tabId)?.repositoryId;
    if (!id) return;
    event.preventDefault();
    openRepositoryMenu(event, id);
  }

  function openAddMenu(event: MouseEvent) {
    openMenuBelow(event.currentTarget as HTMLElement, [
      {
        label: "Add a folder",
        icon: FolderPlus,
        onSelect: () => {
          setOpen(false);
          void git.addRepository(props.tabId);
        },
      },
      {
        label: "Clone a repository",
        icon: Download,
        onSelect: () => {
          setOpen(false);
          git.openClone(props.tabId);
        },
      },
      {
        label: "New repository",
        icon: Plus,
        onSelect: () => {
          setOpen(false);
          void git.createRepository(props.tabId);
        },
      },
      {
        label: "Open on an SSH host",
        icon: Server,
        onSelect: () => {
          setOpen(false);
          git.openOnHost(props.tabId);
        },
      },
    ]);
  }

  // What the tab has open in the repository: its own folder, or one of its worktrees or submodules.
  function isOpen(repositoryId: string, inside: string | null): boolean {
    const shown = git.tab(props.tabId);
    return shown?.repositoryId === repositoryId && shown.inside === inside && Boolean(shown.checkout);
  }

  function childHint(child: RepositoryChild): string {
    if (child.gone) return "Folder gone";
    if (!child.setUp) return "Not set up";
    const parts = [child.branch ?? child.commit?.slice(0, 7) ?? "No commit"];
    if (child.changes) parts.push(`${child.changes} changed`);
    if (child.ahead) parts.push(`↑${child.ahead}`);
    if (child.behind) parts.push(`↓${child.behind}`);
    if (child.moved) parts.push("moved");
    if (child.locked) parts.push("locked");
    return parts.join(" · ");
  }

  function openChildMenu(event: MouseEvent, repositoryId: string, parent: string | null, child: RepositoryChild, inside: Inside) {
    const items: MenuItem[] = [];
    if (child.setUp) items.push({ label: "Open", icon: FolderGit, onSelect: () => void git.selectRepository(props.tabId, repositoryId, inside) });
    if (child.kind === "worktree") {
      if (child.gone) {
        items.push({ label: "Forget worktrees whose folder is gone", icon: Trash2, onSelect: () => void git.pruneWorktrees(repositoryId) });
      } else {
        items.push(
          { label: child.locked ? "Unlock" : "Lock", icon: child.locked ? LockOpen : Lock, onSelect: () => void git.lockWorktree(repositoryId, child) },
          { label: "Move", icon: FolderInput, onSelect: () => void git.moveWorktree(repositoryId, child) },
          { separator: true },
          { label: "Remove", icon: Trash2, danger: true, disabled: child.locked, onSelect: () => void git.removeWorktree(repositoryId, child) },
        );
      }
    } else if (isOpen(repositoryId, parent)) {
      const path = child.label;
      items.push(
        child.setUp
          ? { label: "Check out the commit this repository has", icon: RefreshCw, onSelect: event => void git.checkOutRecordedCommit(props.tabId, path, event) }
          : { label: "Set up", icon: RefreshCw, onSelect: () => void git.updateSubmodules(props.tabId, [path]) },
        { label: "Change its address", icon: Pencil, onSelect: () => void git.setSubmoduleUrl(props.tabId, path, null) },
        { label: "Branch it follows", icon: GitBranch, onSelect: () => void git.setSubmoduleBranch(props.tabId, path, null) },
        { separator: true },
        { label: "Remove", icon: Trash2, danger: true, onSelect: () => void git.removeSubmodule(props.tabId, path) },
      );
    } else {
      items.push({ label: "Open its repository to change it", icon: Info, disabled: true, onSelect: () => undefined });
    }
    useContextMenuState.openContextMenu(event, items);
  }

  // Worktrees and submodules under an open row, theirs under them.
  function childItems(prefix: string, repositoryId: string, parent: string | null, chain: string | null, depth: number): PickerItem[] {
    if (!git.childrenOpen(repositoryId, parent)) return [];
    return (git.childrenOf(repositoryId, parent) ?? []).flatMap(child => {
      const label = chain ? `${chain} / ${child.label}` : child.label;
      const inside: Inside = { path: child.path, label, kind: child.kind };
      const item: PickerItem = {
        id: `${prefix}${repositoryId}|${child.path}`,
        label: child.label,
        depth,
        hint: () => childHint(child),
        icon: child.kind === "worktree" ? FolderTree : Box,
        current: isOpen(repositoryId, child.path),
        faint: !child.setUp,
        expander: child.hasChildren ? { open: git.childrenOpen(repositoryId, child.path), toggle: () => git.toggleChildren(repositoryId, child.path) } : undefined,
        dot: () => ((child.changes ?? 0) > 0 ? "Has changes" : null),
        onSelect: () => {
          if (child.setUp && !isOpen(repositoryId, child.path)) void git.selectRepository(props.tabId, repositoryId, inside);
          else if (!child.setUp && child.kind === "submodule" && isOpen(repositoryId, parent)) void git.updateSubmodules(props.tabId, [child.label]);
        },
        onContextMenu: event => openChildMenu(event, repositoryId, parent, child, inside),
      };
      return [item, ...childItems(prefix, repositoryId, child.path, label, depth + 1)];
    });
  }

  function repositoryRow(repository: Repository, id: string): PickerItem {
    const hidden = useForgeState.privacyOf(repository);
    return {
      id,
      label: repository.name,
      depth: 0,
      hint: () => (repository.path ? undefined : "Not on this computer"),
      // Like the clone dialog: a lock for private, a globe for public, a folder when no account lists it.
      icon: hidden === null ? FolderGit : hidden ? Lock : Globe,
      iconTooltip: hidden === null ? undefined : hidden ? "Private" : "Public",
      badge: useForgeState.forkOf(repository) ? { icon: GitFork, tooltip: "A fork" } : undefined,
      current: isOpen(repository.id, null),
      faint: !repository.path,
      expander: repository.path && git.hasChildren(repository.id)
        ? { open: git.childrenOpen(repository.id, null), toggle: () => git.toggleChildren(repository.id, null) }
        : undefined,
      dot: () => (repository.path && git.hasChanges(repository.id) ? "Has changes" : null),
      onSelect: () => {
        if (!repository.path) setOpen(false);
        if (!isOpen(repository.id, null)) void git.selectRepository(props.tabId, repository.id);
      },
      onContextMenu: (event: MouseEvent) => openRepositoryMenu(event, repository.id),
    };
  }

  // The prefix keeps row ids apart when a repository shows both in Recent and in its section.
  function rowsOf(repositories: Repository[], prefix = ""): PickerItem[] {
    return repositories.flatMap(repository => [repositoryRow(repository, `${prefix}${repository.id}`), ...childItems(prefix, repository.id, null, null, 1)]);
  }

  // The last opened repositories first, then Fran's groups, then by owner like the clone dialog, then the ones on no forge.
  const groups = createMemo<PickerGroup[]>(() => {
    const recent = useSettingsState.settings.recentConnections
      .flatMap(item => (item.kind === "git" ? [git.repository(item.id)] : []))
      .filter((repository): repository is Repository => Boolean(repository))
      .slice(0, RECENT_SHOWN);
    const sections = repositorySections(git.repositories(), git.repositoryGroups(), useForgeState.accounts(), useForgeState.orgsOf);
    const closable = (key: string) => ({ key, open: git.closedSections.isOpen(key), toggle: () => git.closedSections.toggle(key) });
    return [
      ...(recent.length > 0 ? [{ title: "Recent", items: rowsOf(recent, "recent:"), closable: closable("recent") }] : []),
      ...sections.map(section => ({ title: section.title, kind: section.kind, items: rowsOf(section.repositories), closable: closable(section.key) })),
    ];
  });

  return (
    <>
      <button ref={button} type="button" class={[styles.Picker, styles.RepoPicker, { [styles.PickerOpen]: open() }]} onClick={togglePicker} onContextMenu={openButtonMenu}>
        <span class={styles.PickerIcon}>
          <Show when={opening()} fallback={<FolderGit size={16} />}>
            <Spinner size={16} />
          </Show>
        </span>
        <span class={styles.PickerText}>
          <span class={styles.PickerCaption}>{opening() ? "Opening" : "Current repository"}</span>
          <span ref={fullTextTooltip(label)} class={styles.PickerLabel}>{label()}</span>
        </span>
        <ChevronDown size={14} class={styles.PickerChevron} />
      </button>
      <Show when={open()}>
        <PickerPopover
          anchor={button}
          panel
          roomy
          groups={groups()}
          placeholder="Find a repository"
          empty="No repository matches"
          header={
            <Button variant="subtle" onClick={openAddMenu}>
              Add
              <ChevronDown size={14} />
            </Button>
          }
          onClose={() => setOpen(false)}
        />
      </Show>
    </>
  );
}

export default RepoPicker;
