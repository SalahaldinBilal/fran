import styles from "./Git.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { Box, FileQuestion, FolderGit, RefreshCw } from "@core/icons";
import useGitState from "@core/states/gitState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { plural } from "@core/helpers";
import { DiffSource, openDiffSource } from "@core/helpers/git/diffSource";
import { DiffMode, OpenedDiff, OpenedTextDiff, SubmoduleChanges } from "@core/types";
import DiffView, { firstDiffOptions } from "@core/components/DiffView/DiffView";
import Button from "@core/components/Button/Button";
import EmptyState from "@core/components/EmptyState/EmptyState";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";

const TAB_WIDTH = 4;
const TONES: Record<string, string> = { A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, C: styles.Renamed, T: styles.Modified, "!": styles.Conflict };

type Picked = { kind: "committed" | "uncommitted", path: string };
type Shown = { checkout: string, path: string, opened: OpenedDiff, source: DiffSource | null };

function short(id: string | null): string {
  return id ? id.slice(0, 7) : "nothing";
}

// What a submodule moved by: the commits between its old and new commit, the files they changed together, and work in
// its folder that isn't committed there, each opening its diff here from the submodule's own repository.
// `changes` is true in the one list, where it can be opened and updated.
function SubmoduleDiff(props: { tabId: string, path: string, old: string | null, new: string | null, mode: DiffMode, wrap: boolean, changes: boolean }) {
  const git = useGitState;
  const checkout = createMemo(() => git.tab(props.tabId)?.checkout ?? null);
  const [found, setFound] = createSignal<SubmoduleChanges | null>(null, { ownedWrite: true });
  const [failed, setFailed] = createSignal<string | null>(null, { ownedWrite: true });
  const [picked, setPicked] = createSignal<Picked | null>(null, { ownedWrite: true });
  const [shown, setShown] = createSignal<Shown | null>(null, { ownedWrite: true });
  let request = 0;

  function closeInner(changes: SubmoduleChanges | null) {
    if (changes?.inner) void safeInvoke("git_close", { checkout: changes.inner }).catch(() => undefined);
  }

  // In the one list, work inside the submodule shows up as edits.
  const edits = createMemo(() => (props.changes ? git.tab(props.tabId)?.edits ?? 0 : 0));

  createEffect(() => [checkout(), props.path, props.old, props.new, edits()] as const, ([parent, path, old, next]) => {
    if (!parent) return;
    const ask = ++request;
    void safeInvoke("git_submodule_changes", { checkout: parent, path, old, new: next })
      .then(changes => {
        if (ask !== request) {
          closeInner(changes);
          return;
        }
        closeInner(found());
        setFound(changes);
        setFailed(null);
        // The file picked stays picked while it's still listed.
        const before = picked();
        const kept = before && (before.kind === "committed" ? changes.files.some(file => file.path === before.path) : changes.uncommitted.some(file => file.path === before.path));
        const first = changes.files[0] ? { kind: "committed" as const, path: changes.files[0].path } : changes.uncommitted[0] ? { kind: "uncommitted" as const, path: changes.uncommitted[0].path } : null;
        setPicked(kept ? { ...before } : first);
      })
      .catch(error => {
        if (ask === request) setFailed(errorMessage(error));
      });
  });

  onCleanup(() => {
    closeShown(shown());
    closeInner(found());
  });

  function closeShown(current: Shown | null) {
    if (current?.opened.kind === "text") void safeInvoke("git_diff_close", { checkout: current.checkout, diff: current.opened.id }).catch(() => undefined);
  }

  let fileRequest = 0;
  createEffect(() => [found(), picked()] as const, ([changes, file]) => {
    const inner = changes?.inner;
    if (!inner || !file) {
      closeShown(untrack(shown));
      setShown(null);
      return;
    }
    const ask = ++fileRequest;
    const options = firstDiffOptions(untrack(() => props.mode), TAB_WIDTH);
    const opening = file.kind === "committed"
      ? safeInvoke("git_commit_diff_open", { checkout: inner, commit: changes.range, path: file.path, whitespace: "show", options })
      : safeInvoke("git_diff_open", { checkout: inner, path: file.path, section: "all", whitespace: "show", options });
    void opening.then(opened => {
      if (ask !== fileRequest) {
        closeShown({ checkout: inner, path: file.path, opened, source: null });
        return;
      }
      closeShown(shown());
      setShown({ checkout: inner, path: file.path, opened, source: opened.kind === "text" ? openDiffSource(inner, opened.id) : null });
    }).catch(error => git.reportError(props.tabId, error));
  });

  const summary = createMemo(() => {
    const changes = found();
    if (!changes) return "";
    if (!props.old) return `Added at ${short(props.new)}`;
    if (!props.new && !changes.setUp) return `Removed, it was at ${short(props.old)}`;
    if (changes.missing.length > 0) return `It doesn't have ${changes.missing.map(short).join(" and ")} yet. Fetch in it to see what moved.`;
    const count = changes.commits.length;
    if (count === 0) return changes.uncommitted.length > 0 ? "On the same commit, with work that isn't committed" : "On the same commit";
    const moved = changes.back ? `Went back ${plural(count, "commit")}` : `Moved ahead ${plural(count, "commit")}`;
    return `${moved}, ${short(props.old)} to ${short(changes.range.split("..")[1] ?? null)}${changes.onRemote || changes.back ? "" : ", not on its remote yet"}`;
  });

  // Only when the submodule sits on another commit, and never when that would strand commits that are only here.
  const canReset = createMemo(() => {
    const changes = found();
    if (!changes?.setUp || !props.old) return false;
    if (changes.missing.length > 0) return true;
    return changes.commits.length > 0 && (changes.back || changes.onRemote);
  });

  function open() {
    void git.openSubmodule(props.tabId, props.path);
  }

  function row(kind: Picked["kind"], path: () => string, change: () => string) {
    const selected = createMemo(() => picked()?.kind === kind && picked()?.path === path());
    return (
      <div class={[styles.FileRow, styles.SubmoduleRow, { [styles.Selected]: selected() }]} onMouseDown={() => setPicked({ kind, path: path() })}>
        <span class={[styles.Letter, TONES[change()] ?? ""]}>{change()}</span>
        <span ref={fullTextTooltip(path)} class={styles.Path}>{path()}</span>
      </div>
    );
  }

  return (
    <div class={styles.Commit}>
      <div class={styles.SubmoduleHeader}>
        <Box size={15} class={styles.SubmoduleIcon} />
        <span class={styles.SubmoduleSummary}>
          <Show when={found()} fallback={failed() ?? "Reading the submodule"}>{summary()}</Show>
        </span>
        <Show when={props.changes}>
          <Show when={found()?.setUp}>
            <Button size="sm" onClick={open}>
              <FolderGit size={14} />
              Open
            </Button>
          </Show>
          <Show when={found()?.setUp === false || canReset()}>
            <Button
              size="sm"
              tooltip={found()?.setUp === false ? undefined : `Puts ${props.path} back on ${short(props.old)}, the commit this repository has for it`}
              onClick={event => void (found()?.setUp === false ? git.updateSubmodules(props.tabId, [props.path]) : git.checkOutRecordedCommit(props.tabId, props.path, event))}
            >
              <RefreshCw size={14} />
              {found()?.setUp === false ? "Set up" : `Check out ${short(props.old)}`}
            </Button>
          </Show>
        </Show>
      </div>
      <Switch>
        <Match when={found()?.setUp === false}>
          <div class={styles.Center}>
            <EmptyState icon={Box} title={`${props.path} isn't set up`} description="Its repository isn't cloned into its folder yet, so what moved can't be read." />
          </div>
        </Match>
        <Match when={found()}>
          {changes => (
            <div class={styles.CommitBody}>
              <div class={[styles.CommitFiles, styles.SubmoduleList]}>
                <Show when={changes().commits.length > 0}>
                  <div class={styles.SubmoduleGroup}>{changes().back ? "Commits dropped" : "Commits"}</div>
                  <For each={changes().commits} keyed={commit => commit.id}>
                    {commit => (
                      <div class={styles.SubmoduleCommit}>
                        <span ref={fullTextTooltip(() => commit().subject)} class={styles.CommitSubject}>{commit().subject}</span>
                        <span class={styles.CommitMeta}>{commit().author} · <span class={styles.CommitId}>{short(commit().id)}</span></span>
                      </div>
                    )}
                  </For>
                </Show>
                <Show when={changes().files.length > 0}>
                  <div class={styles.SubmoduleGroup}>Files they changed</div>
                  <For each={changes().files} keyed={file => file.path}>
                    {file => row("committed", () => file().path, () => file().status)}
                  </For>
                </Show>
                <Show when={changes().uncommitted.length > 0}>
                  <div class={styles.SubmoduleGroup}>Not committed in it</div>
                  <For each={changes().uncommitted} keyed={file => file.path}>
                    {file => row("uncommitted", () => file().path, () => file().change)}
                  </For>
                </Show>
              </div>
              <div class={styles.CommitDiff}>
                <Switch>
                  <Match when={shown()?.opened.kind === "text" && shown()?.source ? shown() : null} keyed>
                    {text => <DiffView source={text.source!} opened={text.opened as OpenedTextDiff} path={text.path} mode={props.mode} wrap={props.wrap} tab={TAB_WIDTH} />}
                  </Match>
                  <Match when={shown()}>
                    <div class={styles.Center}>
                      <EmptyState icon={FileQuestion} title="No text to compare" description={shown()?.path} />
                    </div>
                  </Match>
                  <Match when={picked()}>
                    <div class={styles.Center}>
                      <Spinner size={16} />
                    </div>
                  </Match>
                  <Match when={true}>
                    <div class={styles.Center}>
                      <span class={styles.Hint}>No files changed</span>
                    </div>
                  </Match>
                </Switch>
              </div>
            </div>
          )}
        </Match>
      </Switch>
    </div>
  );
}

export default SubmoduleDiff;
