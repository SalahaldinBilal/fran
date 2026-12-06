import styles from "./GitForm.module.scss";
import requestStyles from "./Requests.module.scss";
import { For, Show, createEffect, createMemo, createSignal, untrack } from "solid-js";
import useGitState from "@core/states/gitState";
import useChangeRequestState from "@core/states/changeRequestState";
import { forgeModule } from "@core/forges";
import { ForgeLabel } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Select, { SelectItem } from "@core/components/Select/Select";
import Switch from "@core/components/Switch/Switch";
import { LabelChip } from "./requestParts";

const DEFAULT_BASES = ["main", "master", "develop", "trunk"];

// A branch name read as words, like "fix-login-page" as "Fix login page".
function titleFromBranch(branch: string): string {
  const words = branch.split("/").pop()?.replace(/[-_]+/g, " ").trim() ?? "";
  return words ? words[0].toUpperCase() + words.slice(1) : "";
}

function CreateRequestModal() {
  const git = useGitState;
  const requests = useChangeRequestState;
  const tabId = createMemo(() => requests.createFor());
  const info = createMemo(() => (tabId() ? requests.tab(tabId()!)?.info ?? null : null));
  const words = createMemo(() => (info() ? forgeModule(info()!.kind) : null));
  const tab = createMemo(() => (tabId() ? git.tab(tabId()!) : undefined));
  const upstream = createMemo(() => (tabId() ? requests.upstreamOf(tabId()!) : null));
  const [title, setTitle] = createSignal("");
  const [body, setBody] = createSignal("");
  const [base, setBase] = createSignal("");
  const [draft, setDraft] = createSignal(false);
  const [reviewers, setReviewers] = createSignal("");
  const [labels, setLabels] = createSignal<ForgeLabel[]>([]);
  const [chosen, setChosen] = createSignal<string[]>([]);
  const [saving, setSaving] = createSignal(false);
  // The base's branches on the remote the change requests are on.
  const bases = createMemo<SelectItem<string>[]>(() => {
    const remote = info()?.remote;
    if (!remote) return [];
    return (tab()?.branches ?? [])
      .filter(branch => branch.remote && branch.name.startsWith(`${remote}/`) && !branch.name.endsWith("/HEAD"))
      .map(branch => branch.name.slice(remote.length + 1))
      .filter(name => name !== upstream()?.branch)
      .map(name => ({ value: name, label: name }));
  });
  const ready = createMemo(() => !saving() && title().trim() !== "" && base() !== "" && upstream() !== null);

  createEffect(tabId, opened => {
    if (!opened) return;
    const branch = git.tab(opened)?.status?.branch;
    const ahead = branch?.ahead ?? 0;
    const latest = git.tab(opened)?.commits?.[0]?.subject;
    setTitle(ahead === 1 && latest ? latest : titleFromBranch(branch?.name ?? ""));
    setBody("");
    setDraft(false);
    setReviewers("");
    setChosen([]);
    setBase("");
    void git.loadBranches(opened);
    void requests.template(opened).then(text => {
      if (requests.createFor() === opened && text && !body()) setBody(text);
    });
    void requests.loadLabels(opened).then(found => {
      if (requests.createFor() === opened) setLabels(found);
    });
  });

  // The usual default branch once the remote's branches are known.
  createEffect(bases, list => {
    if (untrack(base) || list.length === 0) return;
    setBase(DEFAULT_BASES.find(name => list.some(item => item.value === name)) ?? list[0].value);
  });

  function toggle(name: string) {
    setChosen(current => (current.includes(name) ? current.filter(item => item !== name) : [...current, name]));
  }

  async function create() {
    const opened = tabId();
    const head = upstream();
    if (!opened || !head || !ready()) return;
    setSaving(true);
    const made = await requests.create(opened, {
      title: title().trim(),
      body: body(),
      base: base(),
      remote: head.remote,
      branch: head.branch,
      draft: draft(),
      reviewers: reviewers().split(/[\s,]+/).map(name => name.trim().replace(/^@/, "")).filter(Boolean),
      labels: chosen(),
    });
    setSaving(false);
    if (made) requests.closeCreate();
  }

  return (
    <Modal
      show={tabId() !== null}
      onHide={requests.closeCreate}
      dismissible={!saving()}
      title={`New ${words()?.changeWord ?? "change request"}`}
      subtitle={upstream() ? `From ${upstream()!.remote}/${upstream()!.branch}` : undefined}
      width={620}
      footer={
        <>
          <Button variant="subtle" onClick={requests.closeCreate} disabled={saving()}>Cancel</Button>
          <Button variant="primary" onClick={() => void create()} disabled={!ready()}>{draft() ? "Open as draft" : "Open"}</Button>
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
        <Field label="Into">
          <Select value={base()} items={bases()} onChange={setBase} />
        </Field>
        <Field label="Title">
          <Input value={title()} onValue={setTitle} autofocus />
        </Field>
        <Field label="Description" hint="Markdown works here.">
          <textarea class={[styles.Message, requestStyles.TallMessage]} rows={10} value={body()} spellcheck="true" onInput={event => setBody(event.currentTarget.value)} />
        </Field>
        <Field label="Reviewers" hint="Logins, or organization/team, split by commas.">
          <Input value={reviewers()} onValue={setReviewers} placeholder="octocat, my-org/core" />
        </Field>
        <Show when={labels().length > 0}>
          <Field label="Labels">
            <div class={requestStyles.LabelPicker}>
              <For each={labels()}>
                {label => (
                  <button type="button" class={[requestStyles.LabelOption, { [requestStyles.Chosen]: chosen().includes(label.name) }]} onClick={() => toggle(label.name)}>
                    <LabelChip label={label} />
                  </button>
                )}
              </For>
            </div>
          </Field>
        </Show>
        <Switch checked={draft()} onChange={setDraft} label="Open it as a draft" />
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

export default CreateRequestModal;
