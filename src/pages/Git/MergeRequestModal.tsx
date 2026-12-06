import styles from "./GitForm.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import useChangeRequestState from "@core/states/changeRequestState";
import { forgeModule } from "@core/forges";
import { MergeMethod } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import SegmentedControl from "@core/components/SegmentedControl/SegmentedControl";
import Switch from "@core/components/Switch/Switch";
import { METHOD_NAMES } from "./RequestPane";

// Merging a change request on its forge, with the commit's title and message for the methods that make one.
function MergeRequestModal() {
  const requests = useChangeRequestState;
  const target = createMemo(() => requests.mergeFor());
  const state = createMemo(() => (target() ? requests.tab(target()!.tabId) : undefined));
  const detail = createMemo(() => state()?.detail ?? null);
  const words = createMemo(() => (state()?.info ? forgeModule(state()!.info!.kind) : null));
  const [method, setMethod] = createSignal<MergeMethod>("merge");
  const [title, setTitle] = createSignal("");
  const [message, setMessage] = createSignal("");
  const [deleteBranch, setDeleteBranch] = createSignal(true);
  const [saving, setSaving] = createSignal(false);
  const methods = createMemo(() => (detail()?.mergeMethods ?? []).map(value => ({ value, label: METHOD_NAMES[value] })));
  // A rebase makes no commit of its own, so it has no title or message.
  const writesCommit = createMemo(() => method() !== "rebase");
  // A head in a fork isn't this repository's to delete, and some repositories delete it themselves.
  const canDelete = createMemo(() => detail() !== null && !detail()!.headOwner && !detail()!.deleteBranchOnMerge);

  function defaults(chosen: MergeMethod) {
    const current = detail();
    if (!current) return;
    const prefix = words()?.numberPrefix ?? "#";
    if (chosen === "squash") {
      setTitle(`${current.title} (${prefix}${current.number})`);
      const subjects = state()?.files?.ahead.map(commit => `* ${commit.subject}`).reverse() ?? [];
      setMessage(subjects.join("\n"));
    } else {
      const from = current.headOwner ? `${current.headOwner}/${current.headBranch}` : current.headBranch;
      setTitle(`Merge ${words()?.changeWord ?? "change request"} ${prefix}${current.number} from ${from}`);
      setMessage(current.title);
    }
  }

  createEffect(target, opened => {
    if (!opened) return;
    setMethod(opened.method);
    setDeleteBranch(true);
    defaults(opened.method);
  });

  function pick(chosen: MergeMethod) {
    setMethod(chosen);
    defaults(chosen);
  }

  async function merge() {
    const opened = target();
    if (!opened || saving()) return;
    setSaving(true);
    const done = await requests.merge(opened.tabId, method(), writesCommit() ? title() : null, writesCommit() ? message() : null, canDelete() && deleteBranch());
    setSaving(false);
    if (done) requests.closeMerge();
  }

  return (
    <Modal
      show={target() !== null}
      onHide={requests.closeMerge}
      dismissible={!saving()}
      title={`Merge ${words()?.numberPrefix ?? "#"}${detail()?.number ?? ""}`}
      subtitle={detail() ? `${detail()!.headBranch} into ${detail()!.baseBranch}` : undefined}
      width={560}
      footer={
        <>
          <Button variant="subtle" onClick={requests.closeMerge} disabled={saving()}>Cancel</Button>
          <Button variant="primary" onClick={() => void merge()} disabled={saving() || (writesCommit() && !title().trim())}>{METHOD_NAMES[method()]}</Button>
        </>
      }
    >
      <form
        class={styles.Form}
        onSubmit={event => {
          event.preventDefault();
          void merge();
        }}
      >
        <Show when={methods().length > 1}>
          <SegmentedControl value={method()} options={methods()} onChange={pick} fill />
        </Show>
        <Show when={writesCommit()} fallback={<span class={styles.Note}>Each commit is put on top of {detail()?.baseBranch} as it is, with no merge commit.</span>}>
          <Field label="Commit title">
            <Input value={title()} onValue={setTitle} autofocus />
          </Field>
          <Field label="Message">
            <textarea class={styles.Message} rows={6} value={message()} spellcheck="true" onInput={event => setMessage(event.currentTarget.value)} />
          </Field>
        </Show>
        <Show when={canDelete()}>
          <Switch checked={deleteBranch()} onChange={setDeleteBranch} label={`Delete ${detail()?.headBranch} on the remote after`} />
        </Show>
        <span class={styles.Note}>Only what was looked at is merged. If someone pushed to the branch since, the forge refuses it.</span>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default MergeRequestModal;
