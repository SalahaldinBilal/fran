import styles from "./GitForm.module.scss";
import { Show, createEffect, createMemo, createSignal, untrack } from "solid-js";
import useGitState from "@core/states/gitState";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Switch from "@core/components/Switch/Switch";

// A tag on a commit from History. A message makes it annotated, and signing needs one.
function TagModal() {
  const git = useGitState;
  const target = createMemo(() => git.tagFor());
  const [name, setName] = createSignal("");
  const [message, setMessage] = createSignal("");
  const [sign, setSign] = createSignal(false);
  const [keptLocal, setKeptLocal] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const taken = createMemo(() => {
    const wanted = name().trim();
    const current = target();
    return wanted !== "" && current !== null && (git.tab(current.tabId)?.tags ?? []).some(tag => tag.name === wanted);
  });
  const ready = createMemo(() => name().trim() !== "" && !taken() && !saving() && (!sign() || message().trim() !== ""));

  // A fresh dialog each time, signing as the git config says.
  createEffect(target, current => {
    if (!current) return;
    setName("");
    setMessage("");
    setKeptLocal(false);
    setSign(untrack(() => git.tab(current.tabId)?.signTags ?? false));
  });

  async function create() {
    const current = target();
    if (!current || !ready()) return;
    setSaving(true);
    const made = await git.createTag(current.tabId, { name: name().trim(), commit: current.commit.id, message: message().trim() || null, sign: sign() }, keptLocal());
    setSaving(false);
    if (made) git.closeNewTag();
  }

  return (
    <Modal
      show={target() !== null}
      onHide={git.closeNewTag}
      dismissible={!saving()}
      title={`Tag ${target()?.commit.id.slice(0, 7) ?? ""}`}
      width={480}
      footer={
        <>
          <Button variant="subtle" onClick={git.closeNewTag} disabled={saving()}>Cancel</Button>
          <Button variant="primary" onClick={() => void create()} disabled={!ready()}>Create tag</Button>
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
        <div class={styles.Commit}>{target()?.commit.subject}</div>
        <Field label="Name" hint={taken() ? "There's a tag with this name already" : undefined}>
          <Input value={name()} onValue={setName} placeholder="v1.0.0" mono autofocus />
        </Field>
        <Field label="Message" hint="With a message it's an annotated tag, which keeps who made it and when.">
          <textarea class={styles.Message} rows={4} value={message()} spellcheck="true" onInput={event => setMessage(event.currentTarget.value)} />
        </Field>
        <Switch checked={sign()} onChange={setSign} label="Sign it with your key" />
        <Show when={sign() && !message().trim()}>
          <span class={styles.Note}>A signed tag needs a message.</span>
        </Show>
        <Switch checked={keptLocal()} onChange={setKeptLocal} label="Keep it on this computer" />
        <Show when={keptLocal()}>
          <span class={styles.Note}>Pushes leave it out. Its menu in the branch picker changes this.</span>
        </Show>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default TagModal;
