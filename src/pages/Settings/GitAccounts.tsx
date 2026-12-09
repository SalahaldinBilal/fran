import styles from "./Settings.module.scss";
import { For, Show, createMemo, createSignal, onSettled } from "solid-js";
import { LogOut, Pencil, Plus, Trash2, Upload } from "@core/icons";
import useForgeState, { GITHUB_HOST } from "@core/states/forgeState";
import useGitState from "@core/states/gitState";
import useToastState from "@core/states/toastState";
import { ForgeAccount, KeyUse, SigningRule } from "@core/types";
import Button from "@core/components/Button/Button";
import Modal from "@core/components/Modal/Modal";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import useSshState from "@core/states/sshState";
import Spinner from "@core/components/Spinner/Spinner";
import { forgeModule } from "@core/forges";
import { SettingGroup } from "./SettingsLayout";

type Draft = { id: string | null, key: string, use: KeyUse, groups: string };

const USES: SelectItem<KeyUse>[] = [
  { value: "backup", label: "Backup: signs where the account has no key, or there's no account" },
  { value: "override", label: "Override: signs instead of the account's key" },
];

// GitHub sign-ins, who they commit as and the keys that sign. All sync with the "Git accounts" row on the Sync page.
function GitAccounts() {
  const forge = useForgeState;
  const git = useGitState;
  const [draft, setDraft] = createSignal<Draft | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [adding, setAdding] = createSignal<string | null>(null);
  const groups = createMemo(() => git.repositoryGroups().join(", "));
  const keyItems = createMemo<SelectItem<string>[]>(() => useSshState.file.keys.map(key => ({ value: key.id, label: `${key.label} (${key.algorithm})` })));
  const accountKeyItems = createMemo<SelectItem<string>[]>(() => [{ value: "", label: "Don't sign" }, ...keyItems()]);

  onSettled(() => {
    void forge.load();
    git.ensureLoaded();
  });

  function keyLabel(id: string | null | undefined): string {
    return useSshState.file.keys.find(key => key.id === id)?.label ?? "A key that isn't on this computer";
  }

  async function addToForge(account: ForgeAccount) {
    if (!account.signingKey) return;
    setAdding(account.id);
    try {
      await forge.addSigningKey(account.id, account.signingKey, keyLabel(account.signingKey));
    } finally {
      setAdding(null);
    }
  }

  function edit(rule: SigningRule | null) {
    setDraft(rule ? { ...rule, groups: rule.groups.join(", ") } : { id: null, key: keyItems()[0]?.value ?? "", use: "backup", groups: "" });
  }

  function change(patch: Partial<Draft>) {
    const current = draft();
    if (current) setDraft({ ...current, ...patch });
  }

  const ready = createMemo(() => Boolean(draft()?.key) && !saving());

  async function save() {
    const current = draft();
    if (!current || !ready()) return;
    setSaving(true);
    try {
      await forge.saveSigningKey({ ...current, groups: current.groups.split(",").map(part => part.trim()).filter(Boolean) });
      setDraft(null);
    } catch (error) {
      useToastState.pushError(error);
    } finally {
      setSaving(false);
    }
  }

  function ruleText(rule: SigningRule): string {
    const where = rule.groups.length > 0 ? `the ${rule.groups.join(", ")} ${rule.groups.length === 1 ? "group" : "groups"}` : "every repository";
    return `${rule.use === "override" ? "Override" : "Backup"} for ${where}`;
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
          fallback={<div class={styles.LogEmpty}>Signed in, Fran fetches, pulls and pushes over HTTPS without asking for a password, lists your repositories when you clone and commits as you.</div>}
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
                    <Show when={account().email}>
                      <span>Commits as {account().name ?? account().login} &lt;{account().email}&gt;</span>
                    </Show>
                  </span>
                  <div class={styles.AccountKey}>
                    <Select value={account().signingKey ?? ""} items={accountKeyItems()} onChange={choice => void forge.setAccountSigningKey(account().id, choice || null)} />
                  </div>
                  <Show when={account().signingKey}>
                    <Button
                      icon
                      size="sm"
                      disabled={adding() === account().id}
                      tooltip={`Add the key to ${forgeModule(account().kind).label}, so commits it signs show as verified`}
                      onClick={() => void addToForge(account())}
                    >
                      <Show when={adding() === account().id} fallback={<Upload size={13} />}>
                        <Spinner size={13} />
                      </Show>
                    </Button>
                  </Show>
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
        title="Signing keys"
        after={
          <div class={styles.FormActions}>
            <Button variant="ghost" disabled={keyItems().length === 0} tooltip={keyItems().length === 0 ? "Add a key on the SSH page first" : undefined} onClick={() => edit(null)}>
              <Plus size={13} />
              Add a key
            </Button>
          </div>
        }
      >
        <Show
          when={forge.signingKeys().length > 0}
          fallback={<div class={styles.LogEmpty}>Sign commits with a key of your own, as a backup where an account has none, or instead of the account's key for some groups.</div>}
        >
          <div class={styles.LogList}>
            <For each={forge.signingKeys()} keyed={rule => rule.id}>
              {rule => (
                <div class={styles.LogRow}>
                  <span class={styles.LogText}>
                    <strong>{keyLabel(rule().key)}</strong>
                    <span>{ruleText(rule())}</span>
                  </span>
                  <Button icon size="sm" tooltip="Edit" onClick={() => edit(rule())}>
                    <Pencil size={13} />
                  </Button>
                  <Button icon size="sm" tooltip="Delete" onClick={() => void forge.deleteSigningKey(rule().id)}>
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
        title={draft()?.id ? "Edit signing key" : "Add a signing key"}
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
          <Field label="Key" hint="A key from Fran's SSH keys. A key with a passphrase needs it saved, since a commit can't ask for it.">
            <Select value={draft()?.key ?? ""} items={keyItems()} onChange={key => change({ key })} />
          </Field>
          <Field label="Use">
            <Select value={draft()?.use ?? "backup"} items={USES} onChange={use => change({ use })} />
          </Field>
          <Field label="Groups" hint={groups() ? `Repository groups it's for, split by commas. Empty is every repository. Yours: ${groups()}.` : "Repository groups it's for, split by commas. Empty is every repository."}>
            <Input value={draft()?.groups ?? ""} onValue={value => change({ groups: value })} placeholder="Work" />
          </Field>
        </form>
      </Modal>
    </>
  );
}

export default GitAccounts;
