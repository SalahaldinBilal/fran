import styles from "./ConflictPane.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal } from "solid-js";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { JSX } from "@solidjs/web";
import { Check, CircleAlert } from "@core/icons";
import useGitState from "@core/states/gitState";
import { errorMessage } from "@core/helpers/errors";
import { plural } from "@core/helpers";
import { BlockChoice, ConflictBlock, ConflictKind, ConflictView } from "@core/types";
import { ConflictLine, ConflictMarks, ConflictPart } from "@core/components/DiffView/DiffBody";
import Button from "@core/components/Button/Button";
import Modal from "@core/components/Modal/Modal";
import Spinner from "@core/components/Spinner/Spinner";
import { conflictWords } from "./conflictWords";

type Kept = "ours" | "base" | "theirs";
type Conflict = Extract<ConflictBlock, { kind: "conflict" }>;

const KEEPS: Record<BlockChoice["kind"], Kept[]> = {
  ours: ["ours"],
  theirs: ["theirs"],
  oursThenTheirs: ["ours", "theirs"],
  theirsThenOurs: ["theirs", "ours"],
  base: ["base"],
  text: [],
};

function lineCount(text: string): number {
  const breaks = text.split("\n").length - 1;
  return text !== "" && !text.endsWith("\n") ? breaks + 1 : breaks;
}

function textOf(block: Conflict, choice: BlockChoice | null): string {
  switch (choice?.kind) {
    case "theirs": return block.theirs;
    case "oursThenTheirs": return block.ours + block.theirs;
    case "theirsThenOurs": return block.theirs + block.ours;
    case "base": return block.base ?? "";
    case "text": return choice.text;
    default: return block.ours;
  }
}

// Each line of the file on disk and the conflict part it's in, where each conflict starts, and its original lines.
function linesOf(blocks: ConflictBlock[]): { parts: (ConflictLine | null)[], starts: number[], bases: ([number, number] | null)[] } {
  const parts: (ConflictLine | null)[] = [];
  const starts: number[] = [];
  const bases: ([number, number] | null)[] = [];
  function add(conflict: number, part: ConflictPart, count: number) {
    for (let at = 0; at < count; at++) parts.push({ conflict, part });
  }
  for (const block of blocks) {
    if (block.kind === "same") {
      for (let at = lineCount(block.text); at > 0; at--) parts.push(null);
      continue;
    }
    const conflict = starts.length;
    starts.push(parts.length);
    add(conflict, "start", 1);
    add(conflict, "ours", lineCount(block.ours));
    if (block.base !== null) {
      add(conflict, "baseStart", 1);
      const from = parts.length;
      add(conflict, "base", lineCount(block.base));
      bases.push(parts.length > from ? [from, parts.length] : null);
    } else {
      bases.push(null);
    }
    add(conflict, "split", 1);
    add(conflict, "theirs", lineCount(block.theirs));
    add(conflict, "end", 1);
  }
  return { parts, starts, bases };
}

function whatHappened(kind: ConflictKind, ours: string, theirs: string): string {
  switch (kind) {
    case "deletedByUs": return `${ours} deleted this file and ${theirs} changed it.`;
    case "deletedByThem": return `${theirs} deleted this file and ${ours} changed it.`;
    case "bothDeleted": return "Both sides deleted this file, from different places.";
    case "addedByUs": return `${ours} added this file where ${theirs} has a conflict.`;
    case "addedByThem": return `${theirs} added this file where ${ours} has a conflict.`;
    case "bothAdded": return `${ours} and ${theirs} both added this file.`;
    case "bothChanged": return `${ours} and ${theirs} both changed this file.`;
  }
}

// `diff` draws the file's diff from Changes, with the conflicts marked in it.
function ConflictPane(props: { tabId: string, path: string, diff: (marks: ConflictMarks | undefined) => JSX.Element }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const going = createMemo(() => tab()?.status?.branch.operation ?? null);
  const ours = createMemo(() => going()?.ours ?? "Current");
  const theirs = createMemo(() => going()?.theirs ?? "Incoming");
  const [view, setView] = createSignal<ConflictView | null>(null);
  const [failed, setFailed] = createSignal<string | null>(null);
  const [choices, setChoices] = createSignal<Record<number, BlockChoice>>({});
  const [hovered, setHovered] = createSignal<{ conflict: number, kind: BlockChoice["kind"] } | null>(null);
  // Conflicts whose original lines are shown. They start folded.
  const [unfolded, setUnfolded] = createSignal<Record<number, true>>({});
  const [writing, setWriting] = createSignal<{ conflict: number, text: string } | null>(null);
  const [saving, setSaving] = createSignal(false);
  const conflicts = createMemo(() => (view()?.blocks ?? []).filter((block): block is Conflict => block.kind === "conflict"));
  const lines = createMemo(() => linesOf(view()?.blocks ?? []));
  const words = createMemo(() => conflictWords(view()?.blocks ?? []));
  const chosen = createMemo(() => Object.keys(choices()).length);
  const ready = createMemo(() => conflicts().length > 0 && chosen() === conflicts().length && !saving());
  const whole = createMemo(() => {
    const current = view();
    if (!current) return false;
    return current.submodule || current.blocks === null || ["deletedByUs", "deletedByThem", "bothDeleted"].includes(current.kind);
  });
  const editor = createMemo(() => git.editorFor(tab()?.repositoryId ?? null));
  let request = 0;

  // Choices and what's unfolded stay while the conflicts read again are the same.
  createEffect(() => ({ checkout: tab()?.checkout ?? null, path: props.path, edits: tab()?.edits ?? 0 }), wanted => {
    const checkout = wanted.checkout;
    if (!checkout) return;
    const asked = ++request;
    git.loadConflict(checkout, wanted.path).then(fresh => {
      if (asked !== request) return;
      const before = view();
      if (!before || before.path !== fresh.path || JSON.stringify(before.blocks) !== JSON.stringify(fresh.blocks)) {
        setChoices({});
        setUnfolded({});
      }
      setView(fresh);
      setFailed(null);
    }, error => {
      if (asked === request) setFailed(errorMessage(error));
    });
  });

  function previewed(conflict: number): BlockChoice["kind"] | null {
    const over = hovered();
    return over && over.conflict === conflict ? over.kind : choices()[conflict]?.kind ?? null;
  }

  const marked = createMemo(() => !whole() && conflicts().length > 0);
  const marks: ConflictMarks = {
    at: line => lines().parts[line] ?? null,
    leftOut: at => {
      const kind = previewed(at.conflict);
      if (!kind) return false;
      if (at.part === "ours" || at.part === "theirs" || at.part === "base") return !KEEPS[kind].includes(at.part);
      return true;
    },
    bar: conflict => <ChoiceBar conflict={conflict} />,
    label: at => <MarkerLabel at={at} />,
    words: line => words().get(line) ?? null,
    folded: () => lines().bases.flatMap((range, conflict) => (range && !unfolded()[conflict] ? [range] : [])),
    starts: () => lines().starts,
    chosen: conflict => choices()[conflict] !== undefined,
  };

  function choose(conflict: number, choice: BlockChoice) {
    setChoices(current => ({ ...current, [conflict]: choice }));
  }

  function chooseAll(kind: "ours" | "theirs") {
    const all: Record<number, BlockChoice> = {};
    conflicts().forEach((_, index) => {
      all[index] = { kind };
    });
    setChoices(all);
  }

  function toggleFold(conflict: number) {
    setUnfolded(current => {
      const next = { ...current };
      if (next[conflict]) delete next[conflict];
      else next[conflict] = true;
      return next;
    });
  }

  function startWriting(conflict: number) {
    const block = conflicts()[conflict];
    if (block) setWriting({ conflict, text: textOf(block, choices()[conflict] ?? null) });
  }

  function saveWriting() {
    const current = writing();
    if (!current) return;
    choose(current.conflict, { kind: "text", text: current.text });
    setWriting(null);
  }

  async function save() {
    const current = view();
    if (!current || !ready()) return;
    // Without a final newline the text after the conflict would join its last line.
    function ended(choice: BlockChoice): BlockChoice {
      return choice.kind === "text" && choice.text !== "" && !choice.text.endsWith("\n") ? { kind: "text", text: `${choice.text}\n` } : choice;
    }
    setSaving(true);
    await git.resolveBlocks(props.tabId, current.path, current.version, conflicts().map((_, index) => ended(choices()[index])));
    setSaving(false);
  }

  function summaryOf(conflict: number): string {
    const block = conflicts()[conflict];
    if (!block) return "";
    if (previewed(conflict) === "text") return `Your own text, ${plural(lineCount(textOf(block, choices()[conflict] ?? null)), "line")}`;
    if (block.base === null) return "Both changed these lines";
    const before = lineCount(block.base);
    if (before === 0) return "Both added lines here";
    return `Both changed ${plural(before, "line")}`;
  }

  // Where a side ends up when both are kept.
  function orderOf(conflict: number, side: "ours" | "theirs"): string | null {
    const kind = previewed(conflict);
    if (kind !== "oursThenTheirs" && kind !== "theirsThenOurs") return null;
    return KEEPS[kind][0] === side ? "1st" : "2nd";
  }

  function MarkerLabel(label: { at: ConflictLine }) {
    const base = createMemo(() => lines().bases[label.at.conflict]);
    return (
      <Switch>
        <Match when={label.at.part === "start"}>
          <span class={[styles.Side, styles.OursSide]}>{ours()}</span>
          <Show when={orderOf(label.at.conflict, "ours")}>
            {order => <span class={styles.Order}>{order()}</span>}
          </Show>
          <span class={styles.Summary}>{summaryOf(label.at.conflict)}</span>
        </Match>
        <Match when={label.at.part === "baseStart"}>
          <span class={[styles.Side, styles.BaseSide]}>Before both</span>
          <Show when={base()}>
            {range => (
              <button type="button" class={styles.Fold} onClick={() => toggleFold(label.at.conflict)}>
                {unfolded()[label.at.conflict] ? "Hide" : `Show ${plural(range()[1] - range()[0], "line")}`}
              </button>
            )}
          </Show>
        </Match>
        <Match when={label.at.part === "split"}>
          <span class={[styles.Side, styles.TheirsSide]}>{theirs()}</span>
          <Show when={orderOf(label.at.conflict, "theirs")}>
            {order => <span class={styles.Order}>{order()}</span>}
          </Show>
        </Match>
        <Match when={label.at.part === "end"}>
          <span class={styles.Summary}>End of conflict {label.at.conflict + 1}</span>
        </Match>
      </Switch>
    );
  }

  function ChoiceBar(bar: { conflict: number }) {
    const options = createMemo(() => {
      const block = conflicts()[bar.conflict];
      const all: { kind: BlockChoice["kind"], label: string }[] = [
        { kind: "ours", label: `Keep ${ours()}` },
        { kind: "theirs", label: `Keep ${theirs()}` },
        { kind: "oursThenTheirs", label: "Both" },
        { kind: "theirsThenOurs", label: `Both, ${theirs()} first` },
      ];
      return block?.base !== null ? [...all, { kind: "base" as const, label: "Neither" }] : all;
    });
    return (
      <div class={styles.Bar} onPointerLeave={() => setHovered(null)}>
        <For each={options()}>
          {option => (
            <button
              type="button"
              ref={fullTextTooltip(() => option.label)}
              class={[styles.Choice, { [styles.Picked]: choices()[bar.conflict]?.kind === option.kind }]}
              onPointerEnter={() => setHovered({ conflict: bar.conflict, kind: option.kind })}
              onFocus={() => setHovered({ conflict: bar.conflict, kind: option.kind })}
              onBlur={() => setHovered(null)}
              onClick={() => choose(bar.conflict, { kind: option.kind } as BlockChoice)}
            >
              {option.label}
            </button>
          )}
        </For>
        <button
          type="button"
          class={[styles.Choice, { [styles.Picked]: choices()[bar.conflict]?.kind === "text" }]}
          onPointerEnter={() => setHovered({ conflict: bar.conflict, kind: "text" })}
          onClick={() => startWriting(bar.conflict)}
        >
          Write it yourself
        </button>
        <Show when={editor()}>
          {found => (
            <button type="button" class={styles.Choice} onClick={() => void git.openInEditor(props.tabId, props.path, lines().starts[bar.conflict] + 1)}>
              Edit in {found().name}
            </button>
          )}
        </Show>
      </div>
    );
  }

  return (
    <div class={styles.Pane}>
      <div class={styles.Header}>
        <Show when={ready()} fallback={<CircleAlert size={15} class={styles.Icon} />}>
          <Check size={15} class={styles.Done} />
        </Show>
        <Switch fallback={<span class={styles.Text}>Reading the conflicts</span>}>
          <Match when={failed()}>
            {message => <span class={styles.Text}>{message()}</span>}
          </Match>
          <Match when={view() && whole() ? view() : null}>
            {current => (
              <>
                <span class={styles.Text}>{whatHappened(current().kind, ours(), theirs())}</span>
                <Show
                  when={["deletedByUs", "deletedByThem"].includes(current().kind)}
                  fallback={
                    <>
                      <Button size="sm" variant="subtle" disabled={Boolean(tab()?.busy)} onClick={() => void git.takeSide(props.tabId, [current().path], "ours")}>Use {ours()}'s</Button>
                      <Button size="sm" variant="subtle" disabled={Boolean(tab()?.busy)} onClick={() => void git.takeSide(props.tabId, [current().path], "theirs")}>Use {theirs()}'s</Button>
                    </>
                  }
                >
                  <Button size="sm" variant="primary" disabled={Boolean(tab()?.busy)} onClick={() => void git.takeSide(props.tabId, [current().path], current().kind === "deletedByUs" ? "theirs" : "ours")}>Keep the changed file</Button>
                  <Button size="sm" variant="subtle" disabled={Boolean(tab()?.busy)} onClick={() => void git.takeSide(props.tabId, [current().path], current().kind === "deletedByUs" ? "ours" : "theirs")}>Delete it</Button>
                </Show>
              </>
            )}
          </Match>
          <Match when={view() && conflicts().length === 0}>
            <span class={styles.Text}>No conflict markers are left. Fran marks it resolved on its own.</span>
          </Match>
          <Match when={view()}>
            <span class={styles.Text}>{chosen()} of {plural(conflicts().length, "conflict")} chosen. Hover a choice to see what it keeps.</span>
            <Button size="sm" variant="subtle" onClick={() => chooseAll("ours")}>All {ours()}</Button>
            <Button size="sm" variant="subtle" onClick={() => chooseAll("theirs")}>All {theirs()}</Button>
            <Button size="sm" variant="primary" disabled={!ready()} tooltip={ready() ? undefined : "Choose for every conflict first"} onClick={() => void save()}>
              <Show when={saving()}>
                <Spinner size={13} />
              </Show>
              Save and mark resolved
            </Button>
          </Match>
        </Switch>
      </div>
      <div class={styles.Diff}>
        <Show when={marked()} fallback={props.diff(undefined)}>
          {props.diff(marks)}
        </Show>
      </div>
      <Modal
        show={writing() !== null}
        onHide={() => setWriting(null)}
        title={`Conflict ${(writing()?.conflict ?? 0) + 1} in ${props.path}`}
        width={720}
        footer={
          <>
            <Button variant="subtle" onClick={() => setWriting(null)}>Cancel</Button>
            <Button variant="primary" onClick={saveWriting}>Use this text</Button>
          </>
        }
      >
        <textarea
          class={styles.Writing}
          rows={14}
          spellcheck="false"
          value={writing()?.text ?? ""}
          onInput={event => {
            const text = event.currentTarget.value;
            setWriting(current => (current ? { ...current, text } : current));
          }}
        />
      </Modal>
    </div>
  );
}

export default ConflictPane;
