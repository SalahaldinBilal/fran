import styles from "./Settings.module.scss";
import { For, Show, createMemo, createSignal, onSettled } from "solid-js";
import { Pencil, Plus, RefreshCw, Trash2 } from "@core/icons";
import useGitState from "@core/states/gitState";
import { CustomEditor } from "@core/types";
import Select, { SelectItem } from "@core/components/Select/Select";
import Button from "@core/components/Button/Button";
import Modal from "@core/components/Modal/Modal";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import FilePathInput from "@core/components/FilePathInput/FilePathInput";
import Spinner from "@core/components/Spinner/Spinner";
import { SettingGroup, SettingRow } from "./SettingsLayout";

const FIRST_FOUND = "";

type Draft = { id: string | null, name: string, program: string, arguments: string };

// Which editor "Open in" uses, and the ones added by hand. Kept on this computer only.
function GitEditors() {
  const git = useGitState;
  const [looking, setLooking] = createSignal(false);
  const [draft, setDraft] = createSignal<Draft | null>(null);
  const [saving, setSaving] = createSignal(false);

  async function lookAgain() {
    setLooking(true);
    await git.loadEditors();
    setLooking(false);
  }

  onSettled(() => {
    void lookAgain();
  });

  const list = createMemo(() => git.editors());
  const firstFound = createMemo(() => list()?.found[0]?.name ?? null);
  const items = createMemo<SelectItem<string>[]>(() => {
    const current = list();
    if (!current) return [];
    // Two finds of one editor are told apart by where they are.
    const names = current.found.map(editor => editor.name);
    return [
      { value: FIRST_FOUND, label: firstFound() ? `First one found (${firstFound()})` : "First one found" },
      ...current.found.map(editor => ({ value: editor.id, label: names.filter(name => name === editor.name).length > 1 ? `${editor.name} (${editor.program})` : editor.name })),
      ...current.custom.map(editor => ({ value: editor.id, label: editor.name })),
    ];
  });
  const chosen = createMemo(() => list()?.chosen ?? FIRST_FOUND);
  const foundNote = createMemo(() => {
    const current = list();
    if (!current) return "";
    if (current.found.length === 0) return "No editor was found on this computer. Add yours below.";
    return `Found: ${current.found.map(editor => editor.name).join(", ")}.`;
  });

  function edit(editor: CustomEditor | null) {
    setDraft(editor ? { ...editor } : { id: null, name: "", program: "", arguments: "{path}" });
  }

  function change(patch: Partial<Draft>) {
    const current = draft();
    if (current) setDraft({ ...current, ...patch });
  }

  const ready = createMemo(() => {
    const current = draft();
    return current !== null && current.name.trim() !== "" && current.program.trim() !== "" && !saving();
  });

  async function save() {
    const current = draft();
    if (!current || !ready()) return;
    setSaving(true);
    const saved = await git.saveCustomEditor(current);
    setSaving(false);
    if (saved) setDraft(null);
  }

  const dialogTitle = createMemo(() => (draft()?.id ? "Edit editor" : "Add an editor"));

  return (
    <>
      <SettingGroup title="Editor">
        <SettingRow name="Open files in" hint="A repository can pick its own in its settings. Kept on this computer only.">
          <Select value={chosen()} items={items()} onChange={id => void git.setEditor(id === FIRST_FOUND ? null : id)} />
        </SettingRow>
        <SettingRow name="Editors found" hint={foundNote()}>
          <Button variant="subtle" size="sm" onClick={() => void lookAgain()} disabled={looking()}>
            <Show when={looking()} fallback={<RefreshCw size={13} />}>
              <Spinner size={13} />
            </Show>
            Look again
          </Button>
        </SettingRow>
      </SettingGroup>

      <SettingGroup
        title="Your editors"
        after={
          <div class={styles.FormActions}>
            <Button variant="ghost" onClick={() => edit(null)}>
              <Plus size={13} />
              Add an editor
            </Button>
          </div>
        }
      >
        <Show when={(list()?.custom.length ?? 0) > 0} fallback={<div class={styles.LogEmpty}>For an editor Fran doesn't find, give its program and how it takes a file.</div>}>
          <div class={styles.LogList}>
            <For each={list()?.custom ?? []} keyed={editor => editor.id}>
              {editor => (
                <div class={styles.LogRow}>
                  <span class={styles.LogText}>
                    <strong>{editor().name}</strong>
                    <span>{editor().program} {editor().arguments}</span>
                  </span>
                  <Button icon size="sm" tooltip="Edit" onClick={() => edit(editor())}>
                    <Pencil size={13} />
                  </Button>
                  <Button icon size="sm" tooltip="Remove" onClick={() => void git.removeCustomEditor(editor().id)}>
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
        title={dialogTitle()}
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
            <Input value={draft()?.name ?? ""} onValue={name => change({ name })} placeholder="Neovim in a terminal" autofocus />
          </Field>
          <Field label="Program" hint="The full path of the program that opens files.">
            <FilePathInput value={draft()?.program ?? ""} onValue={program => change({ program })} dialogTitle="The editor's program" />
          </Field>
          <Field label="Arguments" hint="{path} is the file and {line} the line it opens at. Quotes keep spaces in one argument. Without {path} the file goes last.">
            <Input value={draft()?.arguments ?? ""} onValue={value => change({ arguments: value })} placeholder="--goto {path}:{line}" mono />
          </Field>
        </form>
      </Modal>
    </>
  );
}

export default GitEditors;
