import styles from "./Git.module.scss";
import { Show } from "solid-js";
import { Check, Minus } from "@core/icons";
import { Included } from "@core/types";
import { tooltip } from "@core/components/Tooltip/Tooltip";

// A checkbox that can also show a part. Clicks don't reach the row under it.
function CheckBox(props: { state: Included, label: string, disabled?: boolean, onToggle: () => void }) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={props.state === "all" ? "true" : props.state === "some" ? "mixed" : "false"}
      ref={tooltip(() => props.label)}
      class={[styles.Check, { [styles.Checked]: props.state !== "none" }]}
      aria-label={props.label}
      disabled={props.disabled}
      onClick={event => {
        event.stopPropagation();
        props.onToggle();
      }}
      onDblClick={event => event.stopPropagation()}
    >
      <Show when={props.state === "some"} fallback={<Show when={props.state === "all"}><Check size={11} /></Show>}>
        <Minus size={11} />
      </Show>
    </button>
  );
}

export default CheckBox;
