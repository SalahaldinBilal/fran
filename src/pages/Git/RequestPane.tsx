import styles from "./Requests.module.scss";
import gitStyles from "./Git.module.scss";
import { For, Match, Show, Switch, createMemo } from "solid-js";
import {
  ChevronDown, CircleAlert, ClipboardCopy, Ellipsis, ExternalLink, FolderTree, GitBranch, GitMerge, GitPullRequestClosed, GitPullRequestDraft, Pencil, RefreshCw, RotateCcw, Tag, UserPlus, X, Zap,
} from "@core/icons";
import useGitState from "@core/states/gitState";
import useChangeRequestState, { RequestPane as PaneName } from "@core/states/changeRequestState";
import { MenuItem } from "@core/states/contextMenuState";
import { forgeModule } from "@core/forges";
import { copyText } from "@core/helpers/clipboard";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { ChangeRequestDetail, MergeMethod } from "@core/types";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import EmptyState from "@core/components/EmptyState/EmptyState";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import { openMenuBelow } from "./RepoPicker";
import { UserBadge } from "./AuthorBadge";
import { Labels, StatePill, reviewName } from "./requestParts";
import RequestConversation from "./RequestConversation";
import RequestCommits from "./RequestCommits";
import RequestFiles from "./RequestFiles";
import RequestChecks from "./RequestChecks";

export const METHOD_NAMES: Record<MergeMethod, string> = { merge: "Merge commit", squash: "Squash and merge", rebase: "Rebase and merge" };

// Why merging isn't possible now, or null when it is.
function blockedBecause(detail: ChangeRequestDetail): string | null {
  switch (detail.mergeable) {
    case "conflicts": return `It conflicts with ${detail.baseBranch}. Check it out and merge ${detail.baseBranch} into it first.`;
    case "behind": return `${detail.baseBranch} moved on and the rules want it up to date first.`;
    case "blocked": return "The rules want more reviews or passing checks first.";
    case "draft": return "It's a draft.";
    case "unknown": return "The forge is still working out whether it can be merged.";
    default: return detail.mergeMethods.length === 0 ? "The repository allows no way of merging." : null;
  }
}

function RequestPane(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const git = useGitState;
  const state = createMemo(() => requests.tab(props.tabId));
  const info = createMemo(() => state()?.info ?? null);
  const words = createMemo(() => (info() ? forgeModule(info()!.kind) : null));
  const detail = createMemo(() => state()?.detail ?? null);
  const busy = createMemo(() => state()?.busy ?? null);
  const open = createMemo(() => detail()?.state === "open" || detail()?.state === "draft");
  const checkedOut = createMemo(() => {
    const current = detail();
    return current !== null && git.tab(props.tabId)?.status?.branch.name === current.headBranch && !current.headOwner;
  });
  const blocked = createMemo(() => (detail() ? blockedBecause(detail()!) : null));
  const panes = createMemo(() => {
    const current = state();
    const files = current?.files;
    const checks = current?.checks;
    const failing = checks?.filter(check => check.status === "failed").length ?? 0;
    return [
      { value: "conversation" as PaneName, label: "Conversation", count: detail()?.comments || undefined },
      { value: "commits" as PaneName, label: "Commits", count: files ? files.aheadTotal : undefined },
      { value: "files" as PaneName, label: "Files", count: files ? files.files.length : undefined },
      { value: "checks" as PaneName, label: "Checks", count: failing > 0 ? failing : checks ? checks.length || undefined : undefined, failing: failing > 0 },
    ];
  });

  function moreItems(current: ChangeRequestDetail): MenuItem[] {
    const items: MenuItem[] = [
      { label: "New worktree from it", icon: FolderTree, onSelect: () => void requests.worktree(props.tabId, current.number) },
      { label: `View on ${words()?.label}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: current.webUrl }) },
      { label: "Copy link", icon: ClipboardCopy, onSelect: () => void copyText(current.webUrl) },
    ];
    if (current.canEdit) {
      items.push(
        { separator: true },
        { label: "Edit title", icon: Pencil, onSelect: () => void requests.editTitle(props.tabId) },
        { label: "Edit description", icon: Pencil, onSelect: () => void requests.editBody(props.tabId) },
        { label: "Labels", icon: Tag, children: labelItems(current) },
        { label: "Ask for a review", icon: UserPlus, onSelect: () => void requests.askReviewer(props.tabId) },
      );
      if (current.state === "open") items.push({ label: "Back to draft", icon: GitPullRequestDraft, onSelect: () => requests.setDraft(props.tabId, true) });
      if (current.state === "draft") items.push({ label: "Ready for review", icon: GitPullRequestDraft, onSelect: () => requests.setDraft(props.tabId, false) });
      if (open()) {
        if (current.mergeable === "behind" || current.mergeable === "blocked" || current.mergeable === "clean" || current.mergeable === "unstable") {
          items.push({ label: `Update from ${current.baseBranch}`, icon: RefreshCw, onSelect: () => requests.updateBranch(props.tabId) });
        }
        items.push({ separator: true }, { label: `Close ${words()?.changeWord}`, icon: GitPullRequestClosed, danger: true, onSelect: () => void requests.close(props.tabId) });
      } else if (current.state === "closed") {
        items.push({ separator: true }, { label: "Open again", icon: RotateCcw, onSelect: () => requests.reopen(props.tabId) });
      }
    }
    return items;
  }

  function labelItems(current: ChangeRequestDetail): MenuItem[] {
    const known = state()?.labels;
    if (!known) {
      void requests.loadLabels(props.tabId);
      return [{ label: "Loading labels", disabled: true }];
    }
    if (known.length === 0) return [{ label: "This repository has no labels", disabled: true }];
    return known.map(label => {
      const has = current.labels.some(item => item.name === label.name);
      return { label: label.name, hint: has ? "On" : undefined, onSelect: () => requests.toggleLabel(props.tabId, label.name) };
    });
  }

  function mergeMenu(current: ChangeRequestDetail): MenuItem[] {
    return current.mergeMethods.map(method => ({ label: METHOD_NAMES[method], onSelect: () => requests.openMerge(props.tabId, method) }));
  }

  function autoMergeMenu(current: ChangeRequestDetail): MenuItem[] {
    return current.mergeMethods.map(method => ({ label: `Auto merge with ${METHOD_NAMES[method].toLowerCase()}`, onSelect: () => requests.setAutoMerge(props.tabId, method) }));
  }

  return (
    <Show
      when={state()?.selected !== null && state()?.selected !== undefined}
      fallback={
        <div class={gitStyles.Center}>
          <span class={gitStyles.Hint}>Pick a {words()?.changeWord ?? "change"} to see it</span>
        </div>
      }
    >
      <Switch>
        <Match when={!detail() && state()?.detailError}>
          {message => (
            <div class={gitStyles.Center}>
              <EmptyState
                icon={CircleAlert}
                tone="danger"
                title={`This ${words()?.changeWord} couldn't be read`}
                description={message()}
                actions={<Button variant="subtle" onClick={() => void requests.loadDetail(props.tabId)}>Try again</Button>}
              />
            </div>
          )}
        </Match>
        <Match when={detail()}>
          {current => (
            <div class={gitStyles.Commit}>
              <div class={styles.Header}>
                <div class={styles.HeaderTop}>
                  <span ref={fullTextTooltip(() => current().title)} class={styles.Title}>
                    {current().title} <span class={styles.Number}>{words()?.numberPrefix}{current().number}</span>
                  </span>
                  <div class={styles.Actions}>
                    <Show when={busy()}>
                      {label => (
                        <span class={gitStyles.Busy}>
                          <Spinner size={13} />
                          {label()}
                        </span>
                      )}
                    </Show>
                    <Show when={open()}>
                      <Button size="sm" disabled={checkedOut() || busy() !== null} tooltip={checkedOut() ? "This branch is checked out" : undefined} onClick={() => void requests.checkout(props.tabId, current().number)}>
                        <GitBranch size={14} />
                        {checkedOut() ? "Checked out" : "Check out"}
                      </Button>
                      <Switch>
                        <Match when={current().state === "draft" && current().canEdit}>
                          <Button size="sm" variant="primary" disabled={busy() !== null} onClick={() => requests.setDraft(props.tabId, false)}>Ready for review</Button>
                        </Match>
                        <Match when={current().autoMerge}>
                          {method => (
                            <Button size="sm" disabled={busy() !== null} tooltip={`Merges with ${METHOD_NAMES[method()].toLowerCase()} once the rules are met`} onClick={() => requests.setAutoMerge(props.tabId, null)}>
                              <X size={14} />
                              Turn off auto merge
                            </Button>
                          )}
                        </Match>
                        <Match when={blocked() && current().autoMergeAllowed && current().mergeable !== "conflicts" && current().mergeable !== "draft"}>
                          <Button size="sm" variant="primary" disabled={busy() !== null} tooltip={blocked() ?? undefined} onClick={event => openMenuBelow(event.currentTarget as HTMLElement, autoMergeMenu(current()))}>
                            <Zap size={14} />
                            Merge when ready
                            <ChevronDown size={13} />
                          </Button>
                        </Match>
                        <Match when={true}>
                          <span class={styles.MergeTip} ref={tooltip(() => blocked() ?? "")}>
                            <Button size="sm" variant="primary" disabled={blocked() !== null || busy() !== null} onClick={event => openMenuBelow(event.currentTarget as HTMLElement, mergeMenu(current()))}>
                              <GitMerge size={14} />
                              Merge
                              <ChevronDown size={13} />
                            </Button>
                          </span>
                        </Match>
                      </Switch>
                    </Show>
                    <Button icon size="sm" tooltip="More" onClick={event => openMenuBelow(event.currentTarget as HTMLElement, moreItems(current()))}>
                      <Ellipsis size={14} />
                    </Button>
                  </div>
                </div>
                <div class={styles.HeaderMeta}>
                  <StatePill state={current().state} />
                  <Show when={current().author}>
                    {author => <UserBadge login={author().login} avatarUrl={author().avatarUrl} repository={state()?.repositoryId ?? null} size={18} />}
                  </Show>
                  <span class={styles.HeaderText}>
                    {current().author?.login ?? "Someone"} wants to merge {current().headOwner ? `${current().headOwner}:` : ""}
                    <span class={styles.Branch}>{current().headBranch}</span> into <span class={styles.Branch}>{current().baseBranch}</span>
                  </span>
                </div>
                <Show when={current().reviewers.length > 0 || current().labels.length > 0 || current().mergeable === "conflicts"}>
                  <div class={styles.HeaderStrip}>
                    <For each={current().reviewers}>
                      {reviewer => (
                        <span
                          class={[styles.Reviewer, reviewer.state ? styles[reviewer.state] : ""]}
                          ref={tooltip(() => (reviewer.state ? reviewName(reviewer.state) : "Review asked for"))}
                          onContextMenu={event => {
                            if (!reviewer.requested || !current().canEdit) return;
                            event.preventDefault();
                            openMenuBelow(event.currentTarget as HTMLElement, [{ label: `Take back the request to ${reviewer.name}`, icon: X, onSelect: () => requests.removeReviewer(props.tabId, reviewer.name) }]);
                          }}
                        >
                          <Show when={!reviewer.team}>
                            <UserBadge login={reviewer.name} avatarUrl={reviewer.avatarUrl} repository={state()?.repositoryId ?? null} size={16} />
                          </Show>
                          {reviewer.name}
                        </span>
                      )}
                    </For>
                    <Labels labels={current().labels} />
                    <Show when={current().mergeable === "conflicts" && open()}>
                      <span class={styles.ConflictNote}>
                        <CircleAlert size={13} />
                        Conflicts with {current().baseBranch}
                      </span>
                    </Show>
                  </div>
                </Show>
              </div>
              <div class={[gitStyles.ViewTabs, styles.PaneTabs]} role="tablist">
                <For each={panes()} keyed={pane => pane.value}>
                  {pane => {
                    const selected = createMemo(() => state()?.pane === pane().value);
                    return (
                      <button
                        type="button"
                        role="tab"
                        aria-selected={selected() ? "true" : "false"}
                        class={[gitStyles.ViewTab, { [gitStyles.Selected]: selected() }]}
                        onClick={() => requests.setPane(props.tabId, pane().value)}
                      >
                        {pane().label}
                        <Show when={pane().count}>
                          {count => <span class={[gitStyles.ViewCount, { [styles.Failing]: pane().failing ?? false }]}>{count()}</span>}
                        </Show>
                      </button>
                    );
                  }}
                </For>
              </div>
              <div class={styles.PaneBody}>
                <Switch>
                  <Match when={state()?.pane === "conversation"}>
                    <RequestConversation tabId={props.tabId} />
                  </Match>
                  <Match when={state()?.pane === "commits"}>
                    <RequestCommits tabId={props.tabId} />
                  </Match>
                  <Match when={state()?.pane === "files"}>
                    <RequestFiles tabId={props.tabId} />
                  </Match>
                  <Match when={state()?.pane === "checks"}>
                    <RequestChecks tabId={props.tabId} />
                  </Match>
                </Switch>
              </div>
            </div>
          )}
        </Match>
        <Match when={true}>
          <div class={gitStyles.Center}>
            <Spinner size={16} />
          </div>
        </Match>
      </Switch>
    </Show>
  );
}

export default RequestPane;
