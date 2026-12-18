import { ClipboardCopy, CodeXml, Copy, ExternalLink, FileClock, FolderOpen, ScanText } from "@core/icons";
import useGitState from "@core/states/gitState";
import { copyText } from "@core/helpers/clipboard";
import { IS_MAC, IS_WINDOWS } from "@core/helpers/platform";
import { MenuAction, MenuItem } from "@core/states/contextMenuState";
import { sshFolder } from "@core/helpers/git/sshFolder";

export const fileManagerName = IS_WINDOWS ? "Explorer" : IS_MAC ? "Finder" : "File manager";
export const revealLabel = IS_WINDOWS ? "Show in Explorer" : IS_MAC ? "Show in Finder" : "Show in the file manager";

function onHost(tabId: string): boolean {
  return sshFolder(useGitState.tab(tabId)?.root) !== null;
}

// "Open in Zed", or a disabled item saying none was found. `line` counts from 1.
export function editorMenuItem(tabId: string, path: string, line?: number): MenuItem {
  const git = useGitState;
  if (onHost(tabId)) return { label: "Open in an editor", icon: CodeXml, hint: "On an SSH host", disabled: true, onSelect: () => undefined };
  const editor = git.editorFor(git.tab(tabId)?.repositoryId ?? null);
  if (!editor) return { label: "Open in an editor", icon: CodeXml, hint: "None found", disabled: true, onSelect: () => undefined };
  const label = line === undefined ? `Open in ${editor.name}` : `Open in ${editor.name} at line ${line}`;
  return { label, icon: CodeXml, onSelect: () => void git.openInEditor(tabId, path, line) };
}

// "Open in Zed" for a folder of the open checkout, or with `repositoryId` and no tab the repository's own folder.
export function folderEditorMenuItem(target: { tabId: string, path: string } | { repositoryId: string }): MenuAction {
  const git = useGitState;
  const repositoryId = "repositoryId" in target ? target.repositoryId : git.tab(target.tabId)?.repositoryId ?? null;
  if (sshFolder(git.repository(repositoryId)?.path)) return { label: "Open in an editor", icon: CodeXml, hint: "On an SSH host", disabled: true, onSelect: () => undefined };
  const editor = git.editorFor(repositoryId);
  if (!editor) return { label: "Open in an editor", icon: CodeXml, hint: "None found", disabled: true, onSelect: () => undefined };
  if (!editor.opensFolders) return { label: `Open in ${editor.name}`, icon: CodeXml, hint: "Opens files only", disabled: true, onSelect: () => undefined };
  function open() {
    if ("repositoryId" in target) void git.openRepositoryInEditor(target.repositoryId);
    else void git.openInEditor(target.tabId, target.path);
  }
  return { label: `Open in ${editor.name}`, icon: CodeXml, onSelect: open };
}

// "History of this file", or of a folder with `folder`.
export function historyMenuItem(tabId: string, path: string, folder = false): MenuItem {
  return { label: folder ? "History of this folder" : "History of this file", icon: FileClock, onSelect: () => useGitState.showFileHistory(tabId, path) };
}

// The items every file row has, in Changes and in a commit. `blameAt` is the commit whose version of the file blame
// shows, null for the file on disk, and false where the file isn't there to blame.
export function fileMenuItems(tabId: string, path: string, blameAt: string | null | false = null, ownHistory = true): MenuItem[] {
  const git = useGitState;
  // Programs on this computer can't open a file on an SSH host.
  const here: MenuItem[] = onHost(tabId)
    ? []
    : [
      editorMenuItem(tabId, path),
      { label: revealLabel, icon: FolderOpen, onSelect: () => void git.revealPath(tabId, path) },
      { label: "Open with the default program", icon: ExternalLink, onSelect: () => void git.openPath(tabId, path) },
      { separator: true },
    ];
  const history: MenuItem[] = ownHistory
    ? [
      historyMenuItem(tabId, path),
      { label: "Blame", icon: ScanText, disabled: blameAt === false, onSelect: () => blameAt !== false && git.openBlame(tabId, path, blameAt) },
      { separator: true },
    ]
    : [];
  return [
    ...here,
    ...history,
    { label: "Copy path", icon: ClipboardCopy, onSelect: () => void copyText(path) },
    { label: "Copy full path", icon: Copy, onSelect: () => void copyText(git.fullPath(tabId, path)) },
  ];
}
