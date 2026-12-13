import { Box, ClipboardCopy, Copy, Download, ExternalLink, FolderInput, FolderOpen, FolderSearch, FolderTree, GitFork, Pencil, Plus, RefreshCw, Settings, SquarePlus, SquareTerminal, Trash2 } from "@core/icons";
import useGitState from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import usePromptState from "@core/states/promptState";
import useToastState from "@core/states/toastState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { RepositoryForge, forgeOf } from "@core/helpers/git/forge";
import { groupKey, itemKey } from "@core/states/syncState";
import { MenuAction, MenuItem } from "@core/states/contextMenuState";
import { copyText } from "@core/helpers/clipboard";
import { groupSyncMenu, syncMenu } from "@core/helpers/syncTargets";
import { sshFolder } from "@core/helpers/git/sshFolder";
import { fileManagerName, folderEditorMenuItem, revealLabel } from "./fileMenu";

type OpenInItem = MenuAction & { program: string };

// "Open in Windows Terminal", or a disabled item saying none was found.
export function terminalMenuItem(repositoryId: string, tabId: string | null): MenuAction {
  const git = useGitState;
  const terminal = git.terminalFor(repositoryId);
  if (!terminal) return { label: "Open in a terminal", icon: SquareTerminal, hint: "None found", disabled: true, onSelect: () => undefined };
  return { label: `Open in ${terminal.name}`, icon: SquareTerminal, onSelect: () => void git.openTerminal(repositoryId, tabId) };
}

// The programs that open the repository's folder, or with `tabId` the one that tab has open. Only Fran's own terminal
// opens one on an SSH host. `program` is its name alone.
export function openInItems(repositoryId: string, tabId: string | null): OpenInItem[] {
  const git = useGitState;
  if (sshFolder(git.repository(repositoryId)?.path)) return [{ program: "Terminal", label: "Open in a terminal", icon: SquareTerminal, onSelect: () => void git.openTerminal(repositoryId, tabId) }];
  return [
    { program: git.editorFor(repositoryId)?.name ?? "Editor", ...folderEditorMenuItem(tabId ? { tabId, path: "" } : { repositoryId }) },
    { program: git.terminalFor(repositoryId)?.name ?? "Terminal", ...terminalMenuItem(repositoryId, tabId) },
    { program: fileManagerName, label: revealLabel, icon: FolderOpen, onSelect: () => void git.revealFolder(repositoryId, tabId) },
  ];
}

export function viewOnlineItem(online: RepositoryForge): OpenInItem {
  return { program: online.label, label: `View on ${online.label}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: online.webUrl }).catch(useToastState.pushError) };
}

// A repository's menu, on the repository button and on its row in the picker. With `tabId` the folder actions use the
// folder that tab has open, a worktree or submodule too. `closePicker` runs before anything that opens a dialog.
export function repositoryMenuItems(repositoryId: string, tabId: string | null, closePicker: () => void = () => undefined): MenuItem[] {
  const git = useGitState;
  const forge = useForgeState;
  const repository = git.repository(repositoryId);
  if (!repository) return [];
  const shown = tabId ? git.tab(tabId) : undefined;
  const here = shown?.repositoryId === repositoryId && Boolean(shown.checkout);
  const atRoot = here && !shown?.inside;
  const folder = git.folderPath(repositoryId, here ? tabId : null);
  const items: MenuItem[] = repository.path ? [] : placeItems(repositoryId, tabId, closePicker);
  if (repository.path) {
    items.push({ label: "Open in a new tab", icon: SquarePlus, onSelect: () => { closePicker(); void git.openInNewTab(repositoryId); } }, { separator: true });
    items.push(...openInItems(repositoryId, here ? tabId : null), { separator: true });
  }
  items.push({ label: "Copy name", icon: ClipboardCopy, onSelect: () => void copyText(repository.name) });
  if (folder) items.push({ label: "Copy folder path", icon: Copy, onSelect: () => void copyText(sshFolder(folder)?.folder ?? folder) });
  items.push({ separator: true });
  // Changes to worktrees and submodules go through the repository the tab has open.
  if (here && tabId) {
    items.push({
      label: "Worktrees and submodules",
      icon: FolderTree,
      children: [
        { label: "New worktree", icon: Plus, onSelect: () => { closePicker(); git.openNewWorktree(tabId); } },
        { label: "Forget worktrees whose folder is gone", icon: Trash2, onSelect: () => void git.pruneWorktrees(repositoryId) },
        { separator: true },
        { label: "Add a submodule", icon: Box, disabled: !atRoot, onSelect: () => { closePicker(); void git.addSubmodule(tabId); } },
        { label: "Set up and update all submodules", icon: RefreshCw, disabled: !atRoot, onSelect: () => void git.updateSubmodules(tabId, []) },
        { label: "Sync submodule addresses", icon: RefreshCw, disabled: !atRoot, onSelect: () => void git.syncSubmodules(tabId) },
      ],
    });
  }
  const openTab = here ? tabId : null;
  const online = openTab ? git.forgeOfTab(openTab) : forgeOf(repository, forge.accounts());
  if (online) {
    items.push(viewOnlineItem(online));
    const signedIn = forge.accounts().some(account => account.host === online.host && !forge.signedOut(account.id));
    if (repository.path && signedIn) {
      items.push({ label: `Fork on ${online.label}`, icon: GitFork, onSelect: () => { closePicker(); void forkRepository(repositoryId, openTab, online); } });
    }
  }
  if (repository.path) items.push({ label: "Repository settings", icon: Settings, onSelect: () => { closePicker(); git.openSettings(repositoryId); } });
  const key = itemKey("repository", repositoryId);
  items.push(
    { separator: true },
    { label: "Rename", icon: Pencil, onSelect: () => void git.renameRepository(repositoryId) },
    groupMenuItem(repositoryId, repository.group, closePicker),
    ...syncMenu(key, repository.name, "repositories"),
    ...(repository.group ? groupSyncMenu(groupKey("repository", repository.group), "repositories") : []),
    { label: "Delete", icon: Trash2, danger: true, onSelect: () => void git.removeRepository(repositoryId) },
  );
  return items;
}

// Your own copy on the forge, to push to when you can't push to the original. With `tabId`, of what that tab has open.
async function forkRepository(repositoryId: string, tabId: string | null, online: RepositoryForge) {
  const git = useGitState;
  const place = (tabId ? git.placeOf(tabId) : null) ?? repositoryId;
  const checkout = tabId ? git.tab(tabId)?.checkout ?? null : null;
  const sure = await usePromptState.confirm({
    title: `Fork ${online.owner}/${online.name}?`,
    message: `${online.label} makes a copy in your account. Here, origin becomes your copy and the original becomes upstream, and the current branch pushes to your copy.`,
    confirmLabel: "Fork",
  });
  if (!sure) return;
  if (!(await useForgeState.fork(place, checkout))) return;
  git.remotesChanged(place);
  await git.loadRepositories();
}

// The items for a repository that came from another computer and isn't on this one.
function placeItems(repositoryId: string, tabId: string | null, closePicker: () => void): MenuItem[] {
  const git = useGitState;
  const repository = git.repository(repositoryId);
  const missingInGroup = repository?.group ? git.repositories().filter(item => item.group === repository.group && !item.path && item.remotes.length > 0).length : 0;
  const items: MenuItem[] = [];
  if (repository?.remotes.length) items.push({ label: "Clone", icon: Download, onSelect: () => { closePicker(); git.openClone(tabId, repositoryId); } });
  items.push({ label: "Pick its folder", icon: FolderSearch, onSelect: () => { closePicker(); void git.locateRepository(tabId, repositoryId); } });
  if (repository?.group && missingInGroup > 1) {
    const group = repository.group;
    items.push({ label: `Clone all of ${group}`, icon: Download, hint: `${missingInGroup} not here`, onSelect: () => { closePicker(); void git.cloneGroup(group); } });
  }
  items.push({ separator: true });
  return items;
}

function groupMenuItem(repositoryId: string, current: string | null, closePicker: () => void): MenuItem {
  const git = useGitState;
  const others = git.repositoryGroups().filter(group => group !== current);
  return {
    label: "Move to group",
    icon: FolderInput,
    hint: current ?? undefined,
    children: [
      ...others.map(group => ({ label: group, onSelect: () => void git.setRepositoryGroup([repositoryId], group) })),
      ...(others.length > 0 ? [{ separator: true } as MenuItem] : []),
      { label: "New group", icon: Plus, onSelect: () => { closePicker(); void git.newRepositoryGroup([repositoryId]); } },
      ...(current ? [{ label: "Out of its group", onSelect: () => void git.setRepositoryGroup([repositoryId], null) }] : []),
    ],
  };
}
