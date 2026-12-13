import styles from "./Git.module.scss";
import { For, createMemo, createSignal, onSettled } from "solid-js";
import { X } from "@core/icons";
import useForgeState from "@core/states/forgeState";
import useGitState from "@core/states/gitState";
import { ForgeUser, Person } from "@core/types";
import { tooltip } from "@core/components/Tooltip/Tooltip";
import AuthorBadge from "./AuthorBadge";
import { Suggestion, createSuggestions } from "./MentionSuggestions";

const TYPED_PERSON = /^\s*([^<>]*[^<>\s])\s*<\s*([^<>\s]+@[^<>\s]+)\s*>\s*$/;

type Found = Suggestion & { person: Person };

function found(person: Person, detail = person.email): Found {
  return { insert: person.email.toLowerCase(), label: person.name, detail, person };
}

// The people the next commit names next to its author: a chip each, and a field that finds more among the authors of
// the loaded commits and the repository's people on its forge. Someone else is typed as "Name <email>".
function CoAuthors(props: { tabId: string, disabled: boolean, onClose: () => void }) {
  const git = useGitState;
  const forge = useForgeState;
  const tab = createMemo(() => git.tab(props.tabId));
  const place = createMemo(() => git.placeOf(props.tabId));
  const picked = createMemo(() => tab()?.coAuthors ?? []);
  const [text, setText] = createSignal("");
  const [focused, setFocused] = createSignal(false);
  const [people, setPeople] = createSignal<ForgeUser[]>([], { ownedWrite: true });
  let field!: HTMLInputElement;

  onSettled(() => {
    const repository = place();
    if (repository) void forge.peopleOf(repository).then(setPeople);
    if (picked().length === 0) field.focus();
  });

  const typed = createMemo<Person | null>(() => {
    const match = TYPED_PERSON.exec(text());
    return match && { name: match[1], email: match[2] };
  });
  const suggestions = createMemo(() => {
    const mine = forge.accounts();
    const taken = new Set([...picked().map(person => person.email), ...mine.flatMap(account => account.email ?? [])].map(email => email.toLowerCase()));
    const person = typed();
    const authors = (tab()?.commits ?? []).flatMap(commit => [{ name: commit.author, email: commit.email }, ...commit.coAuthors]);
    const all = [
      ...(person ? [found(person, `<${person.email}>`)] : []),
      ...authors.map(person => found(person)),
      ...people().filter(person => person.email && !mine.some(account => account.login === person.login)).map(person => found({ name: person.name ?? person.login, email: person.email! }, `@${person.login}`)),
    ];
    return all.filter(item => item.insert && !taken.has(item.insert) && taken.add(item.insert));
  });
  const list = createSuggestions(() => (focused() && !props.disabled ? text() : null), suggestions, add, () => setFocused(false));

  function setPicked(coAuthors: Person[]) {
    git.setDraft(props.tabId, { coAuthors });
  }

  function add(item: Found) {
    setPicked([...picked(), { ...item.person }]);
    setText("");
  }

  // Someone typed whole but not picked from the list is meant too.
  function addTyped() {
    const item = typed() && suggestions()[0];
    if (item) add(item);
  }

  function remove(email: string) {
    setPicked(picked().filter(person => person.email !== email));
    field.focus();
  }

  function onKeyDown(event: KeyboardEvent) {
    if (list.onKeyDown(event)) return;
    if (event.key === "Enter") {
      // With Ctrl it goes on to commit.
      addTyped();
      return;
    }
    if (event.key === "Backspace" && text() === "" && picked().length > 0 && !props.disabled) remove(picked()[picked().length - 1].email);
    else if (event.key === "Escape" && text() === "" && picked().length === 0) props.onClose();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <div class={styles.CoAuthorsField} onKeyDown={onKeyDown}>
      <list.List />
      <div class={styles.CoAuthors} onClick={() => field.focus()}>
        <For each={picked()} keyed={person => person.email}>
          {person => (
            <span class={styles.CoAuthor} ref={tooltip(() => `${person().name} <${person().email}>`)}>
              <AuthorBadge name={person().name} email={person().email} repository={place()} size={16} />
              <span class={styles.CoAuthorName}>{person().name}</span>
              <button type="button" aria-label={`Remove ${person().name}`} disabled={props.disabled} onClick={() => remove(person().email)}>
                <X size={11} />
              </button>
            </span>
          )}
        </For>
        <input
          ref={field}
          value={text()}
          placeholder={picked().length === 0 ? "Co-authors, or Name <email>" : "Add another"}
          readonly={props.disabled}
          spellcheck="false"
          autocomplete="off"
          onInput={event => {
            setText(event.currentTarget.value);
            setFocused(true);
          }}
          onFocus={() => setFocused(true)}
          onBlur={() => {
            setFocused(false);
            addTyped();
            if (text() === "" && picked().length === 0) props.onClose();
          }}
        />
      </div>
    </div>
  );
}

export default CoAuthors;
