import styles from "./ColumnTip.module.scss";
import { For, Show } from "solid-js";
import { KeyRound, Link2, Table2 } from "@core/icons";
import { ColumnMeta } from "@core/types";
import { ForeignLink } from "@core/helpers/foreignKeys";

function ColumnTip(props: { column: ColumnMeta, links: ForeignLink[] }) {
  return (
    <div class={styles.Tip}>
      <div class={styles.Head}>
        <Show when={props.column.primaryKey}><KeyRound size={13} class={styles.KeyIcon} /></Show>
        <span class={styles.Name}>{props.column.name}</span>
      </div>
      <div class={styles.Facts}>
        <span class={styles.Type}>{props.column.typeName}</span>
        <Show when={props.column.primaryKey}><span class={styles.Fact}>Primary key</span></Show>
        <span class={styles.Fact}>{props.column.nullable ? "Can be NULL" : "NOT NULL"}</span>
      </div>
      <Show when={props.column.table}>
        {table => (
          <div class={styles.Rows}>
            <Table2 size={13} />
            <span class={styles.Label}>Table</span>
            <span class={styles.Path}>
              {table()}
              <Show when={props.column.sourceName && props.column.sourceName !== props.column.name}>
                <span class={styles.Dim}>.{props.column.sourceName}</span>
              </Show>
            </span>
            <For each={props.links}>
              {({ key }) => (
                <>
                  <Link2 size={13} />
                  <span class={styles.Label}>Links to</span>
                  <span class={styles.Path}>
                    <Show when={key.referencedDatabase !== props.column.database}>
                      <span class={styles.Dim}>{key.referencedDatabase}.</span>
                    </Show>
                    <span class={styles.Target}>{key.referencedTable}</span>
                    <span class={styles.Dim}>
                      {key.referencedColumns.length === 1 ? `.${key.referencedColumns[0]}` : ` (${key.referencedColumns.join(", ")})`}
                    </span>
                  </span>
                </>
              )}
            </For>
          </div>
        )}
      </Show>
    </div>
  );
}

export default ColumnTip;
