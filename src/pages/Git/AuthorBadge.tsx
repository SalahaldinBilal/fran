import styles from "./Git.module.scss";
import { Show, createMemo } from "solid-js";
import useForgeState from "@core/states/forgeState";
import { wordsIn } from "@core/helpers/git/commitSearch";
import Highlight from "@core/components/Highlight/Highlight";
import { tooltip } from "@core/components/Tooltip/Tooltip";
import { CommitSummary, Person } from "@core/types";

function initialsOf(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  const first = Array.from(words[0] ?? "?")[0] ?? "?";
  const last = words.length > 1 ? Array.from(words[words.length - 1])[0] ?? "" : "";
  return (first + last).toUpperCase();
}

// The same email always gets the same color.
function hueOf(email: string): number {
  let hash = 0;
  for (const char of email.trim().toLowerCase()) hash = (Math.imul(hash, 31) + char.codePointAt(0)!) | 0;
  return Math.abs(hash) % 360;
}

// The forge's picture of the author when there is one, initials on a color from the email until then and otherwise.
// `repository` decides which forge is asked, so an email only goes to where the repository's remote is.
function AuthorBadge(props: { name: string, email: string, repository: string | null, size?: number }) {
  const initials = createMemo(() => initialsOf(props.name));
  const picture = createMemo(() => useForgeState.picture(props.repository, props.email));
  const style = createMemo(() => ({
    "--author-hue": String(hueOf(props.email || props.name)),
    "width": `${props.size ?? 28}px`,
    "height": `${props.size ?? 28}px`,
  }));
  return (
    <span class={styles.AuthorBadge} style={style()} aria-hidden="true">
      <Show when={picture()} fallback={initials()}>
        {url => <img class={styles.AuthorPicture} src={url()} alt="" draggable={false} />}
      </Show>
    </span>
  );
}

type Authored = Pick<CommitSummary, "author" | "email" | "coAuthors">;

function peopleOf(commit: Authored): Person[] {
  return [{ name: commit.author, email: commit.email }, ...commit.coAuthors];
}

// A commit's author, with the co-author or how many there are over it. Takes one badge's room either way, so the text
// next to it lines up with the other rows.
export function AuthorBadges(props: { commit: Authored, repository: string | null, size?: number }) {
  const others = createMemo(() => props.commit.coAuthors);
  const size = createMemo(() => props.size ?? 28);
  const badgeSize = createMemo(() => (others().length > 0 ? Math.round(size() * 0.62) : size()));
  return (
    <span class={[styles.AuthorBadges, { [styles.Several]: others().length > 0 }]} style={{ "--room": `${size()}px`, "--badge": `${badgeSize()}px` }}>
      <AuthorBadge name={props.commit.author} email={props.commit.email} repository={props.repository} size={badgeSize()} />
      <Show when={others().length > 1} fallback={<Show when={others()[0]}>{other => <AuthorBadge name={other().name} email={other().email} repository={props.repository} size={badgeSize()} />}</Show>}>
        <span class={[styles.AuthorBadge, styles.MoreAuthors]}>+{others().length}</span>
      </Show>
    </span>
  );
}

// "Ana", "Ana and Ben" or "Ana and 2 others", with every name in the tooltip. `query` marks what a search found.
export function AuthorNames(props: { commit: Authored, query?: string }) {
  const text = createMemo(() => {
    const { author, coAuthors } = props.commit;
    if (coAuthors.length === 0) return author;
    return `${author} and ${coAuthors.length === 1 ? coAuthors[0].name : `${coAuthors.length} others`}`;
  });
  const everyone = createMemo(() => (props.commit.coAuthors.length > 0 ? peopleOf(props.commit).map(person => person.name).join("\n") : undefined));
  return (
    <span ref={tooltip(everyone)}>
      <Highlight text={text()} query={wordsIn(props.query ?? "", text())} />
    </span>
  );
}

// A forge user by login, with their picture from the forge.
export function UserBadge(props: { login: string, avatarUrl: string | null, repository: string | null, size?: number }) {
  const picture = createMemo(() => useForgeState.userPicture(props.repository, props.avatarUrl));
  const style = createMemo(() => ({
    "--author-hue": String(hueOf(props.login)),
    "width": `${props.size ?? 24}px`,
    "height": `${props.size ?? 24}px`,
  }));
  return (
    <span class={styles.AuthorBadge} style={style()} aria-hidden="true">
      <Show when={picture()} fallback={initialsOf(props.login)}>
        {url => <img class={styles.AuthorPicture} src={url()} alt="" draggable={false} />}
      </Show>
    </span>
  );
}

export default AuthorBadge;
