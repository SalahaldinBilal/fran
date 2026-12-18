import styles from "./Git.module.scss";
import { Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { ClipboardCopy, ShieldAlert, ShieldCheck } from "@core/icons";
import { SignatureCheck } from "@core/types";
import useGitState from "@core/states/gitState";
import useContextMenuState from "@core/states/contextMenuState";
import { copyText } from "@core/helpers/clipboard";
import { formatDateTime } from "@core/helpers/dates";
import { fileMenuItems } from "./fileMenu";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import DiffPane from "./DiffPane";
import { AuthorBadges, AuthorNames } from "./AuthorBadge";

const ROW_HEIGHT = 28;
const RENAMES_NOTE_AFTER_MS = 300;

function signatureTip(found: SignatureCheck): string {
  switch (found.kind) {
    case "good":
      return found.key ? `Signed with your key ${found.key}` : `Signed with a key Fran doesn't have (${found.fingerprint})`;
    case "bad":
      return "The signature doesn't match this commit";
    case "gpg":
      return "Signed with GPG. Fran doesn't check GPG signatures";
    case "other":
      return "Signed in a way Fran doesn't check";
  }
}

const TONES: Record<string, string> ={ A: styles.Added, M: styles.Modified, D: styles.Deleted, R: styles.Renamed, C: styles.Renamed, T: styles.Modified };

// The selected commit: who made it and when, the files it changed, and the diff of one of them.
function CommitPane(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const commit = createMemo(() => tab()?.commitInfo ?? null);
  const files = createMemo(() => tab()?.commitFiles ?? null);
  const subject = createMemo(() => commit()?.subject ?? "");
  const date = createMemo(() => {
    const at = commit()?.authoredAt;
    return at ? formatDateTime(at * 1000) : "";
  });
  const selectedIndex = createMemo(() => files()?.findIndex(file => file.path === tab()?.commitFile) ?? -1);
  const body = createMemo(() => tab()?.commitBody ?? "");
  const signature = createMemo(() => tab()?.commitSignature ?? null);
  // Whether the message is cut while collapsed. Measured, since long lines wrap with the pane's width.
  const [long, setLong] = createSignal(false);
  const [expanded, setExpanded] = createSignal(false);

  createEffect(() => commit()?.id, () => {
    setExpanded(false);
  });

  // Said only once the look for renames takes a while, since the list can change when it's done.
  const [renamesSlow, setRenamesSlow] = createSignal(false);
  const renamesPending = createMemo(() => {
    const current = tab();
    return current?.commitFiles && current.commitRenames === 0 && !current.commitRenamesFailed ? current.commit : null;
  });

  createEffect(renamesPending, pending => {
    setRenamesSlow(false);
    if (!pending) return undefined;
    const timer = setTimeout(() => setRenamesSlow(true), RENAMES_NOTE_AFTER_MS);
    return () => clearTimeout(timer);
  });

  let message: HTMLDivElement | undefined;

  function measureLong() {
    if (message?.isConnected && !expanded()) setLong(message.scrollHeight > message.clientHeight + 1);
  }

  const resized = new ResizeObserver(measureLong);
  onCleanup(() => resized.disconnect());
  createEffect(body, () => {
    requestAnimationFrame(measureLong);
  });

  function measure(element: HTMLDivElement) {
    if (message) resized.unobserve(message);
    message = element;
    resized.observe(element);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const list = files() ?? [];
    const next = list[Math.max(0, Math.min(list.length - 1, selectedIndex() + (event.key === "ArrowDown" ? 1 : -1)))];
    if (next) git.selectCommitFile(props.tabId, next.path);
  }

  return (
    <Show
      when={commit()}
      fallback={
        <div class={styles.Center}>
          <span class={styles.Hint}>Pick a commit to see what it changed</span>
        </div>
      }
    >
      {shown => (
        <div class={styles.Commit}>
          <div class={styles.CommitHeader}>
            <AuthorBadges commit={shown()} repository={git.placeOf(props.tabId)} size={32} />
            <span ref={fullTextTooltip(subject)} class={styles.CommitTitle}>{subject()}</span>
            <span class={styles.CommitMeta}>
              <AuthorNames commit={shown()} /> · {date()} · <span class={styles.CommitId}>{shown().id.slice(0, 7)}</span>
              <Show when={signature()}>
                {found => (
                  <>
                    {" · "}
                    <span ref={tooltip(() => signatureTip(found()))} class={[styles.Signature, { [styles.Good]: found().kind === "good", [styles.Bad]: found().kind === "bad" }]}>
                      <Show when={found().kind === "bad"} fallback={<ShieldCheck size={12} />}>
                        <ShieldAlert size={12} />
                      </Show>
                      {found().kind === "bad" ? "Bad signature" : "Signed"}
                    </span>
                  </>
                )}
              </Show>
            </span>
            <Button icon size="sm" tooltip="Copy the commit's id" onClick={() => void copyText(shown().id)}>
              <ClipboardCopy size={14} />
            </Button>
          </div>
          <Show when={body()}>
            <div class={styles.CommitMessage}>
              <div ref={measure} class={[styles.CommitMessageText, { [styles.Collapsed]: !expanded() }]}>{body()}</div>
              <Show when={long()}>
                <button type="button" class={styles.CommitMessageToggle} onClick={() => setExpanded(!expanded())}>
                  {expanded() ? "Show less" : "Show all"}
                </button>
              </Show>
            </div>
          </Show>
          <div class={styles.CommitBody}>
            <div class={styles.CommitFiles}>
              <Show when={renamesSlow() && renamesPending()}>
                <div class={styles.RenameNote}>
                  <span>Looking for renamed files</span>
                  <Spinner size={12} />
                </div>
              </Show>
              <Show when={tab()?.commitRenamesSkipped}>
                <div class={styles.RenameNote}>
                  <span>Too many files to look for renames</span>
                  <Button size="sm" disabled={tab()?.commitRenamesLooking} onClick={() => void git.lookForAllRenames(props.tabId)}>
                    <Show when={tab()?.commitRenamesLooking} fallback="Look anyway">
                      <Spinner size={12} />
                      Looking
                    </Show>
                  </Button>
                </div>
              </Show>
              <Show when={files()} fallback={<div class={styles.Center}><Spinner size={16} /></div>}>
                {list => (
                  <VirtualList count={list().length} rowHeight={ROW_HEIGHT} class={styles.List} label="Files in the commit" onKeyDown={onKeyDown}>
                    {index => {
                      const file = createMemo(() => list()[index()]);
                      const path = createMemo(() => file()?.path ?? "");
                      const tip = createMemo(() => (file()?.original ? `${path()}, from ${file()?.original}` : path()));
                      return (
                        <div
                          class={[styles.FileRow, { [styles.Selected]: index() === selectedIndex() }]}
                          onMouseDown={() => git.selectCommitFile(props.tabId, path())}
                          onContextMenu={event => {
                            git.selectCommitFile(props.tabId, path());
                            useContextMenuState.openContextMenu(event, fileMenuItems(props.tabId, path(), file()?.status === "D" ? false : shown().id));
                          }}
                        >
                          <span class={[styles.Letter, TONES[file()?.status ?? ""] ?? ""]}>{file()?.status}</span>
                          <span ref={fullTextTooltip(tip)} class={styles.Path}>{path()}</span>
                        </div>
                      );
                    }}
                  </VirtualList>
                )}
              </Show>
            </div>
            <div class={styles.CommitDiff}>
              <DiffPane tabId={props.tabId} of="history" />
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

export default CommitPane;
