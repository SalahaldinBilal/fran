import { createSignal } from "solid-js";
import { ForgeAccount, Repository } from "@core/types";
import { forgeOf } from "./forge";

export type ClosedSections = { isOpen: (key: string) => boolean, toggle: (key: string) => void };

// Which sections of a list are closed, by section key.
export function createClosedSections(): ClosedSections {
  const [closed, setClosed] = createSignal<ReadonlySet<string>>(new Set());
  return {
    isOpen: key => !closed().has(key),
    toggle(key) {
      const next = new Set(closed());
      if (!next.delete(key)) next.add(key);
      setClosed(next);
    },
  };
}

// How an account can see a repository: its own, through one of its organizations, or added to someone else's.
export type Access = "personal" | "org" | "shared";

export const ACCESS_RANK: Record<Access, number> = { personal: 0, org: 1, shared: 2 };
export const ACCESS_LABEL: Record<Access, string> = { personal: "Yours", org: "Your organization", shared: "Shared with you" };

export function accessOf(owner: string, account: ForgeAccount, orgs: string[]): Access {
  const lower = owner.toLowerCase();
  if (lower === account.login.toLowerCase()) return "personal";
  return orgs.some(org => org.toLowerCase() === lower) ? "org" : "shared";
}

// A saved repository, or one found in a folder, which has a name, remotes and maybe a group.
type Listable = Pick<Repository, "name" | "remotes"> & { group?: string | null };

export type RepositorySection<T> = { key: string, title: string, kind: string | null, repositories: T[] };

const byName = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: "base" });

// Repositories the way the clone dialog lists a forge's: the groups made in Fran first, then by owner (yours,
// your organizations', then shared with you), then the ones on no forge, each sorted by name.
export function repositorySections<T extends Listable>(repositories: T[], groups: string[], accounts: ForgeAccount[], orgsOf: (accountId: string) => string[]): RepositorySection<T>[] {
  const sorted = [...repositories].sort((a, b) => byName(a.name, b.name));
  const sections: RepositorySection<T>[] = groups.map(group => ({ key: `group:${group}`, title: group, kind: "Group", repositories: sorted.filter(repository => repository.group === group) }));
  const owners = new Map<string, RepositorySection<T> & { access: Access }>();
  const elsewhere: T[] = [];
  for (const repository of sorted.filter(found => !found.group || !groups.includes(found.group))) {
    const place = forgeOf(repository, accounts);
    if (!place) {
      elsewhere.push(repository);
      continue;
    }
    const onHost = accounts.filter(account => account.host === place.host);
    const access = onHost.length === 0 ? "shared" : onHost.map(account => accessOf(place.owner, account, orgsOf(account.id))).sort((a, b) => ACCESS_RANK[a] - ACCESS_RANK[b])[0];
    const key = `${place.host}/${place.owner.toLowerCase()}`;
    let section = owners.get(key);
    if (!section) {
      section = { key, title: place.owner, kind: onHost.length === 0 ? place.label : ACCESS_LABEL[access], access, repositories: [] };
      owners.set(key, section);
    }
    section.repositories.push(repository);
  }
  const byOwner = [...owners.values()].sort((a, b) => ACCESS_RANK[a.access] - ACCESS_RANK[b.access] || byName(a.title, b.title));
  const rest = elsewhere.length > 0 ? [{ key: "elsewhere", title: byOwner.length + sections.length > 0 ? "Other repositories" : "Repositories", kind: null, repositories: elsewhere }] : [];
  return [...sections.filter(section => section.repositories.length > 0), ...byOwner.map(({ access: _, ...section }) => section), ...rest];
}
