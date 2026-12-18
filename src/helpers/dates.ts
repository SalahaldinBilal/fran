import { createSignal } from "solid-js";
import { DateFormats, DatePart } from "@core/types";
import { safeInvoke } from "./safeInvoke";

type Style = "shortDate" | "longDate" | "time" | "shortTime";

const [formats, setFormats] = createSignal<DateFormats | null>(null, { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) });

function loadFormats() {
  void safeInvoke("date_formats").then(found => setFormats(found));
}

loadFormats();
window.addEventListener("focus", loadFormats);

const BEFORE_LOADED: Record<Style, Intl.DateTimeFormatOptions> = {
  shortDate: { dateStyle: "short" },
  longDate: { dateStyle: "long" },
  time: { timeStyle: "medium" },
  shortTime: { timeStyle: "short" },
};

function fill(parts: DatePart[], names: DateFormats, date: Date, utc: boolean): string {
  const year = utc ? date.getUTCFullYear() : date.getFullYear();
  const month = utc ? date.getUTCMonth() : date.getMonth();
  const hours = utc ? date.getUTCHours() : date.getHours();
  const values = {
    year,
    shortYear: year % 100,
    month: month + 1,
    day: utc ? date.getUTCDate() : date.getDate(),
    hour12: hours % 12 || 12,
    hour24: hours,
    minute: utc ? date.getUTCMinutes() : date.getMinutes(),
    second: utc ? date.getUTCSeconds() : date.getSeconds(),
  };
  const weekday = utc ? date.getUTCDay() : date.getDay();
  return parts.map(part => {
    switch (part.kind) {
      case "text": return part.text;
      case "number": return String(values[part.field]).padStart(part.digits, "0");
      case "month": return (part.long ? (part.alone ? names.monthsAlone : names.months) : names.shortMonths)[month];
      case "weekday": return (part.long ? names.weekdays : names.shortWeekdays)[weekday];
      case "period": {
        const period = hours < 12 ? names.am : names.pm;
        return part.letter ? period.slice(0, 1) : period;
      }
    }
  }).join("");
}

function format(style: Style, at: number | Date, utc: boolean): string {
  const date = new Date(at);
  const shown = formats();
  if (!shown) return date.toLocaleString(undefined, { ...BEFORE_LOADED[style], timeZone: utc ? "UTC" : undefined });
  return fill(shown[style], shown, date, utc);
}

export function formatDate(at: number | Date, utc = false): string {
  return format("shortDate", at, utc);
}

export function formatLongDate(at: number | Date, utc = false): string {
  return format("longDate", at, utc);
}

export function formatTime(at: number | Date, seconds = true): string {
  return format(seconds ? "time" : "shortTime", at, false);
}

export function formatDateTime(at: number | Date): string {
  return `${formatDate(at)} ${formatTime(at, false)}`;
}

export function monthName(month: number): string {
  return formats()?.monthsAlone[month] ?? new Date(2024, month, 1).toLocaleString(undefined, { month: "long" });
}

export function shortWeekdayName(weekday: number): string {
  return formats()?.shortWeekdays[weekday] ?? new Date(2024, 0, 7 + weekday).toLocaleString(undefined, { weekday: "short" });
}
