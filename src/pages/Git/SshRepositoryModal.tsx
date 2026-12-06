import styles from "./GitForm.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import useGitState from "@core/states/gitState";
import useSshState from "@core/states/sshState";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import Spinner from "@core/components/Spinner/Spinner";

// A repository in a folder on a saved SSH host. Git runs there and Fran reads its files over SFTP.
function SshRepositoryModal() {
  const git = useGitState;
  const shown = createMemo(() => git.onHostFor() !== null);
  const [hostId, setHostId] = createSignal("");
  // The host Fran logged in to for this dialog, let go again when it's closed without adding.
  const [connected, setConnected] = createSignal<string | null>(null);
  const [connecting, setConnecting] = createSignal(false);
  const [folder, setFolder] = createSignal("");
  const [folderTyped, setFolderTyped] = createSignal(false);
  const [adding, setAdding] = createSignal(false);
  const hosts = createMemo<SelectItem<string>[]>(() => useSshState.file.hosts.map(host => ({ value: host.id, label: host.label || host.host, hint: host.host })));
  const ready = createMemo(() => connected() === hostId() && folder().trim().startsWith("/") && !adding());

  createEffect(shown, open => {
    if (!open) return;
    setHostId("");
    setConnected(null);
    setFolder("");
    setFolderTyped(false);
    setAdding(false);
  });

  async function pickHost(id: string) {
    setHostId(id);
    setConnecting(true);
    const home = await git.connectHost(id);
    setConnecting(false);
    if (hostId() !== id || home === null) return;
    setConnected(id);
    if (!folderTyped()) setFolder(home);
  }

  function close() {
    if (adding()) return;
    git.closeOnHost(connected());
  }

  async function add() {
    if (!ready()) return;
    setAdding(true);
    const added = await git.addOnHost(hostId(), folder());
    setAdding(false);
    if (added) setConnected(null);
  }

  return (
    <Modal
      show={shown()}
      onHide={close}
      dismissible={!adding()}
      title="Open on an SSH host"
      width={500}
      footer={
        <>
          <Button variant="subtle" onClick={close} disabled={adding()}>Cancel</Button>
          <Button variant="primary" onClick={() => void add()} disabled={!ready()}>
            <Show when={adding()}>
              <Spinner size={14} />
            </Show>
            Open
          </Button>
        </>
      }
    >
      <form
        class={styles.Form}
        onSubmit={event => {
          event.preventDefault();
          void add();
        }}
      >
        <Field label="SSH host" hint={hosts().length === 0 ? "Save the host on the SSH page first." : "It needs git 2.41 or newer."}>
          <Select value={hostId()} items={hosts()} onChange={id => void pickHost(id)} placeholder="Pick a saved host" disabled={adding()} />
        </Field>
        <Field label="Folder" hint="The repository's folder there, or an empty one to make a new repository in.">
          <Input
            value={folder()}
            onValue={value => {
              setFolderTyped(true);
              setFolder(value);
            }}
            placeholder={connecting() ? "Logging in" : "/home/you/project"}
            mono
            disabled={adding() || connected() !== hostId()}
            after={
              <Show when={connecting()}>
                <Spinner size={14} />
              </Show>
            }
          />
        </Field>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default SshRepositoryModal;
