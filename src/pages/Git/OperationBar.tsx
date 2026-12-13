import styles from "./Git.module.scss";
import { Match, Show, Switch, createMemo } from "solid-js";
import { Cherry, GitBranch, GitMerge, Play, SkipForward, Undo2 } from "@core/icons";
import useGitState from "@core/states/gitState";
import { GitOperation } from "@core/types";
import { plural } from "@core/helpers";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";

function headline(going: GitOperation): string {
  const step = going.total > 0 ? `, ${Math.max(going.done, 1)} of ${going.total}` : "";
  switch (going.kind) {
    case "merge": return `Merging ${going.theirs} into ${going.ours}`;
    case "squash": return `Changes squashed from ${going.theirs}`;
    case "rebase": return `Rebasing ${going.branch ?? "HEAD"} onto ${going.ours}${step}`;
    case "cherryPick": return `Cherry-picking ${going.theirs}${step}`;
    case "revert": return `Reverting ${going.theirs}${step}`;
    case "patches": return "Patches are being applied from a terminal";
  }
}

// With conflicts it follows how many files are left to resolve.
function nextStep(going: GitOperation, conflicts: number): string {
  if (going.kind === "patches") return "Finish it there, or abort it here.";
  if (conflicts > 0) return going.kind === "merge" || going.kind === "squash" ? ", then commit." : ", then go on.";
  if (going.kind === "merge") return "No conflicts left. Commit to finish the merge.";
  if (going.kind === "squash") return "Commit them to finish.";
  if (going.editing) return `Stopped at ${going.theirs} so you can change it. Commit what you want, then go on.`;
  return "No conflicts left. Go on when you're ready.";
}

function OperationBar(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const going = createMemo(() => tab()?.status?.branch.operation ?? null);
  const conflicts = createMemo(() => tab()?.status?.conflicts ?? 0);
  const working = createMemo(() => {
    const busy = tab()?.busy;
    return busy?.kind === "operation" ? busy.label : null;
  });
  const busy = createMemo(() => Boolean(tab()?.busy));
  const goesOn = createMemo(() => {
    const kind = going()?.kind;
    return kind === "rebase" || kind === "cherryPick" || kind === "revert";
  });
  const icon = createMemo(() => going()?.kind);

  return (
    <Show when={going()}>
      {current => (
        <div class={styles.OperationBar}>
          <span class={styles.OperationIcon}>
            <Switch fallback={<GitMerge size={15} />}>
              <Match when={working()}><Spinner size={15} /></Match>
              <Match when={icon() === "cherryPick"}><Cherry size={15} /></Match>
              <Match when={icon() === "rebase"}><GitBranch size={15} /></Match>
              <Match when={icon() === "revert"}><Undo2 size={15} /></Match>
            </Switch>
          </span>
          <span class={styles.OperationText}>
            <span ref={fullTextTooltip(() => headline(current()))} class={styles.OperationTitle}>{working() ?? headline(current())}</span>
            <span class={styles.OperationNext}>
              <Show when={conflicts() > 0 && current().kind !== "patches"}>
                <button type="button" class={styles.OperationConflicts} ref={tooltip(() => "Go to the next conflict")} onClick={() => void git.nextConflict(props.tabId)}>
                  {plural(conflicts(), "file")} to resolve
                </button>
              </Show>
              {nextStep(current(), conflicts())}
            </span>
          </span>
          <Show when={goesOn()}>
            <Button size="sm" variant="primary" disabled={busy() || conflicts() > 0} tooltip={conflicts() > 0 ? "Resolve the conflicts first" : "Takes the checked files and goes on"} onClick={() => void git.continueOperation(props.tabId)}>
              <Play size={14} />
              Continue
            </Button>
            <Button size="sm" variant="subtle" disabled={busy()} tooltip="Leave this commit out and go on" onClick={() => void git.skipCommit(props.tabId)}>
              <SkipForward size={14} />
              Skip
            </Button>
          </Show>
          <Button size="sm" variant="subtle" disabled={busy()} onClick={() => void git.abortOperation(props.tabId)}>
            Abort
          </Button>
        </div>
      )}
    </Show>
  );
}

export default OperationBar;
