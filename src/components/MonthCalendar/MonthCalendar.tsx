import styles from "./MonthCalendar.module.scss";
import { For, createEffect, createMemo, createSignal, untrack } from "solid-js";
import { ChevronLeft, ChevronRight } from "@core/icons";
import Button from "../Button/Button";
import { monthName, shortWeekdayName } from "@core/helpers/dates";
import { DateParts, monthGrid, sameDate, shiftMonth, today } from "../ResultGrid/views/temporal";

const MONDAY_FIRST = [1, 2, 3, 4, 5, 6, 0];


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
  const title = createMemo(() => `${monthName(view().month - 1)} ${view().year}`);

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
        <span class={styles.MonthTitle}>{title()}</span>
        <Button icon size="sm" tooltip="Next month" onClick={() => moveView(1)}>
          <ChevronRight size={16} />
        </Button>
      </div>
      <div class={styles.Weekdays}>
        <For each={MONDAY_FIRST}>{weekday => <span>{shortWeekdayName(weekday)}</span>}</For>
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
