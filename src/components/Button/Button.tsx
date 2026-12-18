import styles from "./Button.module.scss";
import { JSX } from "@solidjs/web";
import { children, createMemo, createSignal, flush } from "solid-js";
import { childCutsOff, tooltip } from "../Tooltip/Tooltip";

export type ButtonVariant = "ghost" | "subtle" | "primary" | "danger";

export type ButtonProps = {
  variant?: ButtonVariant,
  size?: "sm" | "md",
  icon?: boolean,
  active?: boolean,
  tooltip?: string,
  type?: "button" | "submit",
  disabled?: boolean,
  class?: string,
  style?: JSX.CSSProperties,
  children?: JSX.Element,
  onClick?: JSX.EventHandler<HTMLButtonElement, MouseEvent>,
  ref?: (element: HTMLButtonElement) => void,
};

function Button(props: ButtonProps) {
  const [cutLabel, setCutLabel] = createSignal<string | null>(null, { ownedWrite: true });
  const attachTooltip = tooltip(() => props.tooltip ?? cutLabel());
  const resolved = children(() => props.children);
  // Text gets its own span, so a long label ends in an ellipsis instead of overflowing.
  const content = createMemo(() => resolved.toArray().map(child => (typeof child === "string" || typeof child === "number" ? <span class={styles.Label}>{child}</span> : child)));

  return (
    <button
      ref={button => {
        button.addEventListener("pointerenter", () => flush(() => setCutLabel(childCutsOff(button) ? button.textContent : null)));
        attachTooltip(button);
        props.ref?.(button);
      }}
      type={props.type ?? "button"}
      class={[styles.Button, styles[props.variant ?? "ghost"], props.class, {
        [styles.Small]: props.size === "sm",
        [styles.Icon]: props.icon ?? false,
        [styles.Active]: props.active ?? false,
      }]}
      style={props.style}
      disabled={props.disabled}
      aria-label={props.icon ? props.tooltip : undefined}
      onClick={event => props.onClick?.(event)}
    >
      {content()}
    </button>
  );
}

export default Button;
