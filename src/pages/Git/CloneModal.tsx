import styles from "./CloneModal.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, untrack } from "solid-js";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { FolderOpen, GitFork, Globe, Lock } from "@core/icons";
import useGitState from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import { errorMessage } from "@core/helpers/errors";
import { fuzzyFilter } from "@core/helpers/fuzzy";
import { ForgeAccount, ForgeRepo } from "@core/types";
import Spinner from "@core/components/Spinner/Spinner";
import { tooltip } from "@core/components/Tooltip/Tooltip";
import useToastState from "@core/states/toastState";
import useSettingsState from "@core/states/settingsState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { IS_WINDOWS } from "@core/helpers/platform";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import useSshState from "@core/states/sshState";
import { shownFolder, sshPath } from "@core/helpers/git/sshFolder";
import { ACCESS_LABEL, ACCESS_RANK, Access, accessOf } from "@core/helpers/git/repositorySections";

const SEPARATOR = IS_WINDOWS ? "\\" : "/";


// One repository in the list, with the account that signs in to clone it. Never the owner, who may be someone else.
type Listed = { key: string, repo: ForgeRepo, account: ForgeAccount, access: Access };

type Section = { key: string, owner: string, label: string, access: Access, items: Listed[] };

const lower = (text: string) => text.toLowerCase();

// One row per repository. Seen by several accounts, it goes with the one that owns it or has it through an
// organization, before one it's only shared with.
function merged(lists: { account: ForgeAccount, repos: ForgeRepo[], orgs: string[] }[]): Listed[] {
  const found = new Map<string, Listed>();
  for (const { account, repos, orgs } of lists) {
    for (const repo of repos) {
      const owner = lower(repo.owner);
      const access = accessOf(repo.owner, account, orgs);
      const key = `${account.host}/${owner}/${lower(repo.name)}`;
      const known = found.get(key);
      if (!known || ACCESS_RANK[access] < ACCESS_RANK[known.access]) found.set(key, { key, repo, account, access });
    }
  }
  return [...found.values()];
}

// Personal repositories first, then organizations, then everyone else's, each owner sorted by name and its
// repositories too.
function sectionsOf(items: Listed[]): Section[] {
  const byOwner = new Map<string, Section>();
  for (const item of items) {
    const key = `${item.account.host}/${lower(item.repo.owner)}`;
    let section = byOwner.get(key);
    if (!section) {
      section = { key, owner: item.repo.owner, label: ACCESS_LABEL[item.access], access: item.access, items: [] };
      byOwner.set(key, section);
    }
    section.items.push(item);
  }
  const sections = [...byOwner.values()];
  for (const section of sections) section.items.sort((a, b) => a.repo.name.localeCompare(b.repo.name, undefined, { sensitivity: "base" }));
  return sections.sort((a, b) => ACCESS_RANK[a.access] - ACCESS_RANK[b.access] || a.owner.localeCompare(b.owner, undefined, { sensitivity: "base" }));
}

function CloneModal() {
  const git = useGitState;
  const [url, setUrl] = createSignal("");
  const [folder, setFolder] = createSignal("");
  const [name, setName] = createSignal("");
  // Until the name is typed in, it follows the address.
  const [nameTyped, setNameTyped] = createSignal(false);
  const shown = createMemo(() => git.cloneFor() !== null);
  // A repository from another computer, which the clone becomes.
  const saved = createMemo(() => git.repository(git.cloneFor()?.repositoryId ?? null) ?? null);
  const title = createMemo(() => (saved() ? `Clone ${saved()?.name}` : "Clone a repository"));
  const running = createMemo(() => git.cloning());
  // This computer, or the id of a saved SSH host the clone goes onto.
  const [place, setPlace] = createSignal("");
  const [placing, setPlacing] = createSignal(false);
  const places = createMemo<SelectItem<string>[]>(() => [
    { value: "", label: "This computer" },
    ...useSshState.file.hosts.map(host => ({ value: host.id, label: host.label || host.host, hint: host.host })),
  ]);
  const into = createMemo(() => {
    if (!folder().trim() || !name().trim()) return "";
    const separator = place() ? "/" : SEPARATOR;
    const joined = `${folder().trim().replace(/[\\/]+$/, "")}${separator}${name().trim()}`;
    return place() ? sshPath(place(), joined) : joined;
  });
  const ready = createMemo(() => url().trim() !== "" && into() !== "" && !running() && !placing() && (!place() || folder().trim().startsWith("/")));
  const progressText = createMemo(() => {
    const current = running();
    if (!current) return "";
    if (current.stopping) return "Stopping";
    return current.progress ? `${current.progress.phase} ${current.progress.percent}%` : "Starting";
  });
  const percent = createMemo(() => running()?.progress?.percent ?? 0);

  // A fresh dialog each time, starting in the "Clone into" folder. Another folder picked here is for this clone only.
  createEffect(() => (shown() ? useSettingsState.settings.git.cloneFolder : null), (cloneFolder, before) => {
    // Only when it opens, so changing the setting while it's open doesn't empty it.
    if (cloneFolder === null || (before !== null && before !== undefined)) return;
    const repository = untrack(saved);
    setUrl(repository?.remotes[0]?.url ?? "");
    setName("");
    setNameTyped(false);
    setPlace("");
    startHere(cloneFolder);
  });

  function startHere(cloneFolder: string) {
    setFolder(cloneFolder);
    if (!cloneFolder) {
      void safeInvoke("git_clone_start", { url: "" }).then(start => place() === "" && setFolder(start.defaultFolder ?? "")).catch(() => undefined);
    }
  }

  // Onto a host it starts in the home folder there, after logging in.
  async function pickPlace(id: string) {
    setPlace(id);
    if (!id) {
      startHere(useSettingsState.settings.git.cloneFolder);
      return;
    }
    setFolder("");
    setPlacing(true);
    const home = await git.connectHost(id);
    setPlacing(false);
    if (place() !== id) return;
    if (home === null) setPlace("");
    else setFolder(home);
  }

  createEffect(() => (nameTyped() ? null : url()), typed => {
    if (typed === null) return;
    let current = true;
    void safeInvoke("git_clone_start", { url: typed }).then(start => current && setName(start.name ?? "")).catch(() => undefined);
    return () => {
      current = false;
    };
  });

  // The signed-in accounts' repositories, to pick from instead of typing an address.
  const usable = createMemo(() => useForgeState.accounts().filter(account => !useForgeState.signedOut(account.id)));
  const [listed, setListed] = createSignal<Listed[] | null>(null);
  const [listProblem, setListProblem] = createSignal<string | null>(null);
  const [search, setSearch] = createSignal("");
  // The row picked last, so the clone signs in with the account it was listed under while the address is still its.
  const [picked, setPicked] = createSignal<Listed | null>(null);
  const listing = createMemo(() => shown() && !saved() && usable().length > 0);
  createEffect(() => (listing() ? usable().map(account => account.id).join(",") : ""), ids => {
    setListed(null);
    setListProblem(null);
    setSearch("");
    setPicked(null);
    if (!ids) return;
    let current = true;
    const accounts = untrack(usable).filter(account => ids.split(",").includes(account.id));
    void Promise.allSettled(accounts.map(account => Promise.all([
      safeInvoke("forge_repositories", { accountId: account.id }),
      safeInvoke("forge_owners", { accountId: account.id }).catch(() => [] as string[]),
    ]).then(([repos, orgs]) => ({ account, repos, orgs })))).then(results => {
      if (!current) return;
      const loaded = results.flatMap(result => (result.status === "fulfilled" ? [result.value] : []));
      const failed = results.find(result => result.status === "rejected");
      if (failed && failed.status === "rejected") setListProblem(errorMessage(failed.reason));
      setListed(loaded.length > 0 || !failed ? merged(loaded) : null);
    });
    return () => {
      current = false;
    };
  });
  const sections = createMemo(() => sectionsOf(fuzzyFilter(search(), listed() ?? [], item => `${item.repo.owner}/${item.repo.name}`)));
  const loadingList = createMemo(() => listed() === null && listProblem() === null);

  function pickListed(item: Listed) {
    setPicked(item);
    setUrl(item.repo.cloneUrl);
    setNameTyped(false);
  }

  async function browse() {
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: "Folder to clone into", defaultPath: folder() || undefined });
      if (typeof picked === "string") setFolder(picked);
    } catch (error) {
      useToastState.pushError(error);
    }
  }

  // A host logged in to only for this dialog is let go again when nothing on it got opened.
  function hide() {
    if (running()) return;
    if (place()) void safeInvoke("git_release_ssh_host", { hostId: place() }).catch(() => undefined);
    git.closeClone();
  }

  function start() {
    if (!ready()) return;
    const typed = url().trim();
    const from = picked();
    void git.clone(typed, into(), from && from.repo.cloneUrl === typed ? from.account.id : null);
  }

  return (
    <Modal
      show={shown()}
      onHide={hide}
      dismissible={!running()}
      title={title()}
      width={listing() ? 680 : 520}
      footer={
        <Show
          when={running()}
          fallback={
            <>
              <Button variant="subtle" onClick={hide}>Cancel</Button>
              <Button variant="primary" onClick={start} disabled={!ready()}>Clone</Button>
            </>
          }
        >
          <Button variant="danger" onClick={git.cancelClone} disabled={running()?.stopping ?? false}>Stop</Button>
        </Show>
      }
    >
      <form
        class={styles.Form}
        onSubmit={event => {
          event.preventDefault();
          start();
        }}
      >
        <Show when={listing()}>
          <Field label="Your repositories">
            <div class={styles.Listed}>
              <Input value={search()} onValue={setSearch} placeholder="Search" clearable disabled={running() !== null || loadingList()} />
              <div class={styles.ListedRows}>
                <Switch>
                  <Match when={loadingList()}>
                    <span class={styles.ListedNote}>
                      <Spinner size={14} />
                      Loading your repositories
                    </span>
                  </Match>
                  <Match when={listed() === null}>
                    <span class={styles.ListedNote}>{listProblem()}</span>
                  </Match>
                  <Match when={sections().length === 0}>
                    <span class={styles.ListedNote}>{search().trim() ? "None match" : "No repositories"}</span>
                  </Match>
                  <Match when={true}>
                    <Show when={listProblem()}>
                      <span class={styles.ListedProblem}>{listProblem()}</span>
                    </Show>
                    <For each={sections()} keyed={section => section.key}>
                      {section => (
                        <>
                          <div class={styles.ListedOwner}>
                            <span>{section().owner}</span>
                            <span class={styles.ListedOwnerKind}>{section().label}</span>
                          </div>
                          <For each={section().items} keyed={item => item.key}>
                            {item => (
                              <button
                                type="button"
                                class={[styles.ListedRow, { [styles.ListedPicked]: picked()?.key === item().key && url().trim() === item().repo.cloneUrl }]}
                                disabled={running() !== null}
                                onClick={() => pickListed(item())}
                              >
                                <span class={[styles.ListedIcon, { [styles.ListedPrivate]: item().repo.private }]} ref={tooltip(() => (item().repo.private ? "Private" : "Public"))}>
                                  <Show when={item().repo.private} fallback={<Globe size={14} />}>
                                    <Lock size={14} />
                                  </Show>
                                </span>
                                <span class={styles.ListedName}>{item().repo.name}</span>
                                <Show when={item().repo.fork}>
                                  <span class={styles.ListedIcon} ref={tooltip(() => "A fork")}>
                                    <GitFork size={13} />
                                  </span>
                                </Show>
                                <Show when={usable().length > 1}>
                                  <span class={styles.ListedTag}>{item().account.login}</span>
                                </Show>
                              </button>
                            )}
                          </For>
                        </>
                      )}
                    </For>
                  </Match>
                </Switch>
              </div>
            </div>
          </Field>
        </Show>
        <Field label="Address" hint="An HTTPS or SSH address, like https://github.com/owner/repository.git">
          <Input value={url()} onValue={setUrl} placeholder="https://… or git@…" mono autofocus disabled={running() !== null} />
        </Field>
        <Show when={places().length > 1}>
          <Field label="On">
            <Select value={place()} items={places()} onChange={id => void pickPlace(id)} disabled={running() !== null} />
          </Field>
        </Show>
        <Field label="Into">
          <Input
            value={folder()}
            onValue={setFolder}
            placeholder={placing() ? "Logging in" : "Folder"}
            mono
            disabled={running() !== null || placing()}
            after={
              <Show
                when={!place()}
                fallback={
                  <Show when={placing()}>
                    <Spinner size={14} />
                  </Show>
                }
              >
                <Button icon size="sm" tooltip="Browse" disabled={running() !== null} onClick={() => void browse()}>
                  <FolderOpen size={14} />
                </Button>
              </Show>
            }
          />
        </Field>
        <Field label="Folder name" hint={into() ? <span class={styles.Path}>{shownFolder(into())}</span> : undefined}>
          <Input
            value={name()}
            onValue={value => {
              setNameTyped(true);
              setName(value);
            }}
            mono
            disabled={running() !== null}
          />
        </Field>
        <Show when={running()}>
          <div class={styles.Progress}>
            <span class={styles.ProgressText}>{progressText()}</span>
            <span class={styles.Track}>
              <span class={styles.Bar} style={{ width: `${percent()}%` }} />
            </span>
          </div>
        </Show>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default CloneModal;
