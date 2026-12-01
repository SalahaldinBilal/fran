import styles from "./FieldValue.module.scss";
import { For, Match, Switch, createMemo } from "solid-js";
import { ColumnMeta } from "@core/types";
import { JsonGroup, isGroup, readJson } from "@core/helpers/jsonParts";
import { looksLikeJson } from "@core/helpers/values";
import JsonTree from "./JsonTree";

// Longer JSON stays plain text, since reading it would hold up the window.
const JSON_LIMIT = 1_000_000;

type Shown =
  | { kind: "null" }
  | { kind: "empty" }
  | { kind: "choices", choices: string[] }
  | { kind: "json", node: JsonGroup }
  | { kind: "plain", text: string, tone: string };

function toneOf(column: ColumnMeta): string {
  switch (column.category) {
    case "integer":
    case "decimal":
    case "float":
    case "bit":
      return styles.Number;
    case "boolean":
      return styles.Boolean;
    case "binary":
    case "spatial":
      return styles.Binary;
    case "temporal":
      return styles.Temporal;
    default:
      return "";
  }
}

function shownValue(column: ColumnMeta, value: string | null): Shown {
  if (value === null) return { kind: "null" };
  if (value === "") return { kind: "empty" };
  if (column.hasChoices) return { kind: "choices", choices: column.typeName.toUpperCase().startsWith("SET") ? value.split(",") : [value] };
  const mayBeJson = column.category === "json" || column.category === "text" || column.category === "other";
  if (mayBeJson && value.length <= JSON_LIMIT && looksLikeJson(value)) {
    const node = readJson(value);
    if (isGroup(node)) return { kind: "json", node };
  }
  return { kind: "plain", text: value, tone: toneOf(column) };
}

function FieldValue(props: { column: ColumnMeta, value: string | null }) {
  const shown = createMemo(() => shownValue(props.column, props.value));
  const plain = createMemo(() => {
    const current = shown();
    return current.kind === "plain" ? current : null;
  });
  const choices = createMemo(() => {
    const current = shown();
    return current.kind === "choices" ? current.choices : null;
  });
  const json = createMemo(() => {
    const current = shown();
    return current.kind === "json" ? current.node : null;
  });

  return (
    <Switch>
      <Match when={shown().kind === "null"}><span class={styles.Faint}>NULL</span></Match>
      <Match when={shown().kind === "empty"}><span class={styles.Faint}>empty</span></Match>
      <Match when={choices()}>
        {list => (
          <span class={styles.Choices}>
            <For each={list()}>{choice => <span class={styles.Choice}>{choice}</span>}</For>
          </span>
        )}
      </Match>
      <Match when={json()}>{node => <JsonTree node={node()} />}</Match>
      <Match when={plain()}>
        {current => <span class={[styles.Plain, current().tone]}>{current().text}</span>}
      </Match>
    </Switch>
  );
}

export default FieldValue;
