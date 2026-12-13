import styles from "./CloneModal.module.scss";
import { Show, createEffect, createMemo, createSignal, untrack } from "solid-js";
import useGitState from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import { errorMessage } from "@core/helpers/errors";
import { safeInvoke } from "@core/helpers/safeInvoke";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import Toggle from "@core/components/Switch/Switch";

// Makes the open repository on GitHub and pushes its branch there.
function PublishModal() {
  const git = useGitState;
  const forge = useForgeState;
  const tabId = createMemo(() => git.publishFor());
  const shown = createMemo(() => tabId() !== null);
  const place = createMemo(() => git.placeOf(tabId() ?? ""));
  // A submodule goes by its folder's name, anything else by the repository's.
  const suggestedName = createMemo(() => {
    const tab = git.tab(tabId() ?? "");
    return (tab?.insideKind === "submodule" ? tab.root?.split(/[\\/]/).pop() : git.repository(tab?.repositoryId ?? null)?.name) ?? "";
  });
  const usable = createMemo(() => forge.accounts().filter(account => !forge.signedOut(account.id)));
  const [accountId, setAccountId] = createSignal("");
  const [name, setName] = createSignal("");
  const [description, setDescription] = createSignal("");
  const [owner, setOwner] = createSignal("");
  const [owners, setOwners] = createSignal<string[]>([]);
  const [privateRepo, setPrivateRepo] = createSignal(true);
  const [problem, setProblem] = createSignal<string | null>(null);
  const running = createMemo(() => git.tab(tabId() ?? "")?.syncing ?? null);
  const account = createMemo(() => forge.account(accountId()));
  const accountItems = createMemo<SelectItem<string>[]>(() => usable().map(item => ({ value: item.id, label: forge.describe(item) })));
  const ownerItems = createMemo<SelectItem<string>[]>(() => [{ value: "", label: account()?.login ?? "You" }, ...owners().map(org => ({ value: org, label: org }))]);
  const ready = createMemo(() => accountId() !== "" && name().trim() !== "" && running() === null);
  const progressText = createMemo(() => {
    const progress = running()?.progress;
    return progress ? `${progress.phase} ${progress.percent}%` : "Making the repository";
  });

  createEffect(() => (shown() ? place() ?? "" : null), (id, before) => {
    if (id === null || (before !== null && before !== undefined)) return;
    setName(untrack(suggestedName));
    setDescription("");
    setOwner("");
    setPrivateRepo(true);
    setProblem(null);
    setAccountId(untrack(usable)[0]?.id ?? "");
  });

  createEffect(() => (shown() ? accountId() : ""), id => {
    setOwners([]);
    setOwner("");
    if (!id) return;
    let current = true;
    void safeInvoke("forge_owners", { accountId: id }).then(found => current && setOwners(found)).catch(() => undefined);
    return () => {
      current = false;
    };
  });

  async function start() {
    const id = tabId();
    if (!id || !ready()) return;
    setProblem(null);
    try {
      await git.publish(id, accountId(), { name: name().trim(), description: description().trim(), private: privateRepo(), owner: owner() || null });
    } catch (error) {
      setProblem(errorMessage(error));
    }
  }

  return (
    <Modal
      show={shown()}
      onHide={git.closePublish}
      dismissible={running() === null}
      title="Publish repository"
      width={520}
      footer={
        <>
          <Button variant="subtle" onClick={git.closePublish} disabled={running() !== null}>Cancel</Button>
          <Button variant="primary" onClick={() => void start()} disabled={!ready()}>Publish</Button>
        </>
      }
    >
      <Show
        when={usable().length > 0}
        fallback={
          <div class={styles.Form}>
            <p>Sign in to GitHub to publish this repository there.</p>
            <div>
              <Button variant="primary" onClick={() => void forge.signIn()}>Sign in to GitHub</Button>
            </div>
          </div>
        }
      >
        <form
          class={styles.Form}
          onSubmit={event => {
            event.preventDefault();
            void start();
          }}
        >
          <Show when={usable().length > 1}>
            <Field label="Account">
              <Select value={accountId()} items={accountItems()} onChange={setAccountId} disabled={running() !== null} />
            </Field>
          </Show>
          <Field label="Owner">
            <Select value={owner()} items={ownerItems()} onChange={setOwner} disabled={running() !== null} />
          </Field>
          <Field label="Name">
            <Input value={name()} onValue={setName} autofocus disabled={running() !== null} />
          </Field>
          <Field label="Description">
            <Input value={description()} onValue={setDescription} placeholder="Optional" disabled={running() !== null} />
          </Field>
          <Toggle checked={privateRepo()} onChange={setPrivateRepo} disabled={running() !== null} label="Private, only people you add can see it" />
          <Show when={running()}>
            <span class={styles.ProgressText}>{progressText()}</span>
          </Show>
          <Show when={problem()}>
            <span class={styles.Problem}>{problem()}</span>
          </Show>
          <button type="submit" hidden />
        </form>
      </Show>
    </Modal>
  );
}

export default PublishModal;
