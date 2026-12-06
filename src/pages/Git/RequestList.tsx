import styles from "./Requests.module.scss";
import gitStyles from "./Git.module.scss";
import { Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { CircleAlert, ExternalLink, GitBranch, MessageSquare, Plus, RefreshCw, Search } from "@core/icons";
import useGitState from "@core/states/gitState";
import useChangeRequestState from "@core/states/changeRequestState";
import useContextMenuState from "@core/states/contextMenuState";
import { forgeModule } from "@core/forges";
import { copyText } from "@core/helpers/clipboard";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { formatAgo } from "@core/helpers";
import { ChangeFilter } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Input from "@core/components/Input/Input";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import SegmentedControl from "@core/components/SegmentedControl/SegmentedControl";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import { ChecksMark, Labels, ReviewTag, StateIcon } from "./requestParts";

const ROW_HEIGHT = 58;
const TICK_MS = 30_000;

const FILTERS = [
  { value: "open" as ChangeFilter, label: "Open" },
  { value: "mine" as ChangeFilter, label: "Mine" },
  { value: "reviewRequested" as ChangeFilter, label: "To review" },
  { value: "closed" as ChangeFilter, label: "Closed" },
];

// The repository's change requests on its forge, newest change first.
function RequestList(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const git = useGitState;
  const state = createMemo(() => requests.tab(props.tabId));
  const info = createMemo(() => state()?.info ?? null);
  const words = createMemo(() => (info() ? forgeModule(info()!.kind) : null));
  const rows = createMemo(() => state()?.list ?? []);
  const count = createMemo(() => rows().length);
  const selectedIndex = createMemo(() => rows().findIndex(row => row.number === state()?.selected));
  const shown = createMemo(() => git.tab(props.tabId)?.view === "requests");
  const branchRequest = createMemo(() => requests.forBranch(props.tabId));
  // A pushed branch with none open can get one.
  const canCreate = createMemo(() => requests.upstreamOf(props.tabId) !== null && branchRequest() === null);
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  onCleanup(() => clearInterval(ticker));

  // Loaded the first time the view shows, then kept until asked again.
  createEffect(() => (shown() && info() && state()?.list === null && !state()?.listLoading ? props.tabId : null), tabId => {
    if (tabId) void requests.loadList(tabId);
  });

  function selectAt(index: number) {
    const row = rows()[index];
    if (row) void requests.select(props.tabId, row.number);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    selectAt(Math.max(0, Math.min(count() - 1, selectedIndex() + (event.key === "ArrowDown" ? 1 : -1))));
  }

  return (
    <div class={gitStyles.Changes}>
      <div class={gitStyles.Filter}>
        <Input
          value={state()?.text ?? ""}
          onValue={value => requests.setText(props.tabId, value)}
          placeholder={`Search ${words()?.changesTitle.toLowerCase() ?? ""}`}
          clearable
          bare
          before={<Search size={14} />}
          after={
            <Button icon size="sm" tooltip="Look again" disabled={state()?.listLoading} onClick={() => void requests.loadList(props.tabId)}>
              <span class={[gitStyles.RefreshIcon, { [gitStyles.Spinning]: state()?.listLoading ?? false }]}>
                <RefreshCw size={13} />
              </span>
            </Button>
          }
        />
      </div>
      <div class={styles.ListBar}>
        <SegmentedControl value={state()?.filter ?? "open"} options={FILTERS} onChange={filter => requests.setFilter(props.tabId, filter)} fill />
      </div>
      <Show when={canCreate()}>
        <button type="button" class={styles.CreateRow} onClick={() => requests.openCreate(props.tabId)}>
          <Plus size={14} />
          <span>New {words()?.changeWord} from {git.tab(props.tabId)?.status?.branch.name}</span>
        </button>
      </Show>
      <Switch>
        <Match when={state()?.listError && count() === 0 ? state()!.listError : null}>
          {message => (
            <div class={gitStyles.Center}>
              <span class={styles.ListProblem}>
                <CircleAlert size={15} />
                {message()}
              </span>
            </div>
          )}
        </Match>
        <Match when={state()?.list === null}>
          <div class={gitStyles.Center}>
            <Spinner size={16} />
          </div>
        </Match>
        <Match when={count() === 0}>
          <div class={gitStyles.Center}>
            <span class={gitStyles.Hint}>
              {state()?.text.trim() ? `No ${words()?.changesTitle.toLowerCase()} match` : `No ${words()?.changesTitle.toLowerCase()} here`}
            </span>
          </div>
        </Match>
        <Match when={true}>
          <VirtualList count={count()} rowHeight={ROW_HEIGHT} class={gitStyles.List} label={words()?.changesTitle ?? ""} floating onKeyDown={onKeyDown}>
            {index => {
              const row = createMemo(() => rows()[index()]);
              const title = createMemo(() => row()?.title ?? "");
              const meta = createMemo(() => {
                const current = row();
                if (!current) return "";
                const when = current.updatedAt ? ` · ${formatAgo(current.updatedAt, now())}` : "";
                return `${words()?.numberPrefix}${current.number} · ${current.author?.login ?? "someone"}${when}`;
              });
              return (
                <Show when={row()}>
                  {current => (
                    <div
                      class={[gitStyles.CommitRow, styles.RequestRow, { [gitStyles.Selected]: index() === selectedIndex() }]}
                      onMouseDown={() => selectAt(index())}
                      onContextMenu={event => {
                        selectAt(index());
                        useContextMenuState.openContextMenu(event, [
                          { label: "Check out", icon: GitBranch, onSelect: () => void requests.checkout(props.tabId, current().number) },
                          { label: `View on ${words()?.label}`, icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: current().webUrl }) },
                          { label: "Copy link", icon: ExternalLink, onSelect: () => void copyText(current().webUrl) },
                        ]);
                      }}
                    >
                      <StateIcon state={current().state} />
                      <span class={gitStyles.CommitText}>
                        <span ref={fullTextTooltip(title)} class={gitStyles.CommitSubject}>{title()}</span>
                        <span class={styles.RowMeta}>
                          <span class={styles.RowMetaText}>{meta()}</span>
                          <Show when={current().review}>{review => <ReviewTag review={review()} />}</Show>
                          <Labels labels={current().labels.slice(0, 2)} />
                        </span>
                      </span>
                      <span class={styles.RowEnd}>
                        <Show when={current().checks}>{checks => <ChecksMark checks={checks()} />}</Show>
                        <Show when={current().comments > 0}>
                          <span class={styles.Comments} ref={tooltip(() => `${current().comments} comments`)}>
                            <MessageSquare size={12} />
                            {current().comments}
                          </span>
                        </Show>
                      </span>
                    </div>
                  )}
                </Show>
              );
            }}
          </VirtualList>
        </Match>
      </Switch>
    </div>
  );
}

export default RequestList;
