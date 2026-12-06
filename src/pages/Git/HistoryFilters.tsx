import styles from "./HistoryFilters.module.scss";
import { Show, createEffect, createMemo, untrack } from "solid-js";
import { JSX, Portal } from "@solidjs/web";
import { Calendar, Code, FileText, GitBranch, MessageSquare, User, X } from "@core/icons";
import useGitState, { emptyHistoryQuery, historyCut } from "@core/states/gitState";
import { HistoryQuery } from "@core/types";
import SegmentedControl from "@core/components/SegmentedControl/SegmentedControl";
import SuggestInput from "@core/components/SuggestInput/SuggestInput";
import Button from "@core/components/Button/Button";
import { tooltip } from "@core/components/Tooltip/Tooltip";
import DateField from "@core/components/DateField/DateField";
import { DateParts } from "@core/components/ResultGrid/views/temporal";
import CheckBox from "./CheckBox";

const GAP = 4;
const EDGE = 8;
const WIDTH = 340;
const MOST_AUTHORS = 200;
const DAY_SECONDS = 24 * 60 * 60;

// The local day a time falls on, as a chip says it.
function dayOf(seconds: number | null): string {
  if (seconds === null) return "";
  const date = new Date(seconds * 1000);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

function partsOf(seconds: number | null): DateParts | null {
  if (seconds === null) return null;
  const date = new Date(seconds * 1000);
  return { year: date.getFullYear(), month: date.getMonth() + 1, day: date.getDate() };
}

// The start of a local day, in seconds.
function startOf(day: DateParts): number {
  return Math.floor(new Date(day.year, day.month - 1, day.day).getTime() / 1000);
}

// A text field with a button that clears just that filter.
function Clearable(props: { shown: boolean, label: string, onClear: () => void, children: JSX.Element }) {
  return (
    <div class={styles.FieldBox}>
      {props.children}
      <Show when={props.shown}>
        <button type="button" class={styles.FieldClear} aria-label={`Clear ${props.label}`} ref={tooltip(() => `Clear ${props.label}`)} onClick={() => props.onClear()}>
          <X size={12} />
        </button>
      </Show>
    </div>
  );
}

// What the chips above the list say for each filter that's on, with what clearing it changes.
export function filterChips(query: HistoryQuery): { label: string, clear: Partial<HistoryQuery> }[] {
  const chips: { label: string, clear: Partial<HistoryQuery> }[] = [];
  if (query.allBranches) chips.push({ label: "All branches", clear: { allBranches: false } });
  if (query.author?.trim()) chips.push({ label: `Author: ${query.author.trim()}`, clear: { author: null } });
  if (query.since !== null && query.until !== null) chips.push({ label: `${dayOf(query.since)} to ${dayOf(query.until)}`, clear: { since: null, until: null } });
  else if (query.since !== null) chips.push({ label: `From ${dayOf(query.since)}`, clear: { since: null } });
  else if (query.until !== null) chips.push({ label: `Until ${dayOf(query.until)}`, clear: { until: null } });
  if (query.path?.trim()) chips.push({ label: query.path.trim(), clear: { path: null } });
  if (query.message?.trim()) chips.push({ label: `Message: ${query.message.trim()}`, clear: { message: null } });
  if (query.code?.text) chips.push({ label: `${query.code.regex ? "Changed lines match" : "Adds or removes"}: ${query.code.text}`, clear: { code: null } });
  if (query.lines) {
    const { from, to, path } = query.lines;
    chips.push({ label: from === to ? `Line ${from} of ${path}` : `Lines ${from} to ${to} of ${path}`, clear: { lines: null } });
  }
  return chips;
}

// Filters for History under the button next to its search. Text fields apply on Enter or when left.
function HistoryFilters(props: { tabId: string, anchor: HTMLElement, onClose: () => void }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const filter = createMemo(() => tab()?.historyFilter ?? emptyHistoryQuery());
  const authors = createMemo(() => {
    const seen = new Set<string>();
    for (const commit of tab()?.commits ?? []) {
      seen.add(commit.author);
      if (seen.size >= MOST_AUTHORS) break;
    }
    return [...seen].sort((a, b) => a.localeCompare(b));
  });
  let popover: HTMLDivElement | undefined;

  const place = untrack(() => props.anchor.getBoundingClientRect());
  const left = Math.max(EDGE, Math.min(place.right - WIDTH, window.innerWidth - EDGE - WIDTH));

  createEffect(() => true, () => {
    // A press that starts a drag cancels its mousedown, so presses are watched with pointerdown.
    function onDown(event: PointerEvent) {
      const target = event.target;
      if (!(target instanceof Element)) return;
      // The author field's suggestions open in a menu of their own, outside the popover.
      if (popover?.contains(target) || props.anchor.contains(target) || target.closest("[role=listbox], [data-keeps-popover]")) return;
      props.onClose();
    }
    function onKey(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      props.onClose();
    }
    const close = () => props.onClose();
    window.addEventListener("pointerdown", onDown, true);
    document.addEventListener("keydown", onKey);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  });

  function set(change: Partial<HistoryQuery>) {
    git.setHistoryFilter(props.tabId, change);
  }

  function text(value: string): string | null {
    return value.trim() || null;
  }

  function setCode(value: string) {
    const typed = value.trim();
    set({ code: typed ? { text: typed, regex: filter().code?.regex ?? false } : null });
  }

  function setRegex() {
    const code = filter().code;
    set({ code: { text: code?.text ?? "", regex: !(code?.regex ?? false) } });
  }

  const anyOn = createMemo(() => historyCut(filter()) || filter().allBranches || Boolean(filter().path));

  return (
    <Portal>
      <div ref={popover} class={styles.Popover} style={{ left: `${left}px`, top: `${place.bottom + GAP}px`, width: `${WIDTH}px` }}>
        <div class={styles.Head}>
          <span class={styles.Title}>Filter commits</span>
          <Show when={anyOn()}>
            <Button size="sm" variant="subtle" onClick={() => git.clearHistoryFilter(props.tabId)}>Clear</Button>
          </Show>
          <button type="button" class={styles.Close} aria-label="Close" ref={tooltip(() => "Close")} onClick={() => props.onClose()}>
            <X size={14} />
          </button>
        </div>
        <div class={styles.Body}>
          <div class={styles.Row}>
            <span class={styles.Label}><GitBranch size={13} />Branches</span>
            <SegmentedControl
              fill
              value={filter().allBranches}
              options={[{ value: false, label: "This branch" }, { value: true, label: "All branches" }]}
              onChange={allBranches => set({ allBranches })}
            />
          </div>
          <div class={styles.Row}>
            <span class={styles.Label}><User size={13} />Author</span>
            <Clearable shown={Boolean(filter().author)} label="author" onClear={() => set({ author: null })}>
              <SuggestInput class={styles.Field} value={filter().author ?? ""} suggestions={authors()} placeholder="Name or email" onCommit={value => set({ author: text(value) })} />
            </Clearable>
          </div>
          <div class={styles.Row}>
            <span class={styles.Label}><Calendar size={13} />Dates</span>
            <div class={styles.Dates}>
              <DateField label="From" placeholder="From" value={partsOf(filter().since)} onChange={day => set({ since: day ? startOf(day) : null })} />
              <span class={styles.To}>to</span>
              <DateField label="Until" placeholder="Until" value={partsOf(filter().until)} onChange={day => set({ until: day ? startOf(day) + DAY_SECONDS - 1 : null })} />
            </div>
          </div>
          <div class={styles.Row}>
            <span class={styles.Label}><FileText size={13} />Path</span>
            <Clearable shown={Boolean(filter().path)} label="path" onClear={() => set({ path: null, lines: null })}>
              <SuggestInput class={styles.Field} value={filter().path ?? ""} suggestions={[]} placeholder="A file or folder, like src/" onCommit={value => set({ path: text(value), lines: null })} />
            </Clearable>
          </div>
          <div class={styles.Row}>
            <span class={styles.Label}><MessageSquare size={13} />Message</span>
            <Clearable shown={Boolean(filter().message)} label="message" onClear={() => set({ message: null })}>
              <SuggestInput class={styles.Field} value={filter().message ?? ""} suggestions={[]} placeholder="Words in the message or its body" onCommit={value => set({ message: text(value) })} />
            </Clearable>
          </div>
          <div class={styles.Row}>
            <span class={styles.Label}><Code size={13} />Changed code</span>
            <Clearable shown={Boolean(filter().code?.text)} label="changed code" onClear={() => set({ code: null })}>
              <SuggestInput
                class={styles.Field}
                value={filter().code?.text ?? ""}
                suggestions={[]}
                placeholder={filter().code?.regex ? "A regular expression" : "Text a commit added or removed"}
                onCommit={setCode}
              />
            </Clearable>
          </div>
          <div class={styles.Option}>
            <CheckBox state={filter().code?.regex ? "all" : "none"} label="Regular expression" onToggle={setRegex} />
            <span>Regular expression, matched against changed lines</span>
          </div>
          <p class={styles.Note}>Changed code reads every change, so the list fills in as git finds commits.</p>
        </div>
      </div>
    </Portal>
  );
}

export default HistoryFilters;
