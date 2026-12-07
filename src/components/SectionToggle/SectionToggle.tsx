import styles from "./SectionToggle.module.scss";
import { Show } from "solid-js";
import { JSX } from "@solidjs/web";
import { ChevronRight } from "@core/icons";

type SectionToggleProps = {
  title: string,
  // Follows the title in a lighter tone, like "Yours" after an owner.
  kind?: string | null,
  open: boolean,
  // Shown while the section is closed.
  count: number,
  // The list's own title look: padding, size and placement.
  class: string,
  onToggle: () => void,
};

// A section's title in a list, which closes and opens the section.
function SectionToggle(props: SectionToggleProps) {
  return (
    <button type="button" class={[styles.Toggle, props.class]} aria-expanded={props.open ? "true" : "false"} onClick={() => props.onToggle()}>
      <span class={[styles.Chevron, { [styles.Open]: props.open }]}>
        <ChevronRight size={12} />
      </span>
      <span class={styles.Name}>{props.title}</span>
      <Show when={props.kind}>{kind => <span class={styles.Kind}>{kind()}</span>}</Show>
      <Show when={!props.open}>
        <span class={styles.Count}>{props.count}</span>
      </Show>
    </button>
  );
}

// The rows under a `SectionToggle`, which slide shut and open.
export function SectionBody(props: { open: boolean, children: JSX.Element }) {
  return (
    <div class={[styles.Body, { [styles.BodyOpen]: props.open }]} inert={!props.open}>
      <div class={styles.BodyInner}>{props.children}</div>
    </div>
  );
}

export default SectionToggle;
