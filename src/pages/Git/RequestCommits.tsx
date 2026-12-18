import styles from "./Requests.module.scss";
import gitStyles from "./Git.module.scss";
import { Match, Show, Switch, createMemo } from "solid-js";
import { CircleAlert, ClipboardCopy, History } from "@core/icons";
import useChangeRequestState from "@core/states/changeRequestState";
import useGitState from "@core/states/gitState";
import useContextMenuState from "@core/states/contextMenuState";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo, plural } from "@core/helpers";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { AuthorBadges, AuthorNames } from "./AuthorBadge";

const ROW_HEIGHT = 48;

// Loading or failing to read the change request's commits, shared with Files.
export function FilesState(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const state = createMemo(() => requests.tab(props.tabId));
  return (
    <div class={gitStyles.Center}>
      <Switch>
        <Match when={state()?.filesError}>
          {message => (
            <span class={styles.ListProblem}>
              <CircleAlert size={15} />
              {message()}
              <Button size="sm" variant="subtle" onClick={() => void requests.loadFiles(props.tabId)}>Try again</Button>
            </span>
          )}
        </Match>
        <Match when={true}>
          <span class={gitStyles.Busy}>
            <Spinner size={14} />
            {state()?.filesLoading ?? "Reading"}
          </span>
        </Match>
      </Switch>
    </div>
  );
}

// The commits the head has that the base hasn't, newest first.
function RequestCommits(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const git = useGitState;
  const state = createMemo(() => requests.tab(props.tabId));
  const files = createMemo(() => state()?.files ?? null);
  const commits = createMemo(() => files()?.ahead ?? []);
  const repository = createMemo(() => state()?.repositoryId ?? null);

  return (
    <Show when={files()} fallback={<FilesState tabId={props.tabId} />}>
      {shown => (
        <div class={gitStyles.Changes}>
          <Show when={shown().aheadTotal > shown().ahead.length}>
            <div class={gitStyles.RenameNote}>
              <span>The newest {shown().ahead.length} of {plural(shown().aheadTotal, "commit")}</span>
            </div>
          </Show>
          <Show when={commits().length > 0} fallback={<div class={gitStyles.Center}><span class={gitStyles.Hint}>No commits</span></div>}>
            <VirtualList count={commits().length} rowHeight={ROW_HEIGHT} class={gitStyles.List} label="Commits">
              {index => {
                const commit = createMemo(() => commits()[index()]);
                const subject = createMemo(() => commit()?.subject ?? "");
                return (
                  <Show when={commit()}>
                    {current => (
                      <div
                        class={gitStyles.CommitRow}
                        onDblClick={() => git.showCommit(props.tabId, current())}
                        onContextMenu={event => useContextMenuState.openContextMenu(event, [
                          { label: "Show in History", icon: History, onSelect: () => git.showCommit(props.tabId, current()) },
                          { label: "Copy commit id", icon: ClipboardCopy, onSelect: () => void copyText(current().id) },
                        ])}
                      >
                        <AuthorBadges commit={current()} repository={repository()} size={26} />
                        <span class={gitStyles.CommitText}>
                          <span ref={fullTextTooltip(subject)} class={gitStyles.CommitSubject}>{subject()}</span>
                          <span class={gitStyles.CommitMeta}><AuthorNames commit={current()} /> · {formatAgo(current().authoredAt * 1000)}</span>
                        </span>
                        <span class={styles.CommitId}>{current().id.slice(0, 7)}</span>
                      </div>
                    )}
                  </Show>
                );
              }}
            </VirtualList>
          </Show>
        </div>
      )}
    </Show>
  );
}

export default RequestCommits;
