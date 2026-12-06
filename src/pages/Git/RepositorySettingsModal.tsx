import styles from "./RepositorySettingsModal.module.scss";
import { For, Show, createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { Pencil, Plus, Trash2 } from "@core/icons";
import useGitState from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import useSshState from "@core/states/sshState";
import useVpnState from "@core/states/vpnState";
import useSettingsState, { AUTO_FETCH_MINUTES } from "@core/states/settingsState";
import usePromptState from "@core/states/promptState";
import useToastState from "@core/states/toastState";
import { everyLabel } from "@core/helpers/git/autoFetch";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { ConnectThrough, ForgeInfo, GitRemote, RepositorySettings } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field, { FieldRow, FieldSection } from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";

const DEFAULT = "";
const IGNORE_SAVE_MS = 400;

// What GitHub Desktop has under "Repository settings", plus what Fran keeps per repository.
function RepositorySettingsModal() {
  const git = useGitState;
  const forge = useForgeState;
  const { pushError } = useToastState;
  const id = createMemo(() => git.settingsFor());
  const repository = createMemo(() => git.repository(id()));
  const [settings, setSettings] = createSignal<RepositorySettings | null>(null);
  const [name, setName] = createSignal("");
  const [authorName, setAuthorName] = createSignal("");
  const [authorEmail, setAuthorEmail] = createSignal("");
  const [ignore, setIgnore] = createSignal("");
  const [newRemote, setNewRemote] = createSignal("");
  const [newUrl, setNewUrl] = createSignal("");
  const [adding, setAdding] = createSignal(false);
  let ignoreTimer: ReturnType<typeof setTimeout> | undefined;
  let ignorePending: { repository: string, text: string } | null = null;

  async function load(repositoryId: string) {
    try {
      const loaded = await safeInvoke("git_repository_settings", { repository: repositoryId });
      if (id() !== repositoryId) return;
      setSettings(loaded);
      return loaded;
    } catch (error) {
      pushError(error);
      git.closeSettings();
      return undefined;
    }
  }

  // A fresh dialog each time it opens.
  createEffect(() => id(), opened => {
    if (!opened) return;
    setSettings(null);
    setName(untrack(() => git.repository(opened)?.name ?? ""));
    setNewRemote("");
    setNewUrl("");
    void load(opened).then(loaded => {
      if (!loaded) return;
      setAuthorName(loaded.authorName ?? "");
      setAuthorEmail(loaded.authorEmail ?? "");
      setIgnore(loaded.ignore);
    });
  });

  async function saveIgnoreNow() {
    clearTimeout(ignoreTimer);
    const pending = ignorePending;
    ignorePending = null;
    if (!pending) return;
    try {
      await safeInvoke("git_save_ignore", pending);
    } catch (error) {
      pushError(error);
    }
  }

  function typeIgnore(text: string) {
    setIgnore(text);
    const repositoryId = id();
    if (!repositoryId) return;
    ignorePending = { repository: repositoryId, text };
    clearTimeout(ignoreTimer);
    ignoreTimer = setTimeout(() => void saveIgnoreNow(), IGNORE_SAVE_MS);
  }

  onCleanup(() => void saveIgnoreNow());

  function close() {
    void saveIgnoreNow();
    void saveName();
    void saveAuthor();
    git.closeSettings();
  }

  async function saveName() {
    const current = repository();
    const typed = name().trim();
    if (!current || !typed || typed === current.name) return;
    try {
      await safeInvoke("git_rename_repository", { id: current.id, name: typed });
      await git.loadRepositories();
    } catch (error) {
      pushError(error);
    }
  }

  async function saveAuthor() {
    const repositoryId = id();
    const loaded = settings();
    if (!repositoryId || !loaded) return;
    const typedName = authorName().trim();
    const typedEmail = authorEmail().trim();
    if (typedName === (loaded.authorName ?? "") && typedEmail === (loaded.authorEmail ?? "")) return;
    try {
      await safeInvoke("git_set_author", { repository: repositoryId, name: typedName || null, email: typedEmail || null });
      setSettings({ ...loaded, authorName: typedName || null, authorEmail: typedEmail || null });
    } catch (error) {
      pushError(error);
    }
  }

  // Runs a change to the remotes, then shows the new list here and in tabs on the repository.
  async function changeRemotes(change: (repositoryId: string) => Promise<void>): Promise<boolean> {
    const repositoryId = id();
    if (!repositoryId) return false;
    try {
      await change(repositoryId);
      return true;
    } catch (error) {
      pushError(error);
      return false;
    } finally {
      const loaded = await load(repositoryId);
      if (loaded) git.remotesChanged(repositoryId);
    }
  }

  async function addRemote() {
    const remote = newRemote().trim();
    const url = newUrl().trim();
    if (!remote || !url || adding()) return;
    setAdding(true);
    const added = await changeRemotes(repository => safeInvoke("git_add_remote", { repository, name: remote, url }));
    setAdding(false);
    if (added) {
      setNewRemote("");
      setNewUrl("");
    }
  }

  async function editUrl(remote: GitRemote) {
    const url = await usePromptState.askForText({ title: `Address of ${remote.name}`, label: "Address", initial: remote.url, confirmLabel: "Save" });
    if (!url?.trim() || url.trim() === remote.url) return;
    await changeRemotes(repository => safeInvoke("git_set_remote_url", { repository, name: remote.name, url: url.trim() }));
  }

  async function renameRemote(remote: GitRemote) {
    const to = await usePromptState.askForText({ title: `Rename ${remote.name}`, label: "Name", initial: remote.name, confirmLabel: "Rename" });
    if (!to?.trim() || to.trim() === remote.name) return;
    await changeRemotes(repository => safeInvoke("git_rename_remote", { repository, from: remote.name, to: to.trim() }));
  }

  async function removeRemote(remote: GitRemote) {
    const confirmed = await usePromptState.confirm({
      title: `Remove ${remote.name}?`,
      message: "Its remote branches go with it. Your own branches and commits stay, and branches that followed it follow nothing.",
      confirmLabel: "Remove",
      danger: true,
    });
    if (!confirmed) return;
    await changeRemotes(repository => safeInvoke("git_remove_remote", { repository, name: remote.name }));
  }

  const editorItems = createMemo<SelectItem<string>[]>(() => {
    const list = git.editors();
    const fallback = git.editorFor(null);
    return [
      { value: DEFAULT, label: fallback ? `Default (${fallback.name})` : "Default" },
      ...(list?.found ?? []).map(editor => ({ value: editor.id, label: editor.name })),
      ...(list?.custom ?? []).map(editor => ({ value: editor.id, label: editor.name })),
    ];
  });
  const editor = createMemo(() => {
    const repositoryId = id();
    return (repositoryId ? git.editors()?.repositories[repositoryId] : null) ?? DEFAULT;
  });

  const terminalItems = createMemo<SelectItem<string>[]>(() => {
    const list = git.terminals();
    const fallback = git.terminalFor(null);
    return [
      { value: DEFAULT, label: fallback ? `Default (${fallback.name})` : "Default" },
      ...(list?.found ?? []).map(terminal => ({ value: terminal.id, label: terminal.name })),
      ...(list?.custom ?? []).map(terminal => ({ value: terminal.id, label: terminal.name })),
    ];
  });
  const terminal = createMemo(() => {
    const repositoryId = id();
    return (repositoryId ? git.terminals()?.repositories[repositoryId] : null) ?? DEFAULT;
  });

  const fetchItems = createMemo<SelectItem<string>[]>(() => [
    { value: DEFAULT, label: `Default (${everyLabel(useSettingsState.settings.git.autoFetchMinutes).toLowerCase()})` },
    ...AUTO_FETCH_MINUTES.map(minutes => ({ value: String(minutes), label: everyLabel(minutes) })),
  ]);
  const autoFetch = createMemo(() => {
    const own = repository()?.autoFetchMinutes;
    return own === null || own === undefined ? DEFAULT : String(own);
  });

  const authorHint = createMemo(() => {
    const loaded = settings();
    const global = [loaded?.globalName, loaded?.globalEmail && `<${loaded.globalEmail}>`].filter(Boolean).join(" ");
    const fallback = forge.profiles().length > 0 ? "a profile for its group or server, else your git config" : "your git config";
    return global && forge.profiles().length === 0 ? `Empty uses ${fallback}: ${global}.` : `Empty uses ${fallback}.`;
  });

  const profileItems = createMemo<SelectItem<string>[]>(() => [
    { value: DEFAULT, label: "None, use the fields below" },
    ...forge.profiles().map(profile => ({ value: profile.id, label: `${profile.authorName} <${profile.email}>` })),
  ]);
  const profile = createMemo(() => repository()?.profile ?? DEFAULT);

  // Accounts for the host of the repository's forge, when there's more than one to pick from.
  const [forgeInfo, setForgeInfo] = createSignal<ForgeInfo | null>(null);
  createEffect(() => [id(), forge.accounts()] as const, ([opened]) => {
    setForgeInfo(null);
    if (opened) void forge.info(opened).then(found => id() === opened && setForgeInfo(found));
  });
  const hostAccounts = createMemo(() => forge.accounts().filter(account => account.host === forgeInfo()?.host));
  const accountItems = createMemo<SelectItem<string>[]>(() => [
    { value: DEFAULT, label: hostAccounts()[0] ? `Default (${forge.describe(hostAccounts()[0])})` : "Default" },
    ...hostAccounts().map(account => ({ value: account.id, label: forge.describe(account) })),
  ]);
  const account = createMemo(() => repository()?.account ?? DEFAULT);

  async function pickProfile(choice: string) {
    const repositoryId = id();
    if (!repositoryId) return;
    await forge.setRepositoryProfile(repositoryId, choice === DEFAULT ? null : choice);
    await git.loadRepositories();
  }

  const throughItems = createMemo<SelectItem<string>[]>(() => [
    { value: DEFAULT, label: "Directly" },
    ...useSshState.file.hosts.map(host => ({ value: `sshHost:${host.id}`, label: `SSH host ${host.label}` })),
    ...useVpnState.file.profiles.map(profile => ({ value: `vpn:${profile.id}`, label: `VPN ${profile.label}` })),
  ]);
  const through = createMemo(() => {
    const picked = repository()?.connectThrough;
    return picked ? `${picked.kind}:${picked.id}` : DEFAULT;
  });

  async function pickThrough(choice: string) {
    const repositoryId = id();
    if (!repositoryId) return;
    const [kind, ...rest] = choice.split(":");
    const picked: ConnectThrough | null = choice === DEFAULT ? null : { kind: kind as ConnectThrough["kind"], id: rest.join(":") };
    try {
      await safeInvoke("git_set_repository_connect_through", { id: repositoryId, through: picked });
      await git.loadRepositories();
    } catch (error) {
      pushError(error);
    }
  }

  async function pickAccount(choice: string) {
    const repositoryId = id();
    if (!repositoryId) return;
    await forge.setRepositoryAccount(repositoryId, choice === DEFAULT ? null : choice);
    await git.loadRepositories();
  }

  return (
    <Modal show={id() !== null} onHide={close} title="Repository settings" subtitle={repository()?.path ?? undefined} width={600} footer={<Button variant="primary" onClick={close}>Done</Button>}>
      <Show when={settings()} fallback={<div class={styles.Loading}><Spinner size={18} /></div>}>
        {loaded => (
          <div class={styles.Sections}>
            <section class={styles.General}>
              <Field label="Name" hint="Only in Fran. The folder keeps its name.">
                <Input
                  value={name()}
                  onValue={setName}
                  onBlur={() => void saveName()}
                  onKeyDown={event => {
                    if (event.key === "Enter") void saveName();
                  }}
                />
              </Field>
              <FieldRow>
                <Field label="Editor" grow>
                  <Select value={editor()} items={editorItems()} onChange={choice => void git.setRepositoryEditor(id()!, choice === DEFAULT ? null : choice)} />
                </Field>
                <Field label="Terminal" grow>
                  <Select value={terminal()} items={terminalItems()} onChange={choice => void git.setRepositoryTerminal(id()!, choice === DEFAULT ? null : choice)} />
                </Field>
              </FieldRow>
              <FieldRow>
                <Field label="Auto fetch" grow>
                  <Select value={autoFetch()} items={fetchItems()} onChange={choice => void git.setAutoFetch(id()!, choice === DEFAULT ? null : Number(choice))} />
                </Field>
                <Show when={hostAccounts().length > 1}>
                  <Field label="Account" grow>
                    <Select value={account()} items={accountItems()} onChange={choice => void pickAccount(choice)} />
                  </Field>
                </Show>
              </FieldRow>
              <Field label="Connect through" hint="For fetch, pull, push and clone. An ssh remote on a saved host's address logs in with that host either way.">
                <Select value={through()} items={throughItems()} onChange={choice => void pickThrough(choice)} />
              </Field>
            </section>

            <FieldSection title="Remotes" description="A password typed into an https address is left out. Git asks for it instead.">
              <Show when={loaded().remotes.length > 0} fallback={<span class={styles.Note}>No remotes. Add one to fetch from and push to.</span>}>
                <div class={styles.Remotes}>
                  <For each={loaded().remotes} keyed={remote => remote.name}>
                    {remote => (
                      <div class={styles.Remote}>
                        <span class={styles.RemoteName}>{remote().name}</span>
                        <span class={styles.RemoteUrl} ref={fullTextTooltip(() => remote().url)}>{remote().url}</span>
                        <Button icon size="sm" tooltip="Change the address" onClick={() => void editUrl(remote())}>
                          <Pencil size={13} />
                        </Button>
                        <Button size="sm" variant="subtle" onClick={() => void renameRemote(remote())}>Rename</Button>
                        <Button icon size="sm" tooltip="Remove" onClick={() => void removeRemote(remote())}>
                          <Trash2 size={13} />
                        </Button>
                      </div>
                    )}
                  </For>
                </div>
              </Show>
              <form
                class={styles.AddRemote}
                onSubmit={event => {
                  event.preventDefault();
                  void addRemote();
                }}
              >
                <Input value={newRemote()} onValue={setNewRemote} placeholder={loaded().remotes.length === 0 ? "origin" : "Name"} mono class={styles.AddName} />
                <Input value={newUrl()} onValue={setNewUrl} placeholder="https://… or git@…" mono class={styles.AddUrl} />
                <Button type="submit" variant="subtle" disabled={!newRemote().trim() || !newUrl().trim() || adding()}>
                  <Show when={adding()} fallback={<Plus size={14} />}>
                    <Spinner size={13} />
                  </Show>
                  Add
                </Button>
              </form>
            </FieldSection>

            <FieldSection title="Author for this repository" description={profile() === DEFAULT ? authorHint() : "Commits, merges and tags made in Fran use the profile. Git in a terminal still uses the repository's config."}>
              <Show when={forge.profiles().length > 0}>
                <Field label="Profile">
                  <Select value={profile()} items={profileItems()} onChange={choice => void pickProfile(choice)} />
                </Field>
              </Show>
              <Show when={profile() === DEFAULT}>
                <FieldRow>
                  <Field label="Name" grow>
                    <Input value={authorName()} onValue={setAuthorName} onBlur={() => void saveAuthor()} placeholder={loaded().globalName ?? ""} />
                  </Field>
                  <Field label="Email" grow>
                    <Input value={authorEmail()} onValue={setAuthorEmail} onBlur={() => void saveAuthor()} placeholder={loaded().globalEmail ?? ""} />
                  </Field>
                </FieldRow>
              </Show>
            </FieldSection>

            <FieldSection title="Ignored files" description="The .gitignore at the top of the repository, saved as you type.">
              <textarea
                class={styles.Ignore}
                value={ignore()}
                onInput={event => typeIgnore(event.currentTarget.value)}
                spellcheck={false}
                placeholder={"node_modules/\n*.log"}
              />
            </FieldSection>
          </div>
        )}
      </Show>
    </Modal>
  );
}

export default RepositorySettingsModal;
