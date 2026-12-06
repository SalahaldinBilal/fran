import styles from "./Git.module.scss";
import { Show, createMemo } from "solid-js";
import useForgeState from "@core/states/forgeState";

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
