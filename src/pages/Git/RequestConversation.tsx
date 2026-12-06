import styles from "./Requests.module.scss";
import { For, Match, Show, Switch, createMemo, createSignal } from "solid-js";
import { ChevronDown, CircleCheck, CircleDot, CircleX, Ellipsis, ExternalLink, GitCommit, MessageSquare, Pencil, Trash2 } from "@core/icons";
import useChangeRequestState from "@core/states/changeRequestState";
import { MenuItem } from "@core/states/contextMenuState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { formatAgo, plural } from "@core/helpers";
import { ForgeComment, ReviewEvent, TimelineEventKind, TimelineItem } from "@core/types";
import Button from "@core/components/Button/Button";
import Markdown from "@core/components/Markdown/Markdown";
import { tooltip } from "@core/components/Tooltip/Tooltip";
import { UserBadge } from "./AuthorBadge";
import { openMenuBelow } from "./RepoPicker";

const EVENT_TEXT: Record<TimelineEventKind, string> = {
  closed: "closed this",
  reopened: "opened this again",
  merged: "merged this",
  ready: "marked this ready for review",
  draft: "made this a draft",
  forcePushed: "force pushed the branch",
  reviewRequested: "asked for a review from",
  branchDeleted: "deleted the branch",
};

function when(at: number | null): string {
  return at ? formatAgo(at) : "";
}

function CommentCard(props: { tabId: string, comment: ForgeComment, repository: string | null }) {
  const requests = useChangeRequestState;

  function menu(): MenuItem[] {
    const items: MenuItem[] = [];
    if (props.comment.canEdit) items.push({ label: "Edit", icon: Pencil, onSelect: () => void requests.editComment(props.tabId, props.comment) });
    if (props.comment.webUrl) items.push({ label: "View on the forge", icon: ExternalLink, onSelect: () => void safeInvoke("open_link", { url: props.comment.webUrl }) });
    if (props.comment.canDelete) items.push({ separator: true }, { label: "Delete", icon: Trash2, danger: true, onSelect: () => void requests.deleteComment(props.tabId, props.comment.kind, props.comment.id) });
    return items;
  }

  return (
    <div class={styles.Card}>
      <div class={styles.CardHeader}>
        <UserBadge login={props.comment.author?.login ?? "?"} avatarUrl={props.comment.author?.avatarUrl ?? null} repository={props.repository} size={20} />
        <span class={styles.CardWho}>{props.comment.author?.login ?? "Someone"}</span>
        <span class={styles.CardWhen}>
          {when(props.comment.createdAt)}{props.comment.edited ? " · edited" : ""}
        </span>
        <Show when={menu().length > 0}>
          <Button icon size="sm" tooltip="More" onClick={event => openMenuBelow(event.currentTarget as HTMLElement, menu())}>
            <Ellipsis size={14} />
          </Button>
        </Show>
      </div>
      <Markdown class={styles.CardBody} text={props.comment.body} repository={props.repository} />
    </div>
  );
}

function TimelineRow(props: { tabId: string, item: TimelineItem, repository: string | null }) {
  return (
    <Switch>
      <Match when={props.item.kind === "comment" ? props.item : null}>
        {item => <CommentCard tabId={props.tabId} comment={item().comment} repository={props.repository} />}
      </Match>
      <Match when={props.item.kind === "review" ? props.item : null}>
        {item => (
          <div class={styles.ReviewEntry}>
            <div class={[styles.EventRow, styles[item().verdict] ?? ""]}>
              <span class={styles.EventIcon}>
                <Switch fallback={<MessageSquare size={14} />}>
                  <Match when={item().verdict === "approved"}><CircleCheck size={14} /></Match>
                  <Match when={item().verdict === "changesRequested"}><CircleX size={14} /></Match>
                </Switch>
              </span>
              <span class={styles.EventText}>
                <strong>{item().author?.login ?? "Someone"}</strong>{" "}
                {item().verdict === "approved" ? "approved these changes" : item().verdict === "changesRequested" ? "asked for changes" : item().verdict === "dismissed" ? "left a review that was dismissed" : "reviewed"}
              </span>
              <span class={styles.CardWhen}>{when(item().at)}</span>
            </div>
            <Show when={item().body.trim()}>
              <div class={[styles.Card, styles.ReviewBody]}>
                <Markdown class={styles.CardBody} text={item().body} repository={props.repository} />
              </div>
            </Show>
          </div>
        )}
      </Match>
      <Match when={props.item.kind === "commit" ? props.item : null}>
        {item => (
          <div class={styles.EventRow}>
            <span class={styles.EventIcon}><GitCommit size={14} /></span>
            <span class={styles.EventText}>{item().subject}</span>
            <span class={styles.CommitId}>{item().id.slice(0, 7)}</span>
          </div>
        )}
      </Match>
      <Match when={props.item.kind === "event" ? props.item : null}>
        {item => (
          <div class={[styles.EventRow, styles[item().what] ?? ""]}>
            <span class={styles.EventIcon}><CircleDot size={14} /></span>
            <span class={styles.EventText}>
              <strong>{item().actor ?? "Someone"}</strong> {EVENT_TEXT[item().what]}{item().whom ? ` ${item().whom}` : ""}
            </span>
            <span class={styles.CardWhen}>{when(item().at)}</span>
          </div>
        )}
      </Match>
    </Switch>
  );
}

function RequestConversation(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const state = createMemo(() => requests.tab(props.tabId));
  const detail = createMemo(() => state()?.detail ?? null);
  const repository = createMemo(() => state()?.repositoryId ?? null);
  const pending = createMemo(() => state()?.review.comments.length ?? 0);
  const [text, setText] = createSignal("");
  const busy = createMemo(() => state()?.busy ?? null);
  const opener = createMemo<ForgeComment | null>(() => {
    const current = detail();
    if (!current) return null;
    return { id: 0, kind: "conversation", author: current.author, body: current.body, createdAt: current.createdAt, edited: false, canEdit: false, canDelete: false, webUrl: current.webUrl };
  });

  async function send() {
    if (!text().trim()) return;
    if (await requests.comment(props.tabId, text())) setText("");
  }

  async function review(event: ReviewEvent) {
    requests.setReviewBody(props.tabId, text());
    if (await requests.submitReview(props.tabId, event)) setText("");
  }

  function reviewMenu(): MenuItem[] {
    const lines = pending() > 0 ? ` with ${plural(pending(), "line comment")}` : "";
    return [
      { label: `Approve${lines}`, icon: CircleCheck, onSelect: () => void review("approve") },
      { label: `Ask for changes${lines}`, icon: CircleX, onSelect: () => void review("requestChanges") },
      { label: `Send as a review comment${lines}`, icon: MessageSquare, disabled: !text().trim() && pending() === 0, onSelect: () => void review("comment") },
    ];
  }

  return (
    <div class={styles.Conversation}>
      <div class={styles.Timeline}>
        <Show when={opener()}>
          {first => (
            <div class={styles.Card}>
              <div class={styles.CardHeader}>
                <UserBadge login={first().author?.login ?? "?"} avatarUrl={first().author?.avatarUrl ?? null} repository={repository()} size={20} />
                <span class={styles.CardWho}>{first().author?.login ?? "Someone"}</span>
                <span class={styles.CardWhen}>opened this {when(first().createdAt)}</span>
                <Show when={detail()?.canEdit}>
                  <Button icon size="sm" tooltip="Edit description" onClick={() => void requests.editBody(props.tabId)}>
                    <Pencil size={13} />
                  </Button>
                </Show>
              </div>
              <Markdown class={styles.CardBody} text={first().body} repository={repository()} />
            </div>
          )}
        </Show>
        <For each={detail()?.timeline ?? []}>
          {item => <TimelineRow tabId={props.tabId} item={item} repository={repository()} />}
        </For>
      </div>
      <div class={styles.Composer}>
        <Show when={pending() > 0}>
          <button type="button" class={styles.PendingNote} onClick={() => requests.setPane(props.tabId, "files")}>
            {plural(pending(), "line comment")} waiting for your review. Send it with Review.
          </button>
        </Show>
        <textarea
          class={styles.ComposerText}
          rows={3}
          value={text()}
          placeholder="Leave a comment"
          spellcheck="true"
          onInput={event => setText(event.currentTarget.value)}
          onKeyDown={event => {
            if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
              event.preventDefault();
              void send();
            }
          }}
        />
        <div class={styles.ComposerActions}>
          <span class={styles.ComposerHint} ref={tooltip(() => "Markdown works here")}>Ctrl+Enter comments</span>
          <Button size="sm" disabled={busy() !== null} onClick={event => openMenuBelow(event.currentTarget as HTMLElement, reviewMenu())}>
            Review
            <ChevronDown size={13} />
          </Button>
          <Button size="sm" variant="primary" disabled={!text().trim() || busy() !== null} onClick={() => void send()}>
            Comment
          </Button>
        </div>
      </div>
    </div>
  );
}

export default RequestConversation;
