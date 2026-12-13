import styles from "./GitForm.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { FolderOpen } from "@core/icons";
import useGitState, { stashTitle } from "@core/states/gitState";
import useToastState from "@core/states/toastState";
import { IS_WINDOWS } from "@core/helpers/platform";
import { sshFolder } from "@core/helpers/git/sshFolder";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import SegmentedControl from "@core/components/SegmentedControl/SegmentedControl";

const SEPARATOR = IS_WINDOWS ? "\\" : "/";

type Mode = "new" | "existing";

const MODES = [
  { value: "new" as Mode, label: "New branch" },
  { value: "existing" as Mode, label: "Existing branch" },
];

// A new working folder of the repository on a branch of its own, or from a stash on a new branch.
function WorktreeModal() {
  const git = useGitState;
  const target = createMemo(() => git.worktreeFor());
  const tab = createMemo(() => {
    const current = target();
    return current ? git.tab(current.tabId) : undefined;
  });
  const [mode, setMode] = createSignal<Mode>("new");
  const [name, setName] = createSignal("");
  const [existing, setExisting] = createSignal("");
  const [typedFolder, setTypedFolder] = createSignal<string | null>(null);
  const [saving, setSaving] = createSignal(false);
  // Null while an existing branch is picked.
  const named = createMemo(() => {
    const current = target();
    return current && (mode() === "new" || current.stash) ? git.checkBranchName(current.tabId, name()) : null;
  });
  const branch = createMemo(() => named()?.value ?? existing());
  // Until it's typed in, the folder follows the branch: next to the repository, named after both.
  const folder = createMemo(() => typedFolder() ?? suggested(branch()));
  const branchItems = createMemo<SelectItem<string>[]>(() => (tab()?.branches ?? []).filter(item => !item.remote && !item.current).map(item => ({ value: item.name, label: item.name })));
  const ready = createMemo(() => !saving() && branch() !== "" && !named()?.problem && folder().trim() !== "");
  // The folder picker only knows this computer's folders.
  const onHost = createMemo(() => sshFolder(tab()?.root) !== null);

  function suggested(forBranch: string): string {
    const root = (tab()?.root ?? "").replace(/[\\/]+$/, "");
    const at = Math.max(root.lastIndexOf("/"), root.lastIndexOf("\\"));
    const parent = root.slice(0, at);
    const own = root.slice(at + 1);
    const tail = forBranch.replace(/[\\/:*?"<>|\s]+/g, "-");
    // A repository on an SSH host has its host's paths.
    const separator = sshFolder(root) ? "/" : SEPARATOR;
    return tail ? `${parent}${separator}${own}-${tail}` : "";
  }

  // A fresh dialog each time it opens, with a branch name from the stash when there's one.
  createEffect(() => {
    const current = target();
    if (!current) return null;
    return { name: current.stash ? `from-stash-${current.stash.id.slice(0, 7)}` : "", branch: current.branch };
  }, start => {
    if (start === null) return;
    setMode(start.branch ? "existing" : "new");
    setName(start.name);
    setExisting(start.branch ?? "");
    setTypedFolder(null);
  });

  async function browse() {
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: "Folder for the worktree" });
      if (typeof picked === "string") setTypedFolder(picked);
    } catch (error) {
      useToastState.pushError(error);
    }
  }

  async function create() {
    const current = target();
    if (!current || !ready()) return;
    setSaving(true);
    const start = current.stash
      ? { kind: "stash" as const, branch: branch(), stash: current.stash.id }
      : mode() === "new" ? { kind: "newBranch" as const, name: branch(), start: null } : { kind: "branch" as const, name: branch() };
    const made = await git.createWorktree(current.tabId, folder().trim(), start);
    setSaving(false);
    if (made) git.closeNewWorktree();
  }

  return (
    <Modal
      show={target() !== null}
      onHide={git.closeNewWorktree}
      dismissible={!saving()}
      title={target()?.stash ? "New worktree from a stash" : "New worktree"}
      width={520}
      footer={
        <>
          <Button variant="subtle" onClick={git.closeNewWorktree} disabled={saving()}>Cancel</Button>
          <Button variant="primary" onClick={() => void create()} disabled={!ready()}>Create</Button>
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
        <Show
          when={target()?.stash}
          fallback={<SegmentedControl value={mode()} options={MODES} onChange={setMode} fill />}
        >
          {stash => <span class={styles.Note}>On a new branch from the commit "{stashTitle(stash())}" was made on, with the stash applied there. The stash stays.</span>}
        </Show>
        <Show
          when={mode() === "new" || target()?.stash}
          fallback={
            <Field label="Branch" hint="A branch can be in one worktree at a time.">
              <Select value={existing()} items={branchItems()} onChange={setExisting} />
            </Field>
          }
        >
          <Field label="New branch" hint={named()?.note ?? (target()?.stash ? undefined : "Starts where this branch is now.")} error={!saving() && (named()?.problem ?? undefined)}>
            <Input value={name()} onValue={setName} placeholder="fix-login" mono autofocus />
          </Field>
        </Show>
        <Field label="Folder" hint="Missing or empty.">
          <Input
            value={folder()}
            onValue={setTypedFolder}
            mono
            after={
              <Show when={!onHost()}>
                <Button icon size="sm" tooltip="Browse" onClick={() => void browse()}>
                  <FolderOpen size={14} />
                </Button>
              </Show>
            }
          />
        </Field>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default WorktreeModal;
