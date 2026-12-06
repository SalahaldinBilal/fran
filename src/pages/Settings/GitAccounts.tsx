import styles from "./Settings.module.scss";
import { For, Show, createMemo, createSignal, onSettled } from "solid-js";
import { LogOut, Pencil, Plus, Trash2 } from "@core/icons";
import useForgeState, { GITHUB_HOST } from "@core/states/forgeState";
import useGitState from "@core/states/gitState";
import useToastState from "@core/states/toastState";
import { ProfileDraft } from "@core/types";
import Button from "@core/components/Button/Button";
import Modal from "@core/components/Modal/Modal";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import useSshState from "@core/states/sshState";
import useContextMenuState from "@core/states/contextMenuState";
import Spinner from "@core/components/Spinner/Spinner";
import { forgeModule } from "@core/forges";
import { SettingGroup } from "./SettingsLayout";

// Text lists are typed as one line, split at commas.
function listOf(text: string): string[] {
  return text.split(",").map(part => part.trim()).filter(Boolean);
}

type Draft = Omit<ProfileDraft, "hosts" | "groups"> & { hosts: string, groups: string };

// GitHub sign-ins and author profiles. Both sync with the "Git accounts" row on the Sync page.
function GitAccounts() {
  const forge = useForgeState;
  const git = useGitState;
  const [draft, setDraft] = createSignal<Draft | null>(null);
  const [saving, setSaving] = createSignal(false);
  const groups = createMemo(() => git.repositoryGroups().join(", "));
  const keyItems = createMemo<SelectItem<string>[]>(() => [
    { value: "", label: "Don't sign" },
    ...useSshState.file.keys.map(key => ({ value: key.id, label: `${key.label} (${key.algorithm})` })),
  ]);

  const signingKey = createMemo(() => useSshState.file.keys.find(key => key.id === draft()?.signingKey) ?? null);
  const [addingKey, setAddingKey] = createSignal(false);
  const addKeyLabel = createMemo(() => {
    const only = forge.accounts().length === 1 ? forge.accounts()[0] : null;
    return only ? `Add to ${forgeModule(only.kind).label}` : "Add to an account";
  });

  async function addKeyWith(accountId: string) {
    const key = signingKey();
    if (!key) return;
    setAddingKey(true);
    try {
      await forge.addSigningKey(accountId, key.id, key.label);
    } finally {
      setAddingKey(false);
    }
  }

  function addKeyToForge(button: HTMLElement) {
    const accounts = forge.accounts();
    if (accounts.length === 1) {
      void addKeyWith(accounts[0].id);
      return;
    }
    const box = button.getBoundingClientRect();
    useContextMenuState.openMenuAt({ x: box.left, y: box.bottom }, accounts.map(account => ({
      label: `${forge.describe(account)} on ${forgeModule(account.kind).label}`,
      onSelect: () => void addKeyWith(account.id),
    })));
  }

  onSettled(() => {
    void forge.load();
    git.ensureLoaded();
  });

  function edit(id: string | null) {
    const profile = forge.profiles().find(item => item.id === id);
    setDraft(profile
      ? { ...profile, hosts: profile.hosts.join(", "), groups: profile.groups.join(", ") }
      : { id: null, authorName: "", email: "", hosts: "", groups: "" });
  }

  function change(patch: Partial<Draft>) {
    const current = draft();
    if (current) setDraft({ ...current, ...patch });
  }

  const ready = createMemo(() => {
    const current = draft();
    return current !== null && current.authorName.trim() !== "" && current.email.trim() !== "" && !saving();
  });

  async function save() {
    const current = draft();
    if (!current || !ready()) return;
    setSaving(true);
    try {
      await forge.saveProfile({ ...current, hosts: listOf(current.hosts), groups: listOf(current.groups) });
      setDraft(null);
    } catch (error) {
      useToastState.pushError(error);
    } finally {
      setSaving(false);
    }
  }

  function usedFor(hosts: string[], groups: string[]): string {
    const parts = [...groups.map(group => `the ${group} group`), ...hosts];
    return parts.length > 0 ? `For ${parts.join(", ")}` : "Only for repositories that pick it";
  }

  return (
    <>
      <SettingGroup
        title="Accounts"
        after={
          <div class={styles.FormActions}>
            <Button variant="ghost" onClick={() => void forge.signIn()}>
              <Plus size={13} />
              Sign in to GitHub
            </Button>
            <Show when={forge.view().deviceSignIn}>
              <Button variant="ghost" onClick={() => forge.openTokenSignIn(GITHUB_HOST)}>Use a token</Button>
            </Show>
            <Button variant="ghost" onClick={() => forge.openTokenSignIn("")}>GitHub Enterprise</Button>
          </div>
        }
      >
        <Show
          when={forge.accounts().length > 0}
          fallback={<div class={styles.LogEmpty}>Signed in, Fran fetches, pulls and pushes over HTTPS without asking for a password, and lists your repositories when you clone.</div>}
        >
          <div class={styles.LogList}>
            <For each={forge.accounts()} keyed={account => account.id}>
              {account => (
                <div class={styles.LogRow}>
                  <span class={styles.LogText}>
                    <strong>{account().name ?? account().login}</strong>
                    <span>
                      {account().login} on {account().host}
                      {forge.signedOut(account().id) ? ". Its token isn't on this computer, sign in again here." : ""}
                    </span>
                  </span>
                  <Show when={forge.signedOut(account().id)}>
                    <Button variant="subtle" size="sm" onClick={() => (account().host === GITHUB_HOST ? void forge.signIn() : forge.openTokenSignIn(account().host))}>Sign in</Button>
                  </Show>
                  <Button icon size="sm" tooltip="Sign out" onClick={() => void forge.removeAccount(account().id)}>
                    <LogOut size={13} />
                  </Button>
                </div>
              )}
            </For>
          </div>
        </Show>
      </SettingGroup>

      <SettingGroup
        title="Author profiles"
        after={
          <div class={styles.FormActions}>
            <Button variant="ghost" onClick={() => edit(null)}>
              <Plus size={13} />
              Add a profile
            </Button>
          </div>
        }
      >
        <Show
          when={forge.profiles().length > 0}
          fallback={<div class={styles.LogEmpty}>Commit as another name and email in some repositories, like a work address for the Work group. A repository's own author in its settings still comes first.</div>}
        >
          <div class={styles.LogList}>
            <For each={forge.profiles()} keyed={profile => profile.id}>
              {profile => (
                <div class={styles.LogRow}>
                  <span class={styles.LogText}>
                    <strong>{profile().authorName} &lt;{profile().email}&gt;</strong>
                    <span>{usedFor(profile().hosts, profile().groups)}</span>
                  </span>
                  <Button icon size="sm" tooltip="Edit" onClick={() => edit(profile().id)}>
                    <Pencil size={13} />
                  </Button>
                  <Button icon size="sm" tooltip="Delete" onClick={() => void forge.deleteProfile(profile().id)}>
                    <Trash2 size={13} />
                  </Button>
                </div>
              )}
            </For>
          </div>
        </Show>
      </SettingGroup>

      <Modal
        show={draft() !== null}
        onHide={() => setDraft(null)}
        title={draft()?.id ? "Edit profile" : "Add a profile"}
        width={520}
        footer={
          <>
            <Button variant="subtle" onClick={() => setDraft(null)}>Cancel</Button>
            <Button variant="primary" onClick={() => void save()} disabled={!ready()}>Save</Button>
          </>
        }
      >
        <form
          class={styles.EditorForm}
          onSubmit={event => {
            event.preventDefault();
            void save();
          }}
        >
          <Field label="Name">
            <Input value={draft()?.authorName ?? ""} onValue={authorName => change({ authorName })} placeholder="Your Name" autofocus />
          </Field>
          <Field label="Email">
            <Input value={draft()?.email ?? ""} onValue={email => change({ email })} placeholder="you@work.example" />
          </Field>
          <Field label="Groups" hint={groups() ? `Repository groups that use it, split by commas. Yours: ${groups()}.` : "Repository groups that use it, split by commas."}>
            <Input value={draft()?.groups ?? ""} onValue={value => change({ groups: value })} placeholder="Work" />
          </Field>
          <Field label="Servers" hint="Repositories whose remote is on one of these use it, unless their group has another. Split by commas.">
            <Input value={draft()?.hosts ?? ""} onValue={hosts => change({ hosts })} placeholder="github.example.com" mono />
          </Field>
          <Field label="Sign commits with" hint="A key from Fran's SSH keys. A key with a passphrase needs it saved, since a commit can't ask for it. The forge shows signed commits as verified once the key is added there.">
            <div class={styles.KeyRow}>
              <Select value={draft()?.signingKey ?? ""} items={keyItems()} onChange={choice => change({ signingKey: choice || null })} />
              <Show when={signingKey() && forge.accounts().length > 0}>
                <Button variant="subtle" disabled={addingKey()} onClick={event => addKeyToForge(event.currentTarget)}>
                  <Show when={addingKey()}>
                    <Spinner size={13} />
                  </Show>
                  {addKeyLabel()}
                </Button>
              </Show>
            </div>
          </Field>
        </form>
      </Modal>
    </>
  );
}

export default GitAccounts;
