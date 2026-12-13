import styles from "./Git.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import { GitCommit, ShieldAlert, UserPlus } from "@core/icons";
import useGitState from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import { BranchAccess } from "@core/types";
import { createMentions } from "./MentionSuggestions";
import CoAuthors from "./CoAuthors";
import { plural } from "@core/helpers";
import { IS_MAC } from "@core/helpers/platform";
import Button from "@core/components/Button/Button";
import Input from "@core/components/Input/Input";
import Toggle from "@core/components/Switch/Switch";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";

const SLOW_SECONDS = 2;

function CommitBox(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const status = createMemo(() => tab()?.status ?? null);
  const included = createMemo(() => status()?.included ?? 0);
  const all = createMemo(() => status()?.all ?? 0);
  const amend = createMemo(() => tab()?.amend ?? false);
  const suggested = createMemo(() => git.suggestedSummary(status(), tab()?.amend ?? false));
  const placeholder = createMemo(() => suggested()?.split("\n")[0] ?? "Summary");
  const merging = createMemo(() => {
    const kind = status()?.branch.operation?.kind;
    return kind === "merge" || kind === "squash";
  });

  // A file with only some lines checked counts as one.
  const label = createMemo(() => {
    if (amend()) return included() > 0 ? `Amend with ${plural(included(), "file")}` : "Amend last commit";
    if (merging()) return "Commit merge";
    return included() > 0 ? `Commit ${plural(included(), "file")}` : "Commit";
  });
  const blocked = createMemo(() => {
    if (!amend() && all() === 0) return "Nothing to commit";
    if (!amend() && included() === 0) return "Check at least one file";
    if (!amend() && !(tab()?.summary.trim()) && !suggested()) return "Write a summary first";
    return null;
  });
  const disabled = createMemo(() => blocked() !== null || Boolean(tab()?.busy));
  const committing = createMemo(() => {
    const busy = tab()?.busy;
    return busy?.kind === "commit" ? busy : null;
  });
  const [addingCoAuthors, setAddingCoAuthors] = createSignal(false);
  const namesCoAuthors = createMemo(() => addingCoAuthors() || (tab()?.coAuthors.length ?? 0) > 0);
  // After a commit the people on it are gone, and after a failed one they keep the field open.
  createEffect(() => committing() !== null, running => {
    if (!running) setAddingCoAuthors(false);
  });
  const started = createMemo(() => committing()?.since ?? null);
  const [seconds, setSeconds] = createSignal(0);
  createEffect(started, since => {
    setSeconds(0);
    if (since === null) return;
    const ticker = setInterval(() => setSeconds(Math.floor((Date.now() - since) / 1000)), 250);
    return () => clearInterval(ticker);
  });
  // A commit that takes this long is usually waiting for a hook.
  const slow = createMemo(() => committing() !== null && seconds() >= SLOW_SECONDS);
  const progress = createMemo(() => {
    const running = committing();
    return running && (slow() ? `${running.label}, ${seconds()} s` : running.label);
  });
  const printed = createMemo(() => (slow() ? committing()?.line ?? null : null));
  const branchName = createMemo(() => status()?.branch.name ?? "detached HEAD");
  const place = createMemo(() => git.placeOf(props.tabId));
  const mentions = createMentions(place);
  let summaryField: HTMLInputElement | undefined;

  // What the forge says about the branch, asked again when the branch or its repository changes.
  const [access, setAccess] = createSignal<BranchAccess | null>(null);
  // A string, so a status refresh that keeps the branch asks nothing.
  const accessKey = createMemo(() => {
    const repository = place();
    const branch = status()?.branch.name;
    return repository && branch ? `${useForgeState.accounts().map(account => account.id).join(",")}\n${repository}\n${branch}` : "";
  });
  createEffect(() => accessKey(), key => {
    setAccess(null);
    const [, repository, branch] = key.split("\n");
    if (!repository || !branch) return;
    let current = true;
    void useForgeState.branchAccess(repository, branch).then(found => current && setAccess(found));
    return () => {
      current = false;
    };
  });
  const branchNote = createMemo(() => {
    const found = access();
    if (!found || amend()) return null;
    if (!found.canPush) return found.parent ? "You can't push to this repository. Push offers to fork it." : "You can't push to this repository. Fork it from the repository menu to push your commits.";
    if (found.needsChangeRequest) return `${branchName()} only takes changes through pull requests. Commit to a new branch instead.`;
    if (found.protected) return `${branchName()} is protected. Pushing to it may be refused.`;
    return null;
  });

  function onKeyDown(event: KeyboardEvent) {
    if (mentions.onKeyDown(event)) return;
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter" && !disabled()) {
      event.preventDefault();
      void git.commit(props.tabId);
    }
  }

  return (
    <div class={styles.CommitBox} onKeyDown={onKeyDown}>
      <mentions.List />
      <Input
        value={tab()?.summary ?? ""}
        inputRef={element => {
          summaryField = element;
        }}
        onValue={summary => {
          git.setDraft(props.tabId, { summary });
          if (summaryField) mentions.look(summaryField, text => git.setDraft(props.tabId, { summary: text }));
        }}
        onBlur={mentions.close}
        placeholder={placeholder()}
        readOnly={committing() !== null}
        spellcheck
      />
      <textarea
        class={styles.Description}
        value={tab()?.description ?? ""}
        placeholder="Description"
        readonly={committing() !== null}
        spellcheck="true"
        onInput={event => {
          git.setDraft(props.tabId, { description: event.currentTarget.value });
          mentions.look(event.currentTarget, text => git.setDraft(props.tabId, { description: text }));
        }}
        onBlur={mentions.close}
      />
      <Show when={namesCoAuthors()}>
        <CoAuthors tabId={props.tabId} disabled={committing() !== null} onClose={() => setAddingCoAuthors(false)} />
      </Show>
      <Show when={branchNote()}>
        <span class={styles.BranchNote}>
          <ShieldAlert size={14} />
          {branchNote()}
        </span>
      </Show>
      <div class={styles.AmendRow}>
        <Toggle checked={amend()} disabled={committing() !== null} onChange={on => void git.setAmend(props.tabId, on)} />
        <span>Amend last commit</span>
        <Show when={!namesCoAuthors()}>
          <Button icon size="sm" class={styles.AddCoAuthors} tooltip="Add co-authors" disabled={committing() !== null} onClick={() => setAddingCoAuthors(true)}>
            <UserPlus size={15} />
          </Button>
        </Show>
      </div>
      <Show when={printed()}>
        <span ref={fullTextTooltip(printed)} class={styles.CommitPrinted}>{printed()}</span>
      </Show>
      <Button
        variant="primary"
        disabled={disabled()}
        style={{ opacity: committing() ? 1 : undefined, "font-variant-numeric": "tabular-nums" }}
        tooltip={blocked() ?? `To ${branchName()}, ${IS_MAC ? "Cmd" : "Ctrl"}+Enter`}
        onClick={() => void git.commit(props.tabId)}
      >
        <Show when={committing()} fallback={<GitCommit size={15} />}>
          <Spinner size={15} />
        </Show>
        {progress() ?? label()}
      </Button>
    </div>
  );
}

export default CommitBox;
