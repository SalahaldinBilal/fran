import styles from "./JsonTree.module.scss";
import { For, Show, createMemo, createSignal, untrack } from "solid-js";
import { ChevronRight } from "@core/icons";
import { plural } from "@core/helpers";
import { JsonGroup, JsonItem, JsonNode, isGroup, previewJson } from "@core/helpers/jsonParts";

const PREVIEW_LENGTH = 90;
const OPEN_UP_TO = 12;
const PAGE = 100;

const SCALAR_CLASSES = { string: styles.String, number: styles.Number, word: styles.Word };

function Item(props: { item: JsonItem, inArray: boolean }) {
  const group = createMemo(() => (isGroup(props.item.value) && props.item.value.items.length > 0 ? props.item.value : null));
  return (
    <Show
      when={group()}
      fallback={
        <div class={styles.Leaf}>
          <span class={[styles.Label, { [styles.Index]: props.inArray }]}>{props.item.label}</span>
          <Value node={props.item.value} />
        </div>
      }
    >
      {node => <Branch node={node()} label={props.item.label} inArray={props.inArray} />}
    </Show>
  );
}

function Value(props: { node: JsonNode }) {
  const text = createMemo(() => previewJson(props.node, PREVIEW_LENGTH));
  const tone = createMemo(() => (isGroup(props.node) ? styles.Faint : SCALAR_CLASSES[props.node.kind]));
  return <span class={[styles.Value, tone()]}>{text()}</span>;
}

// A top-level branch has no label, and starts open when it's short.
function Branch(props: { node: JsonGroup, label?: string, inArray?: boolean }) {
  const [open, setOpen] = createSignal(untrack(() => props.label === undefined && props.node.items.length <= OPEN_UP_TO));
  const [count, setCount] = createSignal(PAGE);
  const shown = createMemo(() => props.node.items.slice(0, count()));
  const hidden = createMemo(() => props.node.items.length - shown().length);
  const size = createMemo(() => plural(props.node.items.length, props.node.kind === "object" ? "key" : "item"));
  const preview = createMemo(() => previewJson(props.node, PREVIEW_LENGTH));

  return (
    <div>
      <button class={styles.Toggle} aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(current => !current)}>
        <ChevronRight size={13} class={open() ? `${styles.Chevron} ${styles.Open}` : styles.Chevron} />
        <Show when={props.label !== undefined}>
          <span class={[styles.Label, { [styles.Index]: props.inArray ?? false }]}>{props.label}</span>
        </Show>
        <span class={styles.Preview}>{open() ? size() : preview()}</span>
      </button>
      <Show when={open()}>
        <div class={styles.Children}>
          <For each={shown()}>{item => <Item item={item} inArray={props.node.kind === "array"} />}</For>
          <Show when={hidden() > 0}>
            <button class={styles.More} onClick={() => setCount(current => current + PAGE)}>
              Show {Math.min(PAGE, hidden())} more of {hidden()}
            </button>
          </Show>
        </div>
      </Show>
    </div>
  );
}

function JsonTree(props: { node: JsonGroup }) {
  return (
    <Show when={props.node.items.length > 0} fallback={<Value node={props.node} />}>
      <Branch node={props.node} />
    </Show>
  );
}

export default JsonTree;
