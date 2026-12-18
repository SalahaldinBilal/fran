import { createMemo } from "solid-js";
import { makeEventListener } from "@solid-primitives/event-listener";
import { Redo2, Undo2 } from "@core/icons";
import useGitState from "@core/states/gitState";
import useWorkspaceState from "@core/states/workspaceState";
import useModalState from "@core/states/modalState";
import { IS_MAC } from "@core/helpers/platform";
import Button from "@core/components/Button/Button";

const UNDO_KEYS = IS_MAC ? "Cmd+Z" : "Ctrl+Z";
const REDO_KEYS = IS_MAC ? "Cmd+Shift+Z" : "Ctrl+Shift+Z";

function typingIn(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName));
}

function UndoButtons(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const undoLabel = createMemo(() => tab()?.status?.undo ?? null);
  const redoLabel = createMemo(() => tab()?.status?.redo ?? null);
  const busy = createMemo(() => Boolean(tab()?.busy));
  const undoOff = createMemo(() => busy() || !undoLabel());
  const redoOff = createMemo(() => busy() || !redoLabel());
  const undoTip = createMemo(() => (undoLabel() ? `Undo ${undoLabel()}, ${UNDO_KEYS}` : "Nothing to undo"));
  const redoTip = createMemo(() => (redoLabel() ? `Redo ${redoLabel()}, ${REDO_KEYS}` : "Nothing to redo"));

  makeEventListener(window, "keydown", event => {
    if (useWorkspaceState.store.activeGlobalTabId !== props.tabId || useModalState.anyOpen() || typingIn(event.target)) return;
    const modifier = IS_MAC ? event.metaKey : event.ctrlKey;
    if (!modifier || event.altKey) return;
    const key = event.key.toLowerCase();
    const redo = (key === "z" && event.shiftKey) || (!IS_MAC && key === "y" && !event.shiftKey);
    if (!redo && !(key === "z" && !event.shiftKey)) return;
    if (!(redo ? redoLabel() : undoLabel())) return;
    event.preventDefault();
    void git.undo(props.tabId, redo);
  });

  return (
    <>
      <Button icon size="sm" tooltip={undoTip()} disabled={undoOff()} onClick={() => void git.undo(props.tabId, false)}>
        <Undo2 size={15} />
      </Button>
      <Button icon size="sm" tooltip={redoTip()} disabled={redoOff()} onClick={() => void git.undo(props.tabId, true)}>
        <Redo2 size={15} />
      </Button>
    </>
  );
}

export default UndoButtons;
