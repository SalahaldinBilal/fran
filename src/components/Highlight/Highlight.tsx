import styles from "./Highlight.module.scss";
import { createMemo } from "solid-js";
import { fuzzyMatch } from "@core/helpers/fuzzy";

export type HighlightProps = {
  text: string,
  query: string,
  // Where `text` starts in the string that was matched, in characters, for a part of a longer one like a file name in a path.
  offset?: number,
  // The whole string that was matched. Defaults to `text`.
  matched?: string,
};

// Text with the letters the search matched marked.
function Highlight(props: HighlightProps) {
  const parts = createMemo(() => {
    const whole = props.matched ?? props.text;
    const offset = props.offset ?? 0;
    const found = props.query ? fuzzyMatch(props.query, whole) : null;
    const marked = new Set((found?.positions ?? []).map(position => position - offset));
    // Positions count characters, so the text is walked the same way.
    const out: { text: string, mark: boolean }[] = [];
    Array.from(props.text).forEach((character, index) => {
      const mark = marked.has(index);
      const last = out[out.length - 1];
      if (last && last.mark === mark) last.text += character;
      else out.push({ text: character, mark });
    });
    return out;
  });

  return <>{parts().map(part => (part.mark ? <mark class={styles.Mark}>{part.text}</mark> : part.text))}</>;
}

export default Highlight;
