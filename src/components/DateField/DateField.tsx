import styles from "./DateField.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import { Portal } from "@solidjs/web";
import { Calendar, X } from "@core/icons";
import { keepInViewport } from "@core/helpers/viewport";
import Button from "../Button/Button";
import MonthCalendar from "../MonthCalendar/MonthCalendar";
import { tooltip } from "../Tooltip/Tooltip";
import { DateParts, today, utcDate } from "../ResultGrid/views/temporal";

const shownDate = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
const GAP = 4;

type DateFieldProps = {
  value: DateParts | null,
  onChange: (value: DateParts | null) => void,
  placeholder?: string,
  label?: string,
  class?: string,
};

// A day picked from a month calendar that opens under the field, with a button to clear it. Its calendar opens in a
// layer of its own, marked so a popover it sits in doesn't take a click on it for a click outside.
function DateField(props: DateFieldProps) {
  const [open, setOpen] = createSignal(false);
  const [place, setPlace] = createSignal({ left: 0, top: 0 });
  const text = createMemo(() => (props.value ? shownDate.format(utcDate(props.value)) : ""));
  let field!: HTMLDivElement;
  let calendar: HTMLDivElement | undefined;

  function toggle() {
    if (open()) {
      setOpen(false);
      return;
    }
    const rect = field.getBoundingClientRect();
    setPlace({ left: rect.left, top: rect.bottom + GAP });
    setOpen(true);
  }

  function pick(day: DateParts | null) {
    props.onChange(day);
    setOpen(false);
  }

  createEffect(open, isOpen => {
    if (!isOpen) return;
    // A press that starts a drag cancels its mousedown, so presses are watched with pointerdown.
    function onDown(event: PointerEvent) {
      const target = event.target;
      if (target instanceof Node && (calendar?.contains(target) || field.contains(target))) return;
      setOpen(false);
    }
    function onKey(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    }
    const close = () => setOpen(false);
    window.addEventListener("pointerdown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  });

  return (
    <>
      <div ref={field} class={[styles.Field, props.class ?? "", { [styles.Open]: open() }]}>
        <button type="button" class={styles.Main} aria-label={props.label} aria-haspopup="dialog" aria-expanded={open() ? "true" : "false"} onClick={toggle}>
          <Calendar size={14} class={styles.Icon} />
          <Show when={text()} fallback={<span class={styles.Placeholder}>{props.placeholder ?? "Pick a day"}</span>}>
            <span class={styles.Text}>{text()}</span>
          </Show>
        </button>
        <Show when={props.value}>
          <button type="button" class={styles.Clear} aria-label="Clear" ref={tooltip(() => "Clear")} onClick={() => pick(null)}>
            <X size={12} />
          </button>
        </Show>
      </div>
      <Show when={open()}>
        <Portal>
          <div
            ref={element => {
              calendar = element;
              keepInViewport(element);
            }}
            class={styles.Popover}
            role="dialog"
            data-keeps-popover=""
            style={{ left: `${place().left}px`, top: `${place().top}px` }}
          >
            <MonthCalendar class={styles.Calendar} selected={props.value} onPick={day => pick(day)} />
            <div class={styles.Footer}>
              <Button size="sm" variant="subtle" onClick={() => pick(today())}>Today</Button>
              <Show when={props.value}>
                <Button size="sm" variant="subtle" onClick={() => pick(null)}>Clear</Button>
              </Show>
            </div>
          </div>
        </Portal>
      </Show>
    </>
  );
}

export default DateField;
