import { safeInvoke } from "@core/helpers/safeInvoke";
import { DiffOptions, DiffPoint, DiffReveal, DiffRow, DiffShape, DiffSide, PickedLines } from "@core/types";

// Where an open diff's rows come from. The viewer only ever holds the ones near the screen.
export type DiffSource = {
  // How it was laid out when it was opened.
  options: DiffOptions,
  rows: (from: number, to: number) => Promise<DiffRow[]>,
  setOptions: (options: DiffOptions) => Promise<DiffShape>,
  reveal: (gap: number, reveal: DiffReveal) => Promise<DiffShape>,
  nextChange: (y: number, forward: boolean) => Promise<number | null>,
  lineTops: (lines: number[]) => Promise<(number | null)[]>,
  fold: (lines: [number, number][]) => Promise<DiffShape>,
  copy: (from: DiffPoint, to: DiffPoint | null, side: DiffSide) => Promise<string>,
  picks: (from: number, to: number, side: DiffSide | null) => Promise<PickedLines>,
  changePicks: (change: number) => Promise<PickedLines>,
  lines: (side: DiffSide, from: number, to: number) => Promise<ArrayBuffer>,
  close: () => Promise<void>,
};

export function openDiffSource(checkout: string, diff: number, options: DiffOptions): DiffSource {
  return {
    options,
    rows: (from, to) => safeInvoke("git_diff_rows", { checkout, diff, from, to }),
    setOptions: options => safeInvoke("git_diff_set_options", { checkout, diff, options }),
    reveal: (gap, reveal) => safeInvoke("git_diff_reveal", { checkout, diff, gap, reveal }),
    nextChange: (y, forward) => safeInvoke("git_diff_next_change", { checkout, diff, y, forward }),
    lineTops: lines => safeInvoke("git_diff_line_tops", { checkout, diff, lines }),
    fold: lines => safeInvoke("git_diff_fold", { checkout, diff, lines }),
    copy: (from, to, side) => safeInvoke("git_diff_copy", { checkout, diff, from, to, side }),
    picks: (from, to, side) => safeInvoke("git_diff_picks", { checkout, diff, from, to, side }),
    changePicks: change => safeInvoke("git_diff_change_picks", { checkout, diff, change }),
    lines: (side, from, to) => safeInvoke("git_diff_lines", { checkout, diff, side, from, to }),
    close: () => safeInvoke("git_diff_close", { checkout, diff }).then(() => undefined),
  };
}
