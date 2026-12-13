import styles from "./Git.module.scss";
import { Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { Channel } from "@tauri-apps/api/core";
import { ClipboardCopy, FileClock, GitCommit, History, X } from "@core/icons";
import useGitState from "@core/states/gitState";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { copyText } from "@core/helpers/clipboard";
import { formatAgo } from "@core/helpers";
import { BlameCommit, BlameEvent } from "@core/types";
import VirtualList from "@core/components/VirtualList/VirtualList";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";

const ROW_HEIGHT = 20;
const NOT_COMMITTED = /^0+$/;

type Blamed = { path: string, commit: string | null };

// A file with the commit each run of lines came from: who, when and why on its first line, and a bar whose strength
// says how recent it is. A run's menu shows its commit or blames the file as it was just before.
function BlamePane(props: { tabId: string, blame: Blamed }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const [lines, setLines] = createSignal<string[] | null>(null);
  const [commits, setCommits] = createSignal<BlameCommit[]>([]);
  // The commit of each line, as a place in `commits`, -1 until git gets to it, and the line it was in that commit.
  // Read again when `filled` goes up.
  let owners = new Int32Array(0);
  let sources = new Int32Array(0);
  const [filled, setFilled] = createSignal(0);
  const [done, setDone] = createSignal(false);
  const [failed, setFailed] = createSignal<string | null>(null);
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), 30_000);
  onCleanup(() => clearInterval(ticker));

  const span = createMemo(() => {
    let oldest = Infinity;
    let newest = -Infinity;
    for (const commit of commits()) {
      if (NOT_COMMITTED.test(commit.id)) continue;
      oldest = Math.min(oldest, commit.authoredAt);
      newest = Math.max(newest, commit.authoredAt);
    }
    return { oldest, newest };
  });

  createEffect(() => ({ checkout: tab()?.checkout ?? null, path: props.blame.path, commit: props.blame.commit }), wanted => {
    setLines(null);
    setCommits([]);
    owners = new Int32Array(0);
    sources = new Int32Array(0);
    setFilled(0);
    setDone(false);
    setFailed(null);
    if (!wanted.checkout) return undefined;
    const checkout = wanted.checkout;
    let number: number | null = null;
    let closed = false;
    const known: BlameCommit[] = [];
    const events = new Channel<BlameEvent>();
    events.onmessage = event => {
      if (closed) return;
      if (event.kind === "text") {
        const text = event.text.endsWith("\n") ? event.text.slice(0, -1) : event.text;
        const split = text.split("\n").map(line => (line.endsWith("\r") ? line.slice(0, -1) : line));
        owners = new Int32Array(split.length).fill(-1);
        sources = new Int32Array(split.length);
        setLines(split);
      } else if (event.kind === "runs") {
        known.push(...event.commits);
        for (const run of event.runs) {
          const end = Math.min(run.start + run.count, owners.length);
          owners.fill(run.commit, run.start, end);
          for (let line = run.start; line < end; line++) sources[line] = run.source + line - run.start;
        }
        setCommits([...known]);
        setFilled(count => count + 1);
      } else if (event.kind === "done") {
        setDone(true);
      } else {
        setFailed(event.message);
      }
    };
    safeInvoke("git_blame", { checkout, path: wanted.path, commit: wanted.commit, events }).then(
      id => {
        number = id;
        if (closed) void safeInvoke("git_blame_close", { checkout, blame: id }).catch(() => undefined);
      },
      error => {
        if (!closed) setFailed(errorMessage(error));
      },
    );
    return () => {
      closed = true;
      if (number !== null) void safeInvoke("git_blame_close", { checkout, blame: number }).catch(() => undefined);
    };
  });

  const title = createMemo(() => props.blame.path);
  const where = createMemo(() => (props.blame.commit ? `As of ${props.blame.commit.slice(0, 7)}` : "As it is on disk"));
  const digits = createMemo(() => String(lines()?.length ?? 0).length);

  function ownerAt(line: number): BlameCommit | null {
    filled();
    const index = owners[line] ?? -1;
    return index >= 0 ? commits()[index] ?? null : null;
  }

  function startsRun(line: number): boolean {
    filled();
    return line === 0 || owners[line] !== owners[line - 1];
  }

  function strength(commit: BlameCommit | null): number {
    if (!commit || NOT_COMMITTED.test(commit.id)) return 1;
    const { oldest, newest } = span();
    if (!(newest > oldest)) return 1;
    return (commit.authoredAt - oldest) / (newest - oldest);
  }

  function showInHistory(commit: BlameCommit) {
    git.showCommit(props.tabId, { id: commit.id, parents: [], author: commit.author, email: commit.email, coAuthors: [], authoredAt: commit.authoredAt, subject: commit.subject });
  }

  function openMenu(event: MouseEvent, line: number) {
    const commit = ownerAt(line);
    if (!commit) return;
    const committed = !NOT_COMMITTED.test(commit.id);
    const previous = commit.previous;
    // The line's history from the commit that last changed it, counted in that commit's version of the file.
    const source = sources[line] + 1;
    const items: MenuItem[] = [
      { label: "Show this commit in History", icon: GitCommit, disabled: !committed, onSelect: () => showInHistory(commit) },
      { label: "Blame the commit before", icon: History, disabled: !previous, onSelect: () => previous && git.openBlame(props.tabId, previous[1], previous[0]) },
      {
        label: `History of line ${line + 1}`,
        icon: FileClock,
        disabled: !committed,
        hint: committed ? undefined : "Not committed yet",
        onSelect: () => git.showLineHistory(props.tabId, { path: commit.path || props.blame.path, from: source, to: source, commit: commit.id }),
      },
      { separator: true },
      { label: "Copy commit id", icon: ClipboardCopy, disabled: !committed, onSelect: () => void copyText(commit.id) },
    ];
    useContextMenuState.openContextMenu(event, items);
  }

  return (
    <div class={styles.Blame}>
      <div class={styles.DiffHeader}>
        <span ref={fullTextTooltip(title)} class={styles.DiffPath}>{title()}</span>
        <span class={styles.BlameWhere}>{where()}</span>
        <div class={styles.Spacer} />
        <Show when={lines() && !done() && !failed()}>
          <span class={styles.Busy}>
            <Spinner size={13} />
            Blaming
          </span>
        </Show>
        <Button icon size="sm" tooltip="Close blame" onClick={() => git.closeBlame(props.tabId)}>
          <X size={15} />
        </Button>
      </div>
      <Show when={!failed()} fallback={<div class={styles.Center}><span class={styles.Hint}>{failed()}</span></div>}>
        <Show when={lines()} fallback={<div class={styles.Center}><Spinner size={16} /></div>}>
          {shown => (
            <VirtualList count={shown().length} rowHeight={ROW_HEIGHT} class={styles.BlameList} label="Blamed lines">
              {index => {
                const commit = createMemo(() => ownerAt(index()));
                const first = createMemo(() => startsRun(index()));
                const uncommitted = createMemo(() => commit() !== null && NOT_COMMITTED.test(commit()!.id));
                const summary = createMemo(() => {
                  const current = commit();
                  if (!current || !first()) return "";
                  return uncommitted() ? "Not committed yet" : current.subject;
                });
                const meta = createMemo(() => {
                  const current = commit();
                  if (!current || !first() || uncommitted()) return "";
                  return `${current.author} · ${formatAgo(current.authoredAt * 1000, now())}`;
                });
                const bar = createMemo(() => `color-mix(in srgb, var(--accent) ${Math.round(15 + strength(commit()) * 85)}%, transparent)`);
                return (
                  <div class={[styles.BlameRow, { [styles.BlameFirst]: first() }]} onContextMenu={event => openMenu(event, index())}>
                    <span
                      class={styles.BlameGutter}
                      style={{ "--blame-bar": commit() ? bar() : "transparent" }}
                      onClick={() => {
                        const current = commit();
                        if (current && !uncommitted()) showInHistory(current);
                      }}
                    >
                      <span class={styles.BlameSubject}>{summary()}</span>
                      <span class={styles.BlameMeta}>{meta()}</span>
                    </span>
                    <span class={styles.BlameNumber} style={{ width: `${digits() + 2}ch` }}>{index() + 1}</span>
                    <span class={styles.BlameText}>{shown()[index()]}</span>
                  </div>
                );
              }}
            </VirtualList>
          )}
        </Show>
      </Show>
    </div>
  );
}

export default BlamePane;
