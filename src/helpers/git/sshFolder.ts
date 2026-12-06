import useSshState from "@core/states/sshState";

const SCHEME = "fran-ssh://";

// A folder on a saved SSH host is `fran-ssh://<host id>/<path there>`, as Rust names it.
export function sshFolder(path: string | null | undefined): { hostId: string, folder: string } | null {
  if (!path?.startsWith(SCHEME)) return null;
  const rest = path.slice(SCHEME.length).replaceAll("\\", "/");
  const slash = rest.indexOf("/");
  const hostId = slash === -1 ? rest : rest.slice(0, slash);
  if (!hostId) return null;
  return { hostId, folder: slash === -1 ? "/" : rest.slice(slash) };
}

export function sshPath(hostId: string, folder: string): string {
  return `${SCHEME}${hostId}/${folder.replace(/^\/+/, "")}`;
}

// What the window shows for a folder: `Build box:/srv/app` for one on an SSH host, else the path itself.
export function shownFolder(path: string): string {
  const remote = sshFolder(path);
  if (!remote) return path;
  return `${useSshState.host(remote.hostId)?.label ?? "SSH host"}:${remote.folder}`;
}
