import styles from "./Git.module.scss";
import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import useForgeState from "@core/states/forgeState";
import { fuzzyFilter } from "@core/helpers/fuzzy";

const SHOWN = 8;
// `#12` or `@name` being typed, right before the caret.
const TYPING = /(^|[\s(])([#@])([\w.-]*)$/;

export type Suggestion = { insert: string, label: string, detail: string };

type Field = HTMLInputElement | HTMLTextAreaElement;

type Typing = { field: Field, trigger: "#" | "@", query: string, start: number, end: number, set: (text: string) => void };

// The list over the commit box of what's found for `query`, which is null while nothing is asked for.
export function createSuggestions<S extends Suggestion>(query: () => string | null, found: () => S[], pick: (item: S) => void, close: () => void) {
  const [active, setActive] = createSignal(0);
  const shown = createMemo(() => {
    const wanted = query();
    return wanted === null ? [] : fuzzyFilter(wanted, found(), item => `${item.label} ${item.detail}`).slice(0, SHOWN);
  });
  createEffect(query, () => {
    setActive(0);
  });

  // True when the key was for the list.
  function onKeyDown(event: KeyboardEvent): boolean {
    const items = shown();
    if (items.length === 0 || event.ctrlKey || event.metaKey) return false;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive(index => (index + step + items.length) % items.length);
    } else if (event.key === "Enter" || event.key === "Tab") {
      pick(items[Math.min(active(), items.length - 1)]);
    } else if (event.key === "Escape") {
      close();
    } else {
      return false;
    }
    event.preventDefault();
    event.stopPropagation();
    return true;
  }

  function List() {
    return (
      <Show when={shown().length > 0}>
        <div class={styles.Mentions} role="listbox">
          <For each={shown()} keyed={item => item.insert}>
            {(item, index) => (
              <button
                type="button"
                role="option"
                aria-selected={index() === active() ? "true" : "false"}
                class={[styles.Mention, { [styles.MentionActive]: index() === active() }]}
                onMouseDown={event => {
                  event.preventDefault();
                  pick(item());
                }}
                onMouseEnter={() => setActive(index())}
              >
                <span class={styles.MentionLabel}>{item().label}</span>
                <span class={styles.MentionDetail}>{item().detail}</span>
              </button>
            )}
          </For>
        </div>
      </Show>
    );
  }

  return { onKeyDown, List };
}

// Issues after `#` and people after `@`, from the repository's forge, for the summary and description of a commit.
export function createMentions(repository: () => string | null) {
  const forge = useForgeState;
  const [typing, setTyping] = createSignal<Typing | null>(null);
  const [found, setFound] = createSignal<Suggestion[]>([]);
  const { onKeyDown, List } = createSuggestions(() => typing()?.query ?? null, found, pick, close);
  let asked = 0;

  async function load(trigger: "#" | "@") {
    const id = repository();
    if (!id) return;
    const mine = ++asked;
    const items: Suggestion[] = trigger === "#"
      ? (await forge.issuesOf(id)).map(issue => ({ insert: `#${issue.number}`, label: `#${issue.number}`, detail: issue.title }))
      : (await forge.peopleOf(id)).map(person => ({ insert: `@${person.login}`, label: `@${person.login}`, detail: person.name ?? "" }));
    if (mine === asked) setFound(items);
  }

  // Call on every input and caret move. `set` writes the field's new text.
  function look(field: Field, set: (text: string) => void) {
    const caret = field.selectionStart ?? field.value.length;
    const match = TYPING.exec(field.value.slice(0, caret));
    if (!match || field.selectionEnd !== caret) {
      setTyping(null);
      return;
    }
    const trigger = match[2] as "#" | "@";
    const before = typing();
    setTyping({ field, trigger, query: match[3], start: caret - match[3].length - 1, end: caret, set });
    if (before?.trigger !== trigger || before.field !== field) {
      setFound([]);
      void load(trigger);
    }
  }

  function pick(item: Suggestion) {
    const current = typing();
    if (!current) return;
    const { field } = current;
    const text = field.value.slice(0, current.start) + item.insert + " " + field.value.slice(current.end);
    current.set(text);
    setTyping(null);
    const caret = current.start + item.insert.length + 1;
    requestAnimationFrame(() => {
      field.focus();
      field.setSelectionRange(caret, caret);
    });
  }

  function close() {
    setTyping(null);
  }

  return { look, onKeyDown, close, List };
}
