import { createMemo, createRoot, createSignal, createStore } from "solid-js";
import { immediateWrite } from "@core/helpers/immediateWrite";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { AccountsView, BranchAccess, DeviceStart, ForgeAccount, ForgeInfo, ForgeIssue, ForgeUser, GitProfile, ProfileDraft, Repository } from "@core/types";
import useToastState from "./toastState";
import usePromptState from "./promptState";
import { errorMessage, isAppError } from "@core/helpers/errors";
import { forgeModule } from "@core/forges";
import useSettingsState from "./settingsState";

// Issues and people are asked for again after this, and the forge answers from its ETag when nothing changed.
const LISTS_KEPT_MS = 5 * 60_000;
// Pictures load a few at a time, since a history page can show many authors at once.
const PICTURES_AT_ONCE = 4;

import { GITHUB_HOST, forgeOf } from "@core/helpers/git/forge";

export { GITHUB_HOST };

type Kept<T> = { at: number, value: Promise<T> };

export type DeviceSignIn = DeviceStart & { waiting: boolean };

function useForgeStateInner() {
  const { pushError, pushToast } = useToastState;
  const [view, setView] = createSignal<AccountsView>({ version: 1, accounts: [], profiles: [], signedOut: [], deviceSignIn: false });
  const [device, setDevice] = createSignal<DeviceSignIn | null>(null);
  const [tokenFor, setTokenFor] = createSignal<string | null>(null);
  const [pictures, writePictures] = createStore<Record<string, string | null>>({});
  const setPictures = immediateWrite(writePictures);
  const infos = new Map<string, Promise<ForgeInfo | null>>();
  const issues = new Map<string, Kept<ForgeIssue[]>>();
  const people = new Map<string, Kept<ForgeUser[]>>();
  const asked = new Set<string>();
  const waitingPictures: (() => Promise<void>)[] = [];
  let picturesRunning = 0;

  const accounts = createMemo(() => view().accounts);
  const profiles = createMemo(() => view().profiles);
  // Each account's organizations, and whether repositories the accounts can see are private, by `host/owner/name`.
  const [orgs, setOrgs] = createSignal<Record<string, string[]>>({});
  const [visibility, setVisibility] = createSignal<Record<string, { private: boolean, fork: boolean }>>({});

  // Said once, so a list that keeps failing doesn't say so on every load.
  let lastListProblem: string | null = null;

  // The same lists the clone dialog shows, read once per sign-in so repository lists can say what's private. Takes the
  // accounts it was just given, since a signal written a moment ago still reads its old value until the next flush.
  async function loadRepositoryLists(known: AccountsView) {
    const usable = known.accounts.filter(account => !known.signedOut.includes(account.id));
    const results = await Promise.allSettled(usable.map(account => Promise.all([
      safeInvoke("forge_repositories", { accountId: account.id }),
      safeInvoke("forge_owners", { accountId: account.id }).catch(() => [] as string[]),
    ]).then(([repos, owners]) => ({ account, repos, owners }))));
    const nextOrgs: Record<string, string[]> = {};
    const nextVisibility: Record<string, { private: boolean, fork: boolean }> = {};
    const failedAt = results.findIndex(result => result.status === "rejected");
    const failed = results[failedAt];
    const problem = failed?.status === "rejected" ? `${forgeModule(usable[failedAt].kind).label}: ${errorMessage(failed.reason)}` : null;
    if (problem && problem !== lastListProblem) pushToast(`Couldn't read your repositories, so private, public and forks aren't marked. ${problem}`, "error", 7000);
    lastListProblem = problem;
    for (const result of results) {
      if (result.status !== "fulfilled") continue;
      nextOrgs[result.value.account.id] = result.value.owners;
      for (const repo of result.value.repos) nextVisibility[`${result.value.account.host}/${repo.owner}/${repo.name}`.toLowerCase()] = { private: repo.private, fork: repo.fork };
    }
    setOrgs(nextOrgs);
    setVisibility(nextVisibility);
  }

  function orgsOf(accountId: string): string[] {
    return orgs()[accountId] ?? [];
  }

  // Whether a saved repository is private on its forge, null when it's on none or no signed-in account lists it.
  function privacyOf(repository: Pick<Repository, "remotes">): boolean | null {
    return listed(repository)?.private ?? null;
  }

  // Whether a saved repository is a fork on its forge, as the signed-in accounts' lists say.
  function forkOf(repository: Pick<Repository, "remotes">): boolean {
    return listed(repository)?.fork ?? false;
  }

  function listed(repository: Pick<Repository, "remotes">): { private: boolean, fork: boolean } | null {
    const place = forgeOf(repository, accounts());
    return place ? (visibility()[`${place.host}/${place.owner}/${place.name}`.toLowerCase()] ?? null) : null;
  }

  async function load() {
    try {
      const fresh = await safeInvoke("forge_accounts");
      setView(fresh);
      void loadRepositoryLists(fresh);
    } catch (error) {
      pushError(error);
    }
    infos.clear();
    // Signing in or out decides whether a repository's change requests can be read.
    void import("./changeRequestState").then(module => module.default.forgetAll());
  }

  function account(id: string | null | undefined): ForgeAccount | undefined {
    return id ? accounts().find(item => item.id === id) : undefined;
  }

  function signedOut(id: string): boolean {
    return view().signedOut.includes(id);
  }

  function describe(account: ForgeAccount): string {
    return account.host === GITHUB_HOST ? account.login : `${account.login} on ${account.host}`;
  }

  // Shows the code and waits for it to be entered in the browser. Without the OAuth app in this build, a token is asked for.
  async function signIn() {
    if (!view().deviceSignIn) {
      openTokenSignIn(GITHUB_HOST);
      return;
    }
    let started: DeviceStart;
    try {
      started = await safeInvoke("forge_device_start");
    } catch (error) {
      pushError(error);
      return;
    }
    setDevice({ ...started, waiting: true });
    void safeInvoke("open_link", { url: started.verificationUri }).catch(() => undefined);
    try {
      const signed = await safeInvoke("forge_device_finish", { id: started.id });
      if (signed) pushToast(`Signed in to GitHub as ${signed.login}`, "success");
      await load();
    } catch (error) {
      if (device()?.id === started.id) pushError(error);
    } finally {
      setDevice(current => (current?.id === started.id ? null : current));
    }
  }

  function cancelSignIn() {
    const current = device();
    if (!current) return;
    setDevice(null);
    void safeInvoke("forge_device_cancel", { id: current.id });
  }

  function openTokenSignIn(host: string) {
    setTokenFor(host);
  }

  function closeTokenSignIn() {
    setTokenFor(null);
  }

  // Throws, so the dialog can show what went wrong next to the field.
  async function addToken(host: string, token: string): Promise<ForgeAccount> {
    const added = await safeInvoke("forge_add_token", { host, token });
    await load();
    pushToast(`Signed in to ${added.host} as ${added.login}`, "success");
    setTokenFor(null);
    return added;
  }

  async function removeAccount(id: string) {
    const known = account(id);
    if (!known) return;
    const sure = await usePromptState.confirm({
      title: "Sign out",
      message: `Sign out of ${known.host} as ${known.login}? Its token is deleted here and on the computers it syncs to. Repositories that used it sign in with another account for ${known.host}, or ask for a password.`,
      confirmLabel: "Sign out",
      danger: true,
    });
    if (!sure) return;
    try {
      await safeInvoke("forge_remove_account", { id });
      await load();
      void import("./gitState").then(module => module.default.loadRepositories());
    } catch (error) {
      pushError(error);
    }
  }

  // A sign-in from before Fran asked for this permission is offered a new one.
  async function addSigningKey(accountId: string, keyId: string, keyLabel: string) {
    const known = account(accountId);
    if (!known) return;
    const forge = forgeModule(known.kind).label;
    try {
      const added = await safeInvoke("forge_add_signing_key", { accountId, keyId });
      pushToast(added === "added" ? `Added ${keyLabel} to ${describe(known)} on ${forge} as a signing key` : `${keyLabel} is already a signing key of ${describe(known)} on ${forge}`, "success");
    } catch (error) {
      if (!isAppError(error) || error.detail.kind !== "forgeSignedOut") {
        pushError(error);
        return;
      }
      const again = await usePromptState.confirm({
        title: "Sign in again",
        message: `${errorMessage(error)} Then add the key once more.`,
        confirmLabel: "Sign in again",
      });
      if (!again) return;
      if (known.host === GITHUB_HOST) void signIn();
      else openTokenSignIn(known.host);
    }
  }

  async function saveProfile(draft: ProfileDraft): Promise<GitProfile> {
    const saved = await safeInvoke("forge_save_profile", { draft });
    await load();
    return saved;
  }

  async function deleteProfile(id: string) {
    const known = profiles().find(profile => profile.id === id);
    if (!known) return;
    const sure = await usePromptState.confirm({
      title: "Delete profile",
      message: `Delete the profile ${known.authorName} <${known.email}>? Repositories that used it commit as git's own settings say again.`,
      confirmLabel: "Delete",
      danger: true,
    });
    if (!sure) return;
    try {
      await safeInvoke("forge_delete_profile", { id });
      await load();
      void import("./gitState").then(module => module.default.loadRepositories());
    } catch (error) {
      pushError(error);
    }
  }

  // Asked once per repository until accounts or its remotes change.
  function info(repository: string | null): Promise<ForgeInfo | null> {
    if (!repository) return Promise.resolve(null);
    let found = infos.get(repository);
    if (!found) {
      found = safeInvoke("forge_info", { repository }).catch(() => null);
      infos.set(repository, found);
    }
    return found;
  }

  function forgetInfo(repository: string) {
    infos.delete(repository);
    issues.delete(repository);
    people.delete(repository);
  }

  function kept<T>(map: Map<string, Kept<T>>, repository: string, load: () => Promise<T>): Promise<T> {
    const current = map.get(repository);
    if (current && Date.now() - current.at < LISTS_KEPT_MS) return current.value;
    const value = load().catch(() => {
      map.delete(repository);
      return [] as T;
    });
    map.set(repository, { at: Date.now(), value });
    return value;
  }

  function issuesOf(repository: string): Promise<ForgeIssue[]> {
    return kept(issues, repository, () => safeInvoke("forge_issues", { repository }));
  }

  function peopleOf(repository: string): Promise<ForgeUser[]> {
    return kept(people, repository, () => safeInvoke("forge_people", { repository }));
  }

  function branchAccess(repository: string, branch: string): Promise<BranchAccess | null> {
    return safeInvoke("forge_branch_access", { repository, branch }).catch(() => null);
  }

  function runPictures() {
    while (picturesRunning < PICTURES_AT_ONCE && waitingPictures.length > 0) {
      const next = waitingPictures.shift()!;
      picturesRunning++;
      void next().finally(() => {
        picturesRunning--;
        runPictures();
      });
    }
  }

  // A data address once loaded, null while loading or when there's none. Only rows on screen ask.
  function picture(repository: string | null, email: string): string | null {
    const key = email.trim().toLowerCase();
    if (!repository || !key || !useSettingsState.settings.git.authorPictures) return null;
    const known = pictures[key];
    if (known !== undefined) return known;
    if (!asked.has(key)) {
      asked.add(key);
      waitingPictures.push(async () => {
        // A repository elsewhere has none to show, which mustn't stand for the same author in one on GitHub.
        if ((await info(repository))?.host !== GITHUB_HOST) {
          asked.delete(key);
          return;
        }
        let found: string | null;
        try {
          found = await safeInvoke("forge_avatar", { repository, email: key });
        } catch {
          // Offline or a server error: the next time the author is on screen asks again.
          asked.delete(key);
          return;
        }
        setPictures(current => {
          current[key] = found;
        });
      });
      runPictures();
    }
    return null;
  }

  // A forge user's own picture address, fetched through Rust like pictures in descriptions. Null until it's there.
  function userPicture(repository: string | null, url: string | null): string | null {
    if (!repository || !url || !useSettingsState.settings.git.authorPictures) return null;
    const key = `url:${url}`;
    const known = pictures[key];
    if (known !== undefined) return known;
    if (!asked.has(key)) {
      asked.add(key);
      waitingPictures.push(async () => {
        try {
          const found = await safeInvoke("forge_picture", { repository, url: url.includes("?") ? `${url}&s=64` : `${url}?s=64` });
          setPictures(current => {
            current[key] = found;
          });
        } catch {
          asked.delete(key);
        }
      });
      runPictures();
    }
    return null;
  }

  async function fork(repository: string): Promise<boolean> {
    try {
      const made = await safeInvoke("forge_fork", { repository });
      forgetInfo(repository);
      pushToast(`Forked to ${made.owner}/${made.name}. It's origin now, and the original is upstream.`, "success");
      return true;
    } catch (error) {
      pushError(error);
      return false;
    }
  }

  async function setRepositoryAccount(repository: string, accountId: string | null) {
    try {
      await safeInvoke("git_set_repository_account", { id: repository, account: accountId });
      forgetInfo(repository);
    } catch (error) {
      pushError(error);
    }
  }

  async function setRepositoryProfile(repository: string, profile: string | null) {
    try {
      await safeInvoke("git_set_repository_profile", { id: repository, profile });
    } catch (error) {
      pushError(error);
    }
  }

  return {
    view,
    accounts,
    profiles,
    load,
    account,
    signedOut,
    describe,
    device,
    signIn,
    cancelSignIn,
    tokenFor,
    openTokenSignIn,
    closeTokenSignIn,
    addToken,
    removeAccount,
    addSigningKey,
    saveProfile,
    deleteProfile,
    info,
    forgetInfo,
    issuesOf,
    peopleOf,
    branchAccess,
    picture,
    userPicture,
    fork,
    setRepositoryAccount,
    setRepositoryProfile,
    orgsOf,
    privacyOf,
    forkOf,
  };
}

const useForgeState = createRoot(useForgeStateInner);
export default useForgeState;
