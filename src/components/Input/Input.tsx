import styles from "./Input.module.scss";
import { Show, createMemo, createSignal, onSettled } from "solid-js";
import { JSX } from "@solidjs/web";
import { X } from "@core/icons";
import { tooltip } from "../Tooltip/Tooltip";

export type InputProps = {
  value: string | number,
  onValue?: (value: string) => void,
  type?: "text" | "password" | "number" | "search",
  placeholder?: string,
  disabled?: boolean,
  readOnly?: boolean,
  mono?: boolean,
  autofocus?: boolean,
  clearable?: boolean,
  spellcheck?: boolean,
  // No border, rounding, fill or focus ring, for a field that fills a strip of its own.
  bare?: boolean,
  min?: number,
  max?: number,
  before?: JSX.Element,
  after?: JSX.Element,
  class?: string,
  style?: JSX.CSSProperties,
  onKeyDown?: JSX.EventHandler<HTMLInputElement, KeyboardEvent>,
  onBlur?: JSX.EventHandler<HTMLInputElement, FocusEvent>,
  onPaste?: JSX.EventHandler<HTMLInputElement, ClipboardEvent>,
  inputRef?: (element: HTMLInputElement) => void,
};

function Input(props: InputProps) {
  const [focused, setFocused] = createSignal(false);
  let input!: HTMLInputElement;

  const canClear = createMemo(() => (props.clearable ?? false) && String(props.value) !== "" && !props.disabled && !props.readOnly);

  // A dialog puts its content on the page only after this.
  onSettled(() => {
    if (props.autofocus) queueMicrotask(() => input.focus());
  });

  function clear() {
    props.onValue?.("");
    input.focus();
  }

  function onKeyDown(event: KeyboardEvent & { currentTarget: HTMLInputElement, target: Element }) {
    if (event.key === "Escape" && canClear()) {
      event.preventDefault();
      event.stopPropagation();
      clear();
      return;
    }
    props.onKeyDown?.(event);
  }

  return (
    <div
      class={[styles.Input, props.class, {
        [styles.Focused]: focused(),
        [styles.Disabled]: props.disabled ?? false,
        [styles.Mono]: props.mono ?? false,
        [styles.Bare]: props.bare ?? false,
      }]}
      style={props.style}
      onMouseDown={event => {
        if (event.target !== input) {
          event.preventDefault();
          input.focus();
        }
      }}
    >
      {props.before}
      <input
        ref={element => {
          input = element;
          props.inputRef?.(element);
        }}
        type={props.type ?? "text"}
        value={props.value}
        placeholder={props.placeholder}
        disabled={props.disabled}
        readonly={props.readOnly}
        min={props.min}
        max={props.max}
        spellcheck={props.spellcheck ?? false}
        autocomplete="off"
        onInput={event => props.onValue?.(event.currentTarget.value)}
        onFocus={() => setFocused(true)}
        onBlur={event => {
          setFocused(false);
          props.onBlur?.(event);
        }}
        onKeyDown={onKeyDown}
        onPaste={event => props.onPaste?.(event)}
      />
      <Show when={canClear()}>
        <button
          type="button"
          class={styles.Clear}
          tabindex={-1}
          aria-label="Clear"
          ref={tooltip(() => "Clear")}
          onClick={clear}
        >
          <X size={12} />
        </button>
      </Show>
      {props.after}
    </div>
  );
}

export default Input;
