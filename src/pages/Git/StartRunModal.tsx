import styles from "./GitForm.module.scss";
import { For, Match, Show, Switch as Branch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import useGitState from "@core/states/gitState";
import useRunState from "@core/states/runState";
import useChangeRequestState from "@core/states/changeRequestState";
import { forgeModule } from "@core/forges";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { WorkflowFile, WorkflowInput } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select from "@core/components/Select/Select";
import Switch from "@core/components/Switch/Switch";
import Spinner from "@core/components/Spinner/Spinner";

const READ_AFTER_MS = 400;

function InputField(props: { input: WorkflowInput, value: string, onValue: (value: string) => void, missing: boolean }) {
  const label = createMemo(() => `${props.input.name}${props.input.required ? " *" : ""}`);
  const hint = createMemo(() => props.input.description ?? undefined);
  const error = createMemo(() => (props.missing ? "Needs a value" : false));
  const choices = createMemo(() => props.input.options.map(option => ({ value: option, label: option })));
  return (
    <Branch>
      <Match when={props.input.kind === "boolean"}>
        <Switch checked={props.value === "true"} onChange={checked => props.onValue(String(checked))} label={props.input.description ?? props.input.name} />
      </Match>
      <Match when={props.input.kind === "choice"}>
        <Field label={label()} hint={hint()}>
          <Select value={props.value} items={choices()} onChange={props.onValue} />
        </Field>
      </Match>
      <Match when={true}>
        <Field label={label()} hint={hint()} error={error()}>
          <Input value={props.value} onValue={props.onValue} type={props.input.kind === "number" ? "number" : "text"} />
        </Field>
      </Match>
    </Branch>
  );
}

// Starts a workflow by hand on a branch, with a field for each of its inputs.
function StartRunModal() {
  const git = useGitState;
  const runs = useRunState;
  const tabId = createMemo(() => runs.startFor());
  const state = createMemo(() => (tabId() ? runs.tab(tabId()!) : undefined));
  const workflows = createMemo(() => state()?.workflows ?? []);
  const word = createMemo(() => {
    const info = tabId() ? useChangeRequestState.tab(tabId()!)?.info : null;
    return info ? forgeModule(info.kind).workflowWord : "workflow";
  });
  const wordTitle = createMemo(() => word()[0].toUpperCase() + word().slice(1));
  // Missing values are only pointed out after trying to start.
  const [tried, setTried] = createSignal(false);
  const [workflow, setWorkflow] = createSignal<number | null>(null);
  const [reference, setReference] = createSignal("");
  const [file, setFile] = createSignal<WorkflowFile | null>(null);
  const [fileError, setFileError] = createSignal<string | null>(null);
  const [reading, setReading] = createSignal(false);
  const [values, setValues] = createSignal<Record<string, string>>({});
  const [starting, setStarting] = createSignal(false);
  const picked = createMemo(() => workflows().find(item => item.id === workflow()) ?? null);
  const items = createMemo(() => workflows().map(item => ({ value: item.id as number | null, label: item.name })));
  const inputs = createMemo(() => file()?.inputs ?? []);
  const missing = createMemo(() => inputs().filter(input => input.required && !(values()[input.name] ?? "").trim()).map(input => input.name));
  const canStart = createMemo(() => Boolean(file()?.dispatch) && reference().trim() !== "" && !starting());
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));

  createEffect(tabId, opened => {
    if (!opened) return;
    const current = runs.tab(opened);
    setWorkflow(current?.filter.workflow ?? current?.workflows?.[0]?.id ?? null);
    setReference(git.tab(opened)?.status?.branch.name ?? "");
    setFile(null);
    setValues({});
    setTried(false);
  });

  // The inputs come from the file on the branch it will run on.
  createEffect(() => (tabId() && picked() ? `${picked()!.path}\n${reference().trim()}` : null), key => {
    clearTimeout(timer);
    if (!key) return;
    const [path, ref] = key.split("\n");
    const repository = state()?.repositoryId;
    if (!repository || !ref) return;
    timer = setTimeout(() => {
      setReading(true);
      safeInvoke("forge_workflow_file", { repository, path, reference: ref })
        .then(found => {
          setFile(found);
          setFileError(null);
          setValues(Object.fromEntries(found.inputs.map(input => [input.name, input.default ?? (input.kind === "boolean" ? "false" : input.options[0] ?? "")])));
        }, error => {
          setFile(null);
          setFileError(errorMessage(error));
        })
        .finally(() => setReading(false));
    }, READ_AFTER_MS);
  });

  async function start() {
    const opened = tabId();
    const chosen = workflow();
    if (!opened || chosen === null || !canStart()) return;
    setTried(true);
    if (missing().length > 0) return;
    setStarting(true);
    const done = await runs.start(opened, chosen, reference().trim(), values());
    setStarting(false);
    if (done) runs.closeStart();
  }

  return (
    <Modal
      show={tabId() !== null}
      onHide={runs.closeStart}
      dismissible={!starting()}
      title={`Run a ${word()}`}
      subtitle={picked()?.path}
      width={480}
      footer={
        <>
          <Button variant="subtle" onClick={runs.closeStart} disabled={starting()}>Cancel</Button>
          <Button variant="primary" onClick={() => void start()} disabled={!canStart()}>
            <Show when={starting()}><Spinner size={13} /></Show>
            Run {word()}
          </Button>
        </>
      }
    >
      <form
        class={styles.Form}
        onSubmit={event => {
          event.preventDefault();
          void start();
        }}
      >
        <Field label={wordTitle()}>
          <Select value={workflow()} items={items()} onChange={setWorkflow} />
        </Field>
        <Field label="Branch or tag">
          <Input value={reference()} onValue={setReference} />
        </Field>
        <Branch>
          <Match when={reading()}>
            <span class={styles.Note}>Reading its inputs</span>
          </Match>
          <Match when={fileError()}>
            {message => <span class={styles.Note}>{message()}</span>}
          </Match>
          <Match when={file() && !file()!.dispatch}>
            <span class={styles.Note}>This {word()} can't be started by hand on {reference()}. Its file needs workflow_dispatch under on.</span>
          </Match>
          <Match when={true}>
            <For each={inputs()}>
              {input => (
                <InputField
                  input={input}
                  value={values()[input.name] ?? ""}
                  onValue={value => setValues({ ...values(), [input.name]: value })}
                  missing={tried() && missing().includes(input.name)}
                />
              )}
            </For>
          </Match>
        </Branch>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default StartRunModal;
