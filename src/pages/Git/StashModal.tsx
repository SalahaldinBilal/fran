import styles from "./GitForm.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import useGitState from "@core/states/gitState";
import { plural } from "@core/helpers";
import { StashScope } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Switch from "@core/components/Switch/Switch";
import SegmentedControl, { SegmentedOption } from "@core/components/SegmentedControl/SegmentedControl";

type ScopeKind = StashScope["kind"];

// Stashes every change, the checked files, or the files picked in the list.
function StashModal() {
  const git = useGitState;
  const target = createMemo(() => git.stashFor());
  const status = createMemo(() => {
    const current = target();
    return current ? git.tab(current.tabId)?.status ?? null : null;
  });
  const [name, setName] = createSignal("");
  const [scope, setScope] = createSignal<ScopeKind>("everything");
  const [untracked, setUntracked] = createSignal(true);
  const [ignored, setIgnored] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const picked = createMemo(() => target()?.paths ?? []);
  const scopes = createMemo(() => {
    const options: SegmentedOption<ScopeKind>[] = [
      { value: "everything", label: "Every change", count: status()?.all ?? 0 },
      { value: "checked", label: "Checked", count: status()?.included ?? 0 },
    ];
    if (picked().length > 0) options.push({ value: "paths", label: "Picked", count: picked().length });
    return options;
  });
  const ready = createMemo(() => !saving() && (scope() !== "checked" || (status()?.included ?? 0) > 0));

  createEffect(target, current => {
    if (!current) return;
    setName("");
    setScope(current.paths.length > 0 ? "paths" : "everything");
    setUntracked(true);
    setIgnored(false);
  });

  async function create() {
    const current = target();
    if (!current || !ready()) return;
    const kind = scope();
    const chosen: StashScope = kind === "paths" ? { kind, paths: current.paths } : { kind };
    setSaving(true);
    const made = await git.createStash(current.tabId, { message: name().trim() || null, scope: chosen, untracked: untracked() || ignored(), ignored: ignored() });
    setSaving(false);
    if (made) git.closeNewStash();
  }

  return (
    <Modal
      show={target() !== null}
      onHide={git.closeNewStash}
      dismissible={!saving()}
      title="Stash changes"
      width={480}
      footer={
        <>
          <Button variant="subtle" onClick={git.closeNewStash} disabled={saving()}>Cancel</Button>
          <Button variant="primary" onClick={() => void create()} disabled={!ready()}>Stash</Button>
        </>
      }
    >
      <form
        class={styles.Form}
        onSubmit={event => {
          event.preventDefault();
          void create();
        }}
      >
        <Field label="Name" hint="Optional. Without one, git names it after the last commit.">
          <Input value={name()} onValue={setName} placeholder="Trying another parser" autofocus />
        </Field>
        <Field label="What to stash">
          <SegmentedControl value={scope()} options={scopes()} onChange={setScope} fill />
        </Field>
        <Show when={scope() === "checked" && (status()?.partly ?? 0) > 0}>
          <span class={styles.Note}>{plural(status()?.partly ?? 0, "file")} with only some lines checked go in whole.</span>
        </Show>
        <Switch checked={untracked() || ignored()} disabled={ignored()} onChange={setUntracked} label="New files git doesn't track yet" />
        <Switch checked={ignored()} onChange={setIgnored} label="Ignored files too" />
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default StashModal;
