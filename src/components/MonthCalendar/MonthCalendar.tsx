import styles from "./MonthCalendar.module.scss";
import { For, createEffect, createMemo, createSignal, untrack } from "solid-js";
import { ChevronLeft, ChevronRight } from "@core/icons";
import Button from "../Button/Button";
import { DateParts, monthGrid, sameDate, shiftMonth, today, utcDate } from "../ResultGrid/views/temporal";

const monthTitle = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "long", timeZone: "UTC" });
const weekdayName = new Intl.DateTimeFormat(undefined, { weekday: "short", timeZone: "UTC" });
const WEEKDAYS = Array.from({ length: 7 }, (_, index) => weekdayName.format(utcDate({ year: 2024, month: 1, day: 1 + index })));

type MonthCalendarProps = {
  selected: DateParts | null,
  onPick: (day: DateParts) => void,
  editable?: boolean,
  class?: string,
};

// A month of days starting on Monday, with the picked day marked. It moves to the picked day's month when that changes.
function MonthCalendar(props: MonthCalendarProps) {
  const editable = createMemo(() => props.editable ?? true);
  const initial = untrack(() => props.selected ?? today());
  const [view, setView] = createSignal({ year: initial.year, month: initial.month });
  const days = createMemo(() => monthGrid(view().year, view().month));
  const todayDate = today();

  createEffect(() => props.selected, next => {
    if (next) setView({ year: next.year, month: next.month });
  }, { defer: true });

  function moveView(delta: number) {
    setView(shiftMonth(view().year, view().month, delta));
  }

  return (
    <div class={[styles.Calendar, props.class ?? "", { [styles.ReadOnly]: !editable() }]}>
      <div class={styles.Header}>
        <Button icon size="sm" tooltip="Previous month" onClick={() => moveView(-1)}>
          <ChevronLeft size={16} />
        </Button>
        <span class={styles.MonthTitle}>{monthTitle.format(utcDate({ ...view(), day: 1 }))}</span>
        <Button icon size="sm" tooltip="Next month" onClick={() => moveView(1)}>
          <ChevronRight size={16} />
        </Button>
      </div>
      <div class={styles.Weekdays}>
        <For each={WEEKDAYS}>{name => <span>{name}</span>}</For>
      </div>
      <div class={styles.Days}>
        <For each={days()}>
          {day => (
            <button
              type="button"
              class={[styles.Day, {
                [styles.Outside]: day.month !== view().month,
                [styles.Today]: sameDate(day, todayDate),
                [styles.SelectedDay]: sameDate(day, props.selected),
              }]}
              tabindex={editable() ? 0 : -1}
              onClick={() => {
                if (editable()) props.onPick(day);
              }}
            >
              {day.day}
            </button>
          )}
        </For>
      </div>
    </div>
  );
}

export default MonthCalendar;
