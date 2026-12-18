import styles from "./Git.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo } from "solid-js";
import { Archive, ArchiveRestore, Check, CircleAlert, LucideIcon, Download, Ellipsis, FolderGit, FolderPlus, Gauge, GitPullRequest, Info, Plus, RefreshCw, Workflow } from "@core/icons";
import { Dynamic } from "@solidjs/web";
import useGitState, { GitView, Inside } from "@core/states/gitState";
import { Speedups } from "@core/types";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import EmptyState from "@core/components/EmptyState/EmptyState";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import RepoPicker from "./RepoPicker";
import BranchPicker from "./BranchPicker";
import SyncButton from "./SyncButton";
import ChangesList from "./ChangesList";
import CommitBox from "./CommitBox";
import DiffPane from "./DiffPane";
import HistoryList from "./HistoryList";
import ReflogList from "./ReflogList";
import CompareList from "./CompareList";
import ComparePane from "./ComparePane";
import BlamePane from "./BlamePane";
import CommitPane from "./CommitPane";
import StashList from "./StashList";
import StashPane from "./StashPane";
import UndoButtons from "./UndoButtons";
import OperationBar from "./OperationBar";
import RequestList from "./RequestList";
import RequestPane from "./RequestPane";
import RunList from "./RunList";
import RunNav from "./RunNav";
import RunPane from "./RunPane";
import useChangeRequestState from "@core/states/changeRequestState";
import useRunState from "@core/states/runState";
import { MenuItem } from "@core/states/contextMenuState";
import { forgeModule } from "@core/forges";
import { openMenuBelow } from "./RepoPicker";

const WATCH_LIMIT_HINT = "This repository has more folders than Linux lets one user watch, so edits show when you come back to Fran or look for changes again. To raise the limit, run sudo sysctl fs.inotify.max_user_watches=524288 and open the repository again.";
const POLLED_HINT = "Windows isn't told when files in WSL change, so Fran looks again every 5 seconds while this tab shows, and when you come back to Fran.";

function seconds(millis: number): string {
  return `${(millis / 1000).toFixed(1)} s`;
}

function speedupText(offered: Speedups): string {
  const cache = !offered.untrackedCache;
  const monitor = offered.fileMonitor === false;
  if (cache && monitor) return "It can remember untracked folders and watch for changes itself, which makes this faster.";
  if (monitor) return "It can watch for changes itself, which makes this faster.";
  return "It can remember untracked folders, which makes this faster.";
}

function Git(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const repository = createMemo(() => git.repository(tab()?.repositoryId ?? null));
  const checkout = createMemo(() => tab()?.checkout ?? null);
  const missing = createMemo(() => Boolean(repository()) && !repository()?.path);
  const watchLimited = createMemo(() => Boolean(tab()?.watchLimited) && !tab()?.refreshError);
  const view = createMemo<GitView>(() => tab()?.view ?? "changes");
  const historyMode = createMemo(() => tab()?.historyMode ?? "commits");
  // Blame belongs to the view it was opened from.
  const blaming = createMemo(() => tab()?.blame?.view === view());
  // Two branches compared show the files that differ until a commit of theirs is picked.
  const comparingRange = createMemo(() => historyMode() === "compare" && tab()?.compare?.showing !== "commit");
  const openedInside = createMemo<Inside | null>(() => {
    const current = tab();
    return current?.inside && current.insideLabel && current.insideKind ? { path: current.inside, label: current.insideLabel, kind: current.insideKind } : null;
  });
  const requests = useChangeRequestState;
  // The change request view shows once the repository's forge can be read with an account.
  createEffect(() => (tab()?.checkout ? `${props.tabId}|${git.placeOf(props.tabId) ?? ""}` : null), key => {
    // It reads and writes both states, which an effect's callback can't do.
    if (key) queueMicrotask(() => void requests.ensure(props.tabId));
  });
  const requestsInfo = createMemo(() => requests.tab(props.tabId)?.info ?? null);
  const runsShown = createMemo(() => requestsInfo()?.capabilities.runs === true);
  const runPicked = createMemo(() => useRunState.tab(props.tabId)?.picked != null);
  // Signed out or a remote changed while the view showed: back to Changes, since the view is gone.
  createEffect(() => (view() === "requests" || view() === "runs") && requests.tab(props.tabId)?.infoLoaded === true && !requestsInfo(), gone => {
    if (gone) git.setView(props.tabId, "changes");
  });
  const views = createMemo(() => {
    const status = tab()?.status;
    const changed = status?.all ?? 0;
    return [
      { value: "changes" as GitView, label: "Changes", count: changed > 0 ? changed : undefined },
      { value: "history" as GitView, label: "History" },
    ];
  });
  // Views past the two tabs, listed under the narrow button at their end, since the row has no room for more tabs.
  const moreViews = createMemo(() => {
    const stashes = tab()?.status?.branch.stashes ?? 0;
    const views: { value: GitView, label: string, icon: LucideIcon, hint: string | undefined }[] = [
      { value: "stashes", label: "Stashes", icon: Archive, hint: stashes > 0 ? String(stashes) : undefined },
    ];
    const info = requestsInfo();
    if (info) {
      const list = requests.tab(props.tabId)?.list;
      const open = requests.tab(props.tabId)?.filter === "open" && list ? list.length : null;
      views.push({ value: "requests", label: forgeModule(info.kind).changesTitle, icon: GitPullRequest, hint: open ? `${open}${open >= 100 ? "+" : ""} open` : undefined });
      if (info.capabilities.runs) views.push({ value: "runs", label: forgeModule(info.kind).runsTitle, icon: Workflow, hint: undefined });
    }
    return views;
  });
  const moreShown = createMemo(() => moreViews().find(option => option.value === view()) ?? null);

  function openMore(event: MouseEvent) {
    const items: MenuItem[] = moreViews().map(option => ({
      label: option.label,
      icon: option.value === view() ? Check : option.icon,
      hint: option.hint,
      onSelect: () => git.setView(props.tabId, option.value),
    }));
    openMenuBelow(event.currentTarget as HTMLElement, items);
  }

  return (
    <div class={styles.Git}>
      <div class={styles.TopBar}>
        <RepoPicker tabId={props.tabId} />
        <Show when={checkout()}>
          <BranchPicker tabId={props.tabId} />
          <SyncButton tabId={props.tabId} />
        </Show>
        <div class={styles.Spacer} />
        <Show when={tab()?.refreshError}>
          {message => (
            <span class={styles.RefreshError}>
              <CircleAlert size={14} />
              <span ref={fullTextTooltip(message)} class={styles.RefreshErrorText}>{message()}</span>
            </span>
          )}
        </Show>
        <Show when={watchLimited()}>
          <span class={styles.WatchLimited} ref={tooltip(() => (tab()?.watchPolled ? POLLED_HINT : WATCH_LIMIT_HINT))}>
            <Info size={14} />
            {tab()?.watchPolled ? "Checked every 5 seconds" : "Updates when Fran is focused"}
          </span>
        </Show>
        <Show when={checkout()}>
          <UndoButtons tabId={props.tabId} />
          <Button icon size="sm" tooltip="Discarded work" onClick={() => git.openDiscarded(props.tabId)}>
            <ArchiveRestore size={15} />
          </Button>
          <Button icon size="sm" tooltip="Look for changes again" disabled={tab()?.refreshing} onClick={() => void git.refresh(props.tabId)}>
            <span class={[styles.RefreshIcon, { [styles.Spinning]: tab()?.refreshing ?? false }]}>
              <RefreshCw size={15} />
            </span>
          </Button>
        </Show>
      </div>

      <Show when={checkout()}>
        <OperationBar tabId={props.tabId} />
      </Show>

      <Show when={checkout() ? tab()?.speedups : null}>
        {offered => (
          <div class={styles.SpeedupBar}>
            <Gauge size={15} class={styles.SpeedupIcon} />
            <span class={styles.SpeedupText}>
              Git took {seconds(tab()?.status?.statusMillis ?? 0)} to list the changes. {speedupText(offered())}
            </span>
            <Button size="sm" variant="primary" disabled={tab()?.turningOnSpeedups} onClick={() => void git.turnOnSpeedups(props.tabId)}>
              <Show when={tab()?.turningOnSpeedups}>
                <Spinner size={13} />
              </Show>
              Turn on
            </Button>
            <Button size="sm" variant="subtle" onClick={() => void git.declineSpeedups(props.tabId, false)}>
              Not now
            </Button>
            <Button size="sm" variant="subtle" onClick={() => void git.declineSpeedups(props.tabId, true)}>
              Don't ask again
            </Button>
          </div>
        )}
      </Show>

      <Switch>
        <Match when={tab()?.opening}>
          <div class={styles.Center} />
        </Match>
        <Match when={missing()}>
          <div class={styles.Center}>
            <EmptyState
              icon={FolderGit}
              title={`${repository()?.name} isn't on this computer`}
              description="Add its folder again to use it here."
              actions={<Button variant="primary" onClick={() => void git.addRepository(props.tabId)}>Add a folder</Button>}
            />
          </div>
        </Match>
        <Match when={tab()?.openError}>
          {message => (
            <div class={styles.Center}>
              <EmptyState
                icon={CircleAlert}
                tone="danger"
                title="This repository couldn't be opened"
                description={message()}
                actions={
                  <Show when={tab()?.repositoryId}>
                    {id => (
                      <>
                        <Show when={tab()?.openUntrusted}>
                          <Button variant="primary" onClick={() => void git.trustFolder(props.tabId)}>Trust this folder</Button>
                        </Show>
                        <Button variant="subtle" onClick={() => void git.selectRepository(props.tabId, id(), openedInside())}>Try again</Button>
                      </>
                    )}
                  </Show>
                }
              />
            </div>
          )}
        </Match>
        <Match when={checkout()}>
          <div class={styles.Main}>
            <div class={styles.Side}>
              <div class={[styles.ViewTabs, styles.WithMore]} role="tablist">
                <For each={views()} keyed={option => option.value}>
                  {option => {
                    const selected = createMemo(() => view() === option().value);
                    return (
                      <button
                        type="button"
                        role="tab"
                        aria-selected={selected() ? "true" : "false"}
                        class={[styles.ViewTab, { [styles.Selected]: selected() }]}
                        onClick={() => git.setView(props.tabId, option().value)}
                      >
                        {option().label}
                        <Show when={option().count}>
                          {count => <span class={styles.ViewCount}>{count()}</span>}
                        </Show>
                      </button>
                    );
                  }}
                </For>
                <button
                  type="button"
                  role="tab"
                  aria-selected={moreShown() ? "true" : "false"}
                  class={[styles.ViewTab, styles.MoreTab, { [styles.Selected]: moreShown() !== null }]}
                  ref={tooltip(() => moreShown()?.label ?? "More views")}
                  onClick={openMore}
                >
                  <Show when={moreShown()} fallback={<Ellipsis size={15} />}>
                    {shown => <Dynamic component={shown().icon} size={15} />}
                  </Show>
                </button>
              </div>
              {/* Both stay mounted, so switching back finds the list and diff as they were. */}
              <div class={[styles.SideView, { [styles.Hidden]: view() !== "changes" }]}>
                <ChangesList tabId={props.tabId} />
                <CommitBox tabId={props.tabId} />
              </div>
              <div class={[styles.SideView, { [styles.Hidden]: view() !== "history" || historyMode() !== "commits" }]}>
                <HistoryList tabId={props.tabId} />
              </div>
              <Show when={historyMode() === "reflog" || tab()?.reflog !== null}>
                <div class={[styles.SideView, { [styles.Hidden]: view() !== "history" || historyMode() !== "reflog" }]}>
                  <ReflogList tabId={props.tabId} />
                </div>
              </Show>
              <Show when={tab()?.compare}>
                <div class={[styles.SideView, { [styles.Hidden]: view() !== "history" || historyMode() !== "compare" }]}>
                  <CompareList tabId={props.tabId} />
                </div>
              </Show>
              <div class={[styles.SideView, { [styles.Hidden]: view() !== "stashes" }]}>
                <StashList tabId={props.tabId} />
              </div>
              <Show when={requestsInfo()}>
                <div class={[styles.SideView, { [styles.Hidden]: view() !== "requests" }]}>
                  <RequestList tabId={props.tabId} />
                </div>
              </Show>
              <Show when={runsShown()}>
                {/* The list stays mounted under a picked run, so going back finds its filters and scroll. */}
                <div class={[styles.SideView, { [styles.Hidden]: view() !== "runs" || runPicked() }]}>
                  <RunList tabId={props.tabId} />
                </div>
                <div class={[styles.SideView, { [styles.Hidden]: view() !== "runs" || !runPicked() }]}>
                  <RunNav tabId={props.tabId} />
                </div>
              </Show>
            </div>
            {/* Blame covers whichever right side opened it, which stays as it was underneath. */}
            <div class={[styles.DiffPane, { [styles.Hidden]: view() !== "changes" || blaming() }]}>
              <DiffPane tabId={props.tabId} />
            </div>
            <div class={[styles.DiffPane, { [styles.Hidden]: view() !== "history" || comparingRange() || blaming() }]}>
              <CommitPane tabId={props.tabId} />
            </div>
            <Show when={tab()?.compare}>
              <div class={[styles.DiffPane, { [styles.Hidden]: view() !== "history" || !comparingRange() || blaming() }]}>
                <ComparePane tabId={props.tabId} of="compare" />
              </div>
            </Show>
            <div class={[styles.DiffPane, { [styles.Hidden]: view() !== "stashes" || blaming() }]}>
              <StashPane tabId={props.tabId} />
            </div>
            <Show when={requestsInfo()}>
              <div class={[styles.DiffPane, { [styles.Hidden]: view() !== "requests" || blaming() }]}>
                <RequestPane tabId={props.tabId} />
              </div>
            </Show>
            <Show when={runsShown()}>
              <div class={[styles.DiffPane, { [styles.Hidden]: view() !== "runs" || blaming() }]}>
                <RunPane tabId={props.tabId} />
              </div>
            </Show>
            <Show when={tab()?.blame}>
              {blame => (
                <div class={[styles.DiffPane, { [styles.Hidden]: !blaming() }]}>
                  <BlamePane tabId={props.tabId} blame={blame()} />
                </div>
              )}
            </Show>
          </div>
        </Match>
        <Match when={true}>
          <div class={styles.Center}>
            <EmptyState
              icon={FolderGit}
              title={git.repositories().length === 0 ? "No repositories yet" : "Pick a repository"}
              description="Add a repository's folder or a folder that holds several, clone one, or make a new one."
              actions={
                <>
                  <Button variant="primary" onClick={() => void git.addRepository(props.tabId)}>
                    <FolderPlus size={14} />
                    Add a folder
                  </Button>
                  <Button variant="subtle" onClick={() => git.openClone(props.tabId)}>
                    <Download size={14} />
                    Clone
                  </Button>
                  <Button variant="subtle" onClick={() => void git.createRepository(props.tabId)}>
                    <Plus size={14} />
                    New repository
                  </Button>
                </>
              }
            />
          </div>
        </Match>
      </Switch>
    </div>
  );
}

export default Git;
