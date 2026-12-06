import styles from "./Requests.module.scss";
import gitStyles from "./Git.module.scss";
import { For, Show, createMemo } from "solid-js";
import { CircleCheck, Lightbulb, MessageSquare, MessageSquarePlus, RotateCcw, Trash2, Wand2 } from "@core/icons";
import useChangeRequestState from "@core/states/changeRequestState";
import useGitState from "@core/states/gitState";
import usePromptState from "@core/states/promptState";
import useToastState from "@core/states/toastState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { formatAgo, plural } from "@core/helpers";
import { LineComment, ReviewThread } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import Markdown from "@core/components/Markdown/Markdown";
import { SelectedLines } from "@core/components/DiffView/DiffBody";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import DiffPane from "./DiffPane";
import { UserBadge } from "./AuthorBadge";
import { FilesState } from "./RequestCommits";

const ROW_HEIGHT = 28;

const TONES: Record<string, string> = { A: gitStyles.Added, M: gitStyles.Modified, D: gitStyles.Deleted, R: gitStyles.Renamed, C: gitStyles.Renamed, T: gitStyles.Modified };

const SUGGESTION = /```suggestion[^\n]*\r?\n([\s\S]*?)```/;

// The lines a suggestion block would put in place of the ones it's on, or null when the comment has none.
function suggestionOf(body: string): string[] | null {
  const found = SUGGESTION.exec(body);
  if (!found) return null;
  const text = found[1].replace(/\r?\n$/, "");
  return text === "" ? [] : text.split(/\r?\n/);
}

function lineText(from: number | null, to: number | null): string {
  if (to === null) return "outdated";
  return from !== null && from !== to ? `lines ${from} to ${to}` : `line ${to}`;
}

function RequestFiles(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const git = useGitState;
  const state = createMemo(() => requests.tab(props.tabId));
  const detail = createMemo(() => state()?.detail ?? null);
  const files = createMemo(() => state()?.files?.files ?? null);
  const picked = createMemo(() => git.tab(props.tabId)?.requestFile ?? null);
  const repository = createMemo(() => state()?.repositoryId ?? null);
  const selectedIndex = createMemo(() => files()?.findIndex(file => file.path === picked()) ?? -1);
  const threadCounts = createMemo(() => {
    const counts = new Map<string, number>();
    for (const thread of state()?.threads ?? []) if (!thread.resolved) counts.set(thread.path, (counts.get(thread.path) ?? 0) + 1);
    return counts;
  });
  const threads = createMemo(() => {
    const path = picked();
    return (state()?.threads ?? []).filter(thread => thread.path === path).sort((a, b) => (a.line ?? a.originalLine ?? 0) - (b.line ?? b.originalLine ?? 0));
  });
  const pending = createMemo(() => {
    const path = picked();
    return (state()?.review.comments ?? []).map((comment, index) => ({ comment, index })).filter(item => item.comment.path === path);
  });
  // Suggestions are applied to the file on disk, so only with the head branch checked out here.
  const checkedOut = createMemo(() => {
    const current = detail();
    const upstream = requests.upstreamOf(props.tabId);
    return current !== null && upstream !== null && upstream.branch === current.headBranch;
  });

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const list = files() ?? [];
    const next = list[Math.max(0, Math.min(list.length - 1, selectedIndex() + (event.key === "ArrowDown" ? 1 : -1)))];
    if (next) git.selectRequestFile(props.tabId, next.path);
  }

  async function addComment(path: string, from: number, to: number, initial: string) {
    const body = await usePromptState.askForText({ title: `Comment on ${path}, ${lineText(from, to)}`, label: "Comment", initial, confirmLabel: "Add to review", multiline: true });
    if (!body?.trim()) return;
    const comment: LineComment = { path, line: to, startLine: from !== to ? from : null, side: "new", body };
    requests.addLineComment(props.tabId, comment);
  }

  async function suggest(path: string, from: number, to: number) {
    const checkout = git.tab(props.tabId)?.checkout;
    const head = detail()?.headCommit;
    if (!checkout || !head) return;
    try {
      const lines = await safeInvoke("git_lines_at", { checkout, commit: head, path, from, to });
      await addComment(path, from, to, `\`\`\`suggestion\n${lines.join("\n")}\n\`\`\``);
    } catch (error) {
      useToastState.pushError(error);
    }
  }

  function lineMenu(path: string, line: number, selected: SelectedLines | null): MenuItem[] {
    const from = selected?.from ?? line;
    const to = selected?.to ?? line;
    const which = lineText(from, to);
    return [
      { label: `Comment on ${which}`, icon: MessageSquarePlus, onSelect: () => void addComment(path, from, to, "") },
      { label: `Suggest a change to ${which}`, icon: Lightbulb, onSelect: () => void suggest(path, from, to) },
    ];
  }

  async function reply(thread: ReviewThread) {
    const first = thread.comments[0];
    if (!first) return;
    const body = await usePromptState.askForText({ title: "Reply", label: `On ${thread.path}, ${lineText(thread.startLine, thread.line)}`, initial: "", confirmLabel: "Reply", multiline: true });
    if (body?.trim()) await requests.reply(props.tabId, first.id, body);
  }

  async function apply(thread: ReviewThread, lines: string[]) {
    const checkout = git.tab(props.tabId)?.checkout;
    const head = detail()?.headCommit;
    if (!checkout || !head || thread.line === null) return;
    const from = thread.startLine ?? thread.line;
    const to = thread.line;
    try {
      const expected = await safeInvoke("git_lines_at", { checkout, commit: head, path: thread.path, from, to });
      await safeInvoke("git_apply_suggestion", { checkout, path: thread.path, from, to, expected, lines });
      useToastState.pushToast(`Applied to ${thread.path}. Commit it from Changes.`, "success");
    } catch (error) {
      useToastState.pushError(error);
    }
  }

  return (
    <Show when={files()} fallback={<FilesState tabId={props.tabId} />}>
      {list => (
        <div class={styles.FilesLayout}>
          <div class={gitStyles.CommitFiles}>
            <Show when={state()?.files?.renamesSkipped}>
              <div class={gitStyles.RenameNote}>
                <span>Too many files to look for renames, so moved files show as deleted and added</span>
              </div>
            </Show>
            <Show when={list().length > 0} fallback={<div class={gitStyles.Center}><span class={gitStyles.Hint}>No files changed</span></div>}>
              <VirtualList count={list().length} rowHeight={ROW_HEIGHT} class={gitStyles.List} label="Files changed" onKeyDown={onKeyDown}>
                {index => {
                  const file = createMemo(() => list()[index()]);
                  const path = createMemo(() => file()?.path ?? "");
                  const open = createMemo(() => threadCounts().get(path()) ?? 0);
                  const mine = createMemo(() => (state()?.review.comments ?? []).filter(comment => comment.path === path()).length);
                  return (
                    <div
                      class={[gitStyles.FileRow, { [gitStyles.Selected]: index() === selectedIndex() }]}
                      onMouseDown={() => git.selectRequestFile(props.tabId, path())}
                    >
                      <span class={[gitStyles.Letter, TONES[file()?.status ?? ""] ?? ""]}>{file()?.status}</span>
                      <span ref={fullTextTooltip(path)} class={gitStyles.Path}>{path()}</span>
                      <Show when={open() + mine() > 0}>
                        <span class={[styles.FileComments, { [styles.Mine]: mine() > 0 }]}>
                          <MessageSquare size={11} />
                          {open() + mine()}
                        </span>
                      </Show>
                    </div>
                  );
                }}
              </VirtualList>
            </Show>
          </div>
          <div class={gitStyles.CommitDiff}>
            <DiffPane tabId={props.tabId} of="request" lineMenu={lineMenu} />
          </div>
          <div class={styles.Threads}>
            <div class={styles.ThreadsHeader}>
              <span>Comments</span>
              <Show when={pending().length > 0}>
                <span class={styles.PendingCount}>{plural(pending().length, "in your review", "in your review")}</span>
              </Show>
            </div>
            <div class={styles.ThreadsList}>
              <Show when={threads().length === 0 && pending().length === 0}>
                <span class={styles.ThreadsEmpty}>Right-click a line of the diff to comment on it or suggest a change.</span>
              </Show>
              <For each={pending()}>
                {item => (
                  <div class={[styles.Thread, styles.PendingThread]}>
                    <div class={styles.ThreadHeader}>
                      <span class={styles.ThreadWhere}>{lineText(item.comment.startLine, item.comment.line)}</span>
                      <span class={styles.ThreadTag}>Not sent yet</span>
                      <Button icon size="sm" tooltip="Take it out of the review" onClick={() => requests.removeLineComment(props.tabId, item.index)}>
                        <Trash2 size={13} />
                      </Button>
                    </div>
                    <Markdown class={styles.ThreadBody} text={item.comment.body} repository={repository()} />
                  </div>
                )}
              </For>
              <For each={threads()}>
                {thread => (
                  <div class={[styles.Thread, { [styles.Resolved]: thread.resolved }]}>
                    <div class={styles.ThreadHeader}>
                      <span class={styles.ThreadWhere}>{thread.outdated ? `Was on line ${thread.originalLine ?? "?"}` : lineText(thread.startLine, thread.line)}</span>
                      <Show when={thread.outdated}><span class={styles.ThreadTag}>Outdated</span></Show>
                      <Show when={thread.resolved}><span class={styles.ThreadTag}>Resolved</span></Show>
                    </div>
                    <For each={thread.comments}>
                      {comment => {
                        const suggestion = createMemo(() => suggestionOf(comment.body));
                        return (
                          <div
                            class={styles.ThreadComment}
                            onContextMenu={event => {
                              const items: MenuItem[] = [];
                              if (comment.canEdit) items.push({ label: "Edit", onSelect: () => void requests.editComment(props.tabId, comment) });
                              if (comment.canDelete) items.push({ label: "Delete", danger: true, onSelect: () => void requests.deleteComment(props.tabId, comment.kind, comment.id) });
                              if (items.length > 0) useContextMenuState.openContextMenu(event, items);
                            }}
                          >
                            <div class={styles.ThreadAuthor}>
                              <UserBadge login={comment.author?.login ?? "?"} avatarUrl={comment.author?.avatarUrl ?? null} repository={repository()} size={16} />
                              <span class={styles.CardWho}>{comment.author?.login ?? "Someone"}</span>
                              <span class={styles.CardWhen}>{comment.createdAt ? formatAgo(comment.createdAt) : ""}</span>
                            </div>
                            <Markdown class={styles.ThreadBody} text={comment.body} repository={repository()} />
                            <Show when={suggestion() && !thread.outdated && checkedOut() ? suggestion() : null}>
                              {lines => (
                                <Button size="sm" onClick={() => void apply(thread, lines())}>
                                  <Wand2 size={13} />
                                  Apply here
                                </Button>
                              )}
                            </Show>
                          </div>
                        );
                      }}
                    </For>
                    <div class={styles.ThreadActions}>
                      <Show when={thread.canReply}>
                        <Button size="sm" variant="subtle" onClick={() => void reply(thread)}>Reply</Button>
                      </Show>
                      <Show when={thread.canResolve}>
                        <Button size="sm" variant="subtle" onClick={() => requests.resolveThread(props.tabId, thread)}>
                          <Show when={thread.resolved} fallback={<CircleCheck size={13} />}><RotateCcw size={13} /></Show>
                          {thread.resolved ? "Open again" : "Resolve"}
                        </Button>
                      </Show>
                    </div>
                  </div>
                )}
              </For>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

export default RequestFiles;
