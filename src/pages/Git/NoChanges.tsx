import styles from "./Git.module.scss";
import { Show, createMemo } from "solid-js";
import { CircleCheck } from "@core/icons";
import useGitState from "@core/states/gitState";
import useChangeRequestState from "@core/states/changeRequestState";
import { forgeModule } from "@core/forges";
import { plural } from "@core/helpers";
import Button from "@core/components/Button/Button";
import EmptyState from "@core/components/EmptyState/EmptyState";

type Next = { text: string, action: { label: string, run: () => void } | null };

// Shown in place of a diff when nothing is changed, with what the branch could use next.
function NoChanges(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const busy = createMemo(() => tab()?.syncing != null);
  const requests = useChangeRequestState;
  // A pushed branch with no open change request, which the forge can get one for.
  const newRequest = createMemo(() => {
    const info = requests.tab(props.tabId)?.info;
    const branch = tab()?.status?.branch;
    if (!info || !branch?.upstream || (branch.behind ?? 0) > 0 || (branch.ahead ?? 0) > 0) return null;
    return requests.forBranch(props.tabId) === null ? `New ${forgeModule(info.kind).changeWord}` : null;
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

  return (
    <div class={styles.Center}>
      <EmptyState
        icon={CircleCheck}
        title="No local changes"
        description={next().text}
        actions={
          <>
            <Show when={next().action}>
              {action => <Button variant="subtle" disabled={busy()} onClick={() => action().run()}>{action().label}</Button>}
            </Show>
            <Show when={newRequest()}>
              {label => <Button variant="primary" onClick={() => requests.openCreate(props.tabId)}>{label()}</Button>}
            </Show>
          </>
        }
      />
    </div>
  );
}

export default NoChanges;
