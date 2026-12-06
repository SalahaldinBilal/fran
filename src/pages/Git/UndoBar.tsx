import styles from "./Git.module.scss";
import { Show, createMemo } from "solid-js";
import { makeEventListener } from "@solid-primitives/event-listener";
import { Redo2, Undo2 } from "@core/icons";
import useGitState from "@core/states/gitState";
import useWorkspaceState from "@core/states/workspaceState";
import useModalState from "@core/states/modalState";
import { IS_MAC } from "@core/helpers/platform";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";

const UNDO_KEYS = IS_MAC ? "Cmd+Z" : "Ctrl+Z";
const REDO_KEYS = IS_MAC ? "Cmd+Shift+Z" : "Ctrl+Shift+Z";

function typingIn(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName));
}

// Undo and Redo for the Git tab, naming what they take. Undo is the row, Redo a button at its end. With only something
// to redo, the row is Redo.
function UndoBar(props: { tabId: string }) {
  const git = useGitState;
  const tab = createMemo(() => git.tab(props.tabId));
  const undoLabel = createMemo(() => tab()?.status?.undo ?? null);
  const redoLabel = createMemo(() => tab()?.status?.redo ?? null);
  const working = createMemo(() => {
    const busy = tab()?.busy;
    return busy?.kind === "undo" ? busy.label : null;
  });
  const mainRedoes = createMemo(() => !undoLabel());
  const text = createMemo(() => working() ?? (mainRedoes() ? `Redo ${redoLabel()}` : `Undo ${undoLabel()}`));
  const disabled = createMemo(() => Boolean(tab()?.busy));
  const redoTip = createMemo(() => `Redo ${redoLabel()}, ${REDO_KEYS}`);
  const shown = createMemo(() => Boolean(undoLabel() || redoLabel()));
  const bothSides = createMemo(() => Boolean(undoLabel() && redoLabel()));
  const keys = createMemo(() => (mainRedoes() ? REDO_KEYS : UNDO_KEYS));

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
    <Show when={shown()}>
      <div class={styles.UndoBar}>
        <button type="button" class={styles.UndoMain} disabled={disabled()} onClick={() => void git.undo(props.tabId, mainRedoes())}>
          <Show when={working()} fallback={<Show when={mainRedoes()} fallback={<Undo2 size={14} />}><Redo2 size={14} /></Show>}>
            <Spinner size={14} />
          </Show>
          <span ref={fullTextTooltip(text)} class={styles.UndoText}>{text()}</span>
          <span class={styles.UndoKeys}>{keys()}</span>
        </button>
        <Show when={bothSides()}>
          <span class={styles.RedoButton}>
            <Button icon size="sm" tooltip={redoTip()} disabled={disabled()} onClick={() => void git.undo(props.tabId, true)}>
              <Redo2 size={14} />
            </Button>
          </span>
        </Show>
      </div>
    </Show>
  );
}

export default UndoBar;
