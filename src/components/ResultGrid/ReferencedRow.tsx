import styles from "./ReferencedRow.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo } from "solid-js";
import { JSX, Portal } from "@solidjs/web";
import { CircleAlert, Maximize2, X } from "@core/icons";
import { ResultSet } from "@core/types";
import { Reference } from "@core/helpers/foreignKeys";
import { createLoader } from "@core/helpers/createLoader";
import { errorMessage } from "@core/helpers/errors";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { keepInViewport } from "@core/helpers/viewport";
import { ReferenceView } from "@core/states/settingsState";
import Button from "../Button/Button";
import Modal from "../Modal/Modal";
import Spinner from "../Spinner/Spinner";
import FieldValue from "./FieldValue";

// `anchor` is the cell's place on screen, for the popover.
export type ShownReference = { reference: Reference, view: ReferenceView, anchor: DOMRect };

export type ReferencedRowProps = {
  sessionId?: string,
  shown: ShownReference | null,
  onExpand: () => void,
  onClose: () => void,
};

const GAP = 4;
const EDGE = 12;
const MAX_HEIGHT = 460;

function Fields(props: { set: ResultSet }) {
  return (
    <div class={styles.Fields}>
      <For each={props.set.columns}>
        {(column, index) => (
          <div class={styles.Field}>
            <div class={styles.Name}>{column.name}</div>
            <div class={styles.Type}>{column.typeName}</div>
            <div class={styles.Value}>
              <FieldValue column={column} value={props.set.rows[0]?.[index()] ?? null} />
            </div>
          </div>
        )}
      </For>
    </div>
  );
}

function ReferencedRow(props: ReferencedRowProps) {
  const reference = createMemo(() => props.shown?.reference ?? null);
  const [row] = createLoader(reference, target => safeInvoke("get_referenced_row", {
    sessionId: props.sessionId ?? "",
    database: target.database,
    table: target.table,
    key: target.key,
  }));

  const inPopover = createMemo(() => (props.shown?.view === "popover" ? props.shown : null));
  const inDialog = createMemo(() => props.shown?.view === "dialog");
  const condition = createMemo(() => (reference()?.key ?? []).map(part => `${part.column} = ${part.value}`).join(", "));
  const subtitle = createMemo(() => {
    const target = reference();
    return target ? `${condition()}, from ${target.from}` : "";
  });

  // It's placed against the window, so anything that moves the cell closes it.
  createEffect(inPopover, popover => {
    if (!popover) return;

    function inside(event: Event): boolean {
      return event.target instanceof Element && event.target.closest(`.${styles.Popover}`) !== null;
    }
    function closeOutside(event: Event) {
      if (!inside(event)) props.onClose();
    }
    function onKeyDown(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      props.onClose();
    }

    // A press that starts a drag cancels its mousedown, so presses are watched with pointerdown.
    window.addEventListener("pointerdown", closeOutside, { capture: true });
    window.addEventListener("scroll", closeOutside, { capture: true });
    window.addEventListener("resize", closeOutside);
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => {
      window.removeEventListener("pointerdown", closeOutside, { capture: true });
      window.removeEventListener("scroll", closeOutside, { capture: true });
      window.removeEventListener("resize", closeOutside);
      window.removeEventListener("keydown", onKeyDown, { capture: true });
    };
  });

  function place(anchor: DOMRect): JSX.CSSProperties {
    const below = window.innerHeight - anchor.bottom - GAP - EDGE;
    const above = anchor.top - GAP - EDGE;
    const upwards = below < MAX_HEIGHT && above > below;
    return {
      left: `${anchor.left}px`,
      "max-height": `${Math.min(MAX_HEIGHT, upwards ? above : below)}px`,
      ...(upwards ? { bottom: `${window.innerHeight - anchor.top + GAP}px` } : { top: `${anchor.bottom + GAP}px` }),
    };
  }

  function content() {
    return (
      <Switch>
        <Match when={row.loading}>
          <div class={styles.Center}><Spinner size={16} /></div>
        </Match>
        <Match when={row.error}>
          <div class={`${styles.Center} ${styles.Error}`}>
            <CircleAlert size={14} />
            <span>{errorMessage(row.error)}</span>
          </div>
        </Match>
        <Match when={row()?.rows.length === 0}>
          <div class={styles.Center}>
            <span>
              No row in {reference()?.table} has {condition()}. One added in a transaction that isn't committed yet can't be seen here.
            </span>
          </div>
        </Match>
        <Match when={row()}>
          {set => <Fields set={set()} />}
        </Match>
      </Switch>
    );
  }

  return (
    <>
      <Show when={inPopover()} keyed>
        {popover => (
          <Portal>
            <div
              ref={element => keepInViewport(element)}
              role="dialog"
              aria-label={popover.reference.table}
              class={styles.Popover}
              style={place(popover.anchor)}
            >
              <div class={styles.Header}>
                <div class={styles.Titles}>
                  <div class={styles.Title}>{popover.reference.table}</div>
                  <div class={styles.Subtitle}>{subtitle()}</div>
                </div>
                <Button icon size="sm" tooltip="Open in a dialog" onClick={() => props.onExpand()}>
                  <Maximize2 size={13} />
                </Button>
                <Button icon size="sm" tooltip="Close" onClick={() => props.onClose()}>
                  <X size={14} />
                </Button>
              </div>
              <div class={styles.Scroll}>{content()}</div>
            </div>
          </Portal>
        )}
      </Show>
      <Modal
        show={inDialog()}
        onHide={() => props.onClose()}
        title={reference()?.table}
        subtitle={subtitle()}
        width={720}
        footer={<Button variant="primary" onClick={() => props.onClose()}>Close</Button>}
      >
        <div class={styles.Dialog}>{content()}</div>
      </Modal>
    </>
  );
}

export default ReferencedRow;
