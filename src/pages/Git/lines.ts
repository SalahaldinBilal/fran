import useGitState from "@core/states/gitState";
import usePromptState from "@core/states/promptState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage, isAppError } from "@core/helpers/errors";
import { PickedLines } from "@core/types";

export function holds(ranges: [number, number][], line: number): boolean {
  return ranges.some(([start, end]) => line >= start && line < end);
}

// Puts lines of an open diff into the commit or leaves them out. The lines now left out, or null when it failed.
export async function pickLines(tabId: string, checkout: string, diff: number, lines: PickedLines, included: boolean): Promise<PickedLines | null> {
  const git = useGitState;
  try {
    const chosen = await safeInvoke("git_set_lines", { checkout, diff, lines, included });
    git.applyCounts(tabId, checkout, chosen.status);
    return chosen.off;
  } catch (error) {
    git.reportError(tabId, error);
    return null;
  }
}

// Copies of the file are kept for 30 days. Past the size limit, it asks before going on without one.
export async function discardLines(tabId: string, checkout: string, diff: number, lines: PickedLines) {
  const git = useGitState;
  const confirmed = await usePromptState.confirm({
    title: "Discard these lines?",
    message: "The picked lines go back to how they were. Fran keeps a copy of the file for 30 days.",
    confirmLabel: "Discard",
    danger: true,
  });
  if (!confirmed) return;
  try {
    await safeInvoke("git_apply_lines", { checkout, diff, lines, action: "discard", withoutCopy: false });
  } catch (error) {
    if (!isAppError(error) || error.detail.kind !== "git" || error.detail.problem !== "tooLarge") {
      git.reportError(tabId, error);
      return;
    }
    const goOn = await usePromptState.confirm({
      title: "Discard without a copy?",
      message: `${errorMessage(error)}. Discarding now keeps no copy of these lines.`,
      confirmLabel: "Discard",
      danger: true,
    });
    if (goOn) await safeInvoke("git_apply_lines", { checkout, diff, lines, action: "discard", withoutCopy: true }).catch(retryError => git.reportError(tabId, retryError));
  }
}
