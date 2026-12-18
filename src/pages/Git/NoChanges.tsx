import styles from "./Git.module.scss";
import { For, Show, createMemo, createSignal, onCleanup, snapshot } from "solid-js";
import { Dynamic, JSX } from "@solidjs/web";
import { Archive, ChevronRight, CircleCheck, Files, GitBranch, GitPullRequest } from "@core/icons";
import useGitState, { stashTitle } from "@core/states/gitState";
import useChangeRequestState from "@core/states/changeRequestState";
import { isDisabled } from "@core/states/contextMenuState";
import { forgeModule } from "@core/forges";
import { formatAgo, plural } from "@core/helpers";
import { BranchInfo } from "@core/types";
import Button from "@core/components/Button/Button";
import EmptyState from "@core/components/EmptyState/EmptyState";
import { tooltip } from "@core/components/Tooltip/Tooltip";
import { AuthorBadges } from "./AuthorBadge";
import { openInItems, viewOnlineItem } from "./repositoryMenu";
import { ChecksMark, StateIcon } from "./requestParts";

const BRANCHES_SHOWN = 3;
const TICK_MS = 30_000;

type Next = { text: string, action: { label: string, run: () => void } | null };

// Shown in place of a diff when nothing is changed or no file is picked, with what the branch could use next, and places to
// go from here, each only when there's something for it.
function NoChanges(props: { tabId: string, changed?: number }) {
  const git = useGitState;
  const changed = createMemo(() => props.changed ?? 0);
  const tab = createMemo(() => git.tab(props.tabId));
  const busy = createMemo(() => tab()?.syncing != null);
  const requests = useChangeRequestState;
  // A pushed branch with no open change request, which the forge can get one for. The default branch only has somewhere
  // to go from a fork.
  const newRequest = createMemo(() => {
    const info = requests.tab(props.tabId)?.info;
    const branch = tab()?.status?.branch;
    if (!info || changed() > 0 || !branch?.upstream || (branch.behind ?? 0) > 0 || (branch.ahead ?? 0) > 0) return null;
    const isDefault = tab()?.branches?.some(item => item.current && item.isDefault) ?? false;
    if (isDefault && requests.upstreamOf(props.tabId)?.remote === info.remote) return null;
    return requests.forBranch(props.tabId) === null ? `Open a ${forgeModule(info.kind).changeWord}` : null;
  });

  const next = createMemo<Next>(() => {
    const branch = tab()?.status?.branch;
    const remote = tab()?.remotes?.default ?? null;
    const name = branch?.name;
    if (!name) return { text: "You're not on a branch. Commits made here belong to no branch.", action: null };
    if (!remote) {
      if (!branch.commit) return { text: `Nothing is committed on ${name} yet.`, action: null };
      return { text: `Everything on ${name} is committed. This repository has no remote yet.`, action: { label: "Publish repository", run: () => git.openPublish(props.tabId) } };
    }
    if (!branch.upstream) return { text: `${name} isn't on ${remote} yet.`, action: { label: "Publish branch", run: () => void git.push(props.tabId) } };
    const followed = branch.upstream.split("/")[0];
    if ((branch.behind ?? 0) > 0) {
      return { text: `${branch.upstream} has ${plural(branch.behind ?? 0, "commit")} this branch doesn't.`, action: { label: `Pull ${followed}`, run: () => void git.pull(props.tabId) } };
    }
    if ((branch.ahead ?? 0) > 0) {
      return { text: `${plural(branch.ahead ?? 0, "commit")} on ${name} aren't on ${followed} yet.`, action: { label: `Push ${followed}`, run: () => void git.push(props.tabId) } };
    }
    return { text: `Everything on ${name} is committed and matches ${branch.upstream}.`, action: { label: `Fetch ${remote}`, run: () => void git.fetch(props.tabId) } };
  });

  const nextAction = createMemo(() => (changed() > 0 ? null : next().action));
  const icon = createMemo(() => (changed() > 0 ? Files : CircleCheck));
  const title = createMemo(() => (changed() > 0 ? "No file picked" : "No local changes"));
  const description = createMemo(() => (changed() > 0 ? `${plural(changed(), "changed file")}. Pick one to see its changes, or check what goes into the commit.` : next().text));
  const branchName = createMemo(() => tab()?.status?.branch.name ?? null);
  const blocked = createMemo(() => tab()?.busy != null);
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  onCleanup(() => clearInterval(ticker));

  const lastCommit = createMemo(() => {
    const head = tab()?.status?.branch.commit;
    return head ? tab()?.commits?.find(commit => commit.id === head) ?? null : null;
  });
  const request = createMemo(() => {
    const info = requests.tab(props.tabId)?.info;
    const found = info && requests.forBranch(props.tabId);
    return found ? { found, words: forgeModule(info.kind) } : null;
  });
  const stash = createMemo(() => (branchName() ? tab()?.stashes?.find(item => item.branch === branchName()) ?? null : null));
  const recentBranches = createMemo<BranchInfo[]>(() => {
    const tracked = tab()?.branches;
    // Read as plain data, like the branch picker, since tracking a long list is slow.
    if (!tracked || tab()?.status?.branch.operation) return [];
    return snapshot(tracked).filter(branch => !branch.remote && branch.name !== branchName()).sort((a, b) => b.committedAt - a.committedAt).slice(0, BRANCHES_SHOWN);
  });
  const openIn = createMemo(() => {
    const repositoryId = tab()?.repositoryId;
    if (!repositoryId) return [];
    const online = git.forgeOfTab(props.tabId);
    return [...openInItems(repositoryId, props.tabId), ...(online ? [viewOnlineItem(online)] : [])].filter(item => !isDisabled(item));
  });

  return (
    <div class={styles.NoChanges}>
      <div class={styles.NoChangesBody}>
        <EmptyState
          icon={icon()}
          title={title()}
          description={description()}
          actions={
            <>
              <Show when={newRequest()}>
                {label => (
                  <Button variant="primary" onClick={() => requests.openCreate(props.tabId)}>
                    <GitPullRequest size={15} />
                    {label()}
                  </Button>
                )}
              </Show>
              <Show when={nextAction()}>
                {action => <Button variant="subtle" disabled={busy()} onClick={() => action().run()}>{action().label}</Button>}
              </Show>
            </>
          }
        />
        <Show when={lastCommit() || request() || stash()}>
          <div class={styles.NextRows}>
            <Show when={lastCommit()}>
              {commit => (
                <NextRow
                  icon={<AuthorBadges commit={commit()} repository={git.placeOf(props.tabId)} />}
                  title={commit().subject}
                  meta={`Last commit · ${formatAgo(commit().authoredAt * 1000, now())}`}
                  tip="Show in History"
                  onClick={() => git.showCommit(props.tabId, commit())}
                />
              )}
            </Show>
            <Show when={request()}>
              {current => (
                <NextRow
                  icon={<span class={styles.StashIcon}><StateIcon state={current().found.state} /></span>}
                  title={current().found.title}
                  meta={`${current().words.numberPrefix}${current().found.number} · This branch's ${current().words.changeWord}`}
                  tip={`Show the ${current().words.changeWord}`}
                  onClick={() => void requests.showIn(props.tabId, current().found.number)}
                  note={<Show when={current().found.checks}>{checks => <ChecksMark checks={checks()} named />}</Show>}
                />
              )}
            </Show>
            <Show when={stash()}>
              {current => (
                <NextRow
                  icon={<span class={styles.StashIcon}><Archive size={16} /></span>}
                  title={stashTitle(current())}
                  meta={`Stashed here ${formatAgo(current().createdAt * 1000, now())} · ${plural(current().files, "file")}`}
                  tip="Show the stash"
                  onClick={() => {
                    git.setView(props.tabId, "stashes");
                    void git.selectStash(props.tabId, current().id);
                  }}
                  action={<Button size="sm" variant="subtle" disabled={blocked()} onClick={() => void git.applyStash(props.tabId, current(), true)}>Pop</Button>}
                />
              )}
            </Show>
          </div>
        </Show>
        <Show when={recentBranches().length > 0}>
          <div class={styles.NextTitle}>Switch to a recent branch</div>
          <div class={styles.NextRows}>
            <For each={recentBranches()} keyed={branch => branch.name}>
              {branch => (
                <NextRow
                  icon={<span class={styles.StashIcon}><GitBranch size={16} /></span>}
                  title={branch().name}
                  meta={`${formatAgo(branch().committedAt * 1000, now())} · ${branch().subject}`}
                  tip={`Switch to ${branch().name}`}
                  disabled={blocked()}
                  onClick={() => void git.switchBranch(props.tabId, branch().name, false)}
                />
              )}
            </For>
          </div>
        </Show>
        <Show when={openIn().length > 0}>
          <div class={styles.NextTitle}>Open this repository in</div>
          <div class={styles.OpenIn}>
            <For each={openIn()} keyed={item => item.label}>
              {item => (
                <Button variant="subtle" onClick={event => item().onSelect?.(event)}>
                  <Dynamic component={item().icon} size={16} />
                  <span>{item().program}</span>
                </Button>
              )}
            </For>
          </div>
        </Show>
      </div>
    </div>
  );
}

// `action` is a button of its own at the row's end, in place of the arrow.
function NextRow(props: { icon: JSX.Element, title: string, meta: string, tip: string, disabled?: boolean, onClick: () => void, note?: JSX.Element, action?: JSX.Element }) {
  return (
    <div class={styles.NextRow}>
      <button type="button" ref={tooltip(() => props.tip)} disabled={props.disabled} onClick={() => props.onClick()}>
        {props.icon}
        <span class={styles.CommitText}>
          <span class={styles.CommitSubject}>{props.title}</span>
          <span class={styles.CommitMeta}>{props.meta}</span>
        </span>
        {props.note}
        <Show when={!props.action}>
          <ChevronRight size={14} class={styles.NextArrow} />
        </Show>
      </button>
      {props.action}
    </div>
  );
}

export default NoChanges;
