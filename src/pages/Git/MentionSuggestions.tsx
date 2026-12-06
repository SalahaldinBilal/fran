import styles from "./Git.module.scss";
import { For, Show, createMemo, createSignal } from "solid-js";
import useForgeState from "@core/states/forgeState";
import { fuzzyFilter } from "@core/helpers/fuzzy";

const SHOWN = 8;
// `#12` or `@name` being typed, right before the caret.
const TYPING = /(^|[\s(])([#@])([\w.-]*)$/;

type Suggestion = { insert: string, label: string, detail: string };

type Field = HTMLInputElement | HTMLTextAreaElement;

type Typing = { field: Field, trigger: "#" | "@", query: string, start: number, end: number, set: (text: string) => void };

// Issues after `#` and people after `@`, from the repository's forge, for the summary and description of a commit.
export function createMentions(repository: () => string | null) {
  const forge = useForgeState;
  const [typing, setTyping] = createSignal<Typing | null>(null);
  const [found, setFound] = createSignal<Suggestion[]>([]);
  const [active, setActive] = createSignal(0);
  let asked = 0;

  const shown = createMemo(() => {
    const current = typing();
    if (!current) return [];
    return fuzzyFilter(current.query, found(), item => item.insert + " " + item.detail).slice(0, SHOWN);
  });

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
      setActive(0);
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

  // True when the key was for the list.
  function onKeyDown(event: KeyboardEvent): boolean {
    const items = shown();
    if (!typing() || items.length === 0) return false;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive(index => (index + step + items.length) % items.length);
    } else if (event.key === "Enter" || event.key === "Tab") {
      pick(items[Math.min(active(), items.length - 1)]);
    } else if (event.key === "Escape") {
      setTyping(null);
    } else {
      return false;
    }
    event.preventDefault();
    event.stopPropagation();
    return true;
  }

  function close() {
    setTyping(null);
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

  return { look, onKeyDown, close, List };
}
