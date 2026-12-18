export type DateField = "year" | "shortYear" | "month" | "day" | "hour12" | "hour24" | "minute" | "second";

export type DatePart =
  | { kind: "text", text: string }
  | { kind: "number", field: DateField, digits: number }
  | { kind: "month", long: boolean, alone: boolean }
  | { kind: "weekday", long: boolean }
  | { kind: "period", letter: boolean };

export type DateFormats = {
  shortDate: DatePart[],
  longDate: DatePart[],
  time: DatePart[],
  shortTime: DatePart[],
  months: string[],
  monthsAlone: string[],
  shortMonths: string[],
  weekdays: string[],
  shortWeekdays: string[],
  am: string,
  pm: string,
};
