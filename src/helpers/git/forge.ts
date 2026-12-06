import { ForgeAccount, Repository } from "@core/types";

export const GITHUB_HOST = "github.com";

// Host and path of a remote address without its transport, login, port and `.git`, like Rust's `plain_remote`.
export function plainRemote(url: string): { host: string, path: string } | null {
  const trimmed = url.trim().replace(/\/+$/, "");
  let rest: string;
  const scheme = trimmed.indexOf("://");
  if (scheme >= 0) {
    rest = trimmed.slice(scheme + 3);
  } else {
    // `user@host:path`, as long as it isn't a Windows path like `C:\repo`.
    const colon = trimmed.indexOf(":");
    const host = trimmed.slice(0, colon);
    if (colon <= 1 || /[\\/]/.test(host)) return null;
    rest = `${host}/${trimmed.slice(colon + 1)}`;
  }
  const slash = rest.indexOf("/");
  if (slash < 0) return null;
  let host = rest.slice(0, slash);
  host = host.slice(host.lastIndexOf("@") + 1).split(":")[0].toLowerCase();
  const path = rest.slice(slash + 1).replace(/\/+$/, "").replace(/\.git$/, "");
  return host && path ? { host, path } : null;
}

export type RepositoryForge = { host: string, owner: string, name: string, webUrl: string, label: string };

// The repository's place on GitHub, from its first remote there or on the host of a saved account.
export function forgeOf(repository: Pick<Repository, "remotes">, accounts: ForgeAccount[]): RepositoryForge | null {
  for (const remote of repository.remotes) {
    const plain = plainRemote(remote.url);
    if (!plain) continue;
    const known = plain.host === GITHUB_HOST || accounts.some(account => account.host === plain.host);
    const parts = plain.path.split("/");
    if (!known || parts.length !== 2) continue;
    const [owner, name] = parts;
    const label = plain.host === GITHUB_HOST ? "GitHub" : plain.host;
    return { host: plain.host, owner, name, webUrl: `https://${plain.host}/${owner}/${name}`, label };
  }
  return null;
}
