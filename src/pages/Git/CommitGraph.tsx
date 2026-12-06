import styles from "./Git.module.scss";
import { For, createMemo } from "solid-js";
import { GraphRow } from "@core/types";

const LANE_WIDTH = 14;
const NARROWEST_LANE = 4;
// Room the graph takes before its lanes get narrower, so the subject keeps its room with many branches open.
const MOST_WIDTH = 112;
// Past this many lanes even the narrowest don't fit, and the rest are cut.
export const MOST_LANES = Math.floor(MOST_WIDTH / NARROWEST_LANE);
const HUES = [212, 145, 35, 280, 0, 180, 320, 90];

export function laneColor(color: number): string {
  return `hsl(${HUES[color % HUES.length]} 62% 62%)`;
}

export function laneWidth(lanes: number): number {
  return Math.max(NARROWEST_LANE, Math.min(LANE_WIDTH, Math.floor(MOST_WIDTH / Math.max(lanes, 1))));
}

function lineKey(line: [number, number, number]): string {
  return line.join(",");
}

function columnsIn(graph: GraphRow): number {
  let widest = graph.node;
  for (const [from, to] of graph.up) widest = Math.max(widest, from, to);
  for (const [from, to] of graph.down) widest = Math.max(widest, from, to);
  return widest + 1;
}

// One row of the commit graph: the lines through it and the commit's dot. Lanes are as wide in every row so lines
// meet, but the row only takes the columns it uses.
function CommitGraph(props: { graph: GraphRow, lanes: number, height: number, merge: boolean }) {
  const lane = createMemo(() => laneWidth(props.lanes));
  const middle = createMemo(() => props.height / 2);
  const width = createMemo(() => Math.min(columnsIn(props.graph), MOST_LANES) * lane());
  const radius = createMemo(() => Math.min(4, lane() / 2 - 0.5));

  function x(column: number): number {
    return column * lane() + lane() / 2;
  }

  // A line from one column to another over half a row, curving when it changes column.
  function path(from: number, to: number, top: number, bottom: number): string {
    if (from === to) return `M ${x(from)} ${top} L ${x(to)} ${bottom}`;
    const half = (top + bottom) / 2;
    return `M ${x(from)} ${top} C ${x(from)} ${half} ${x(to)} ${half} ${x(to)} ${bottom}`;
  }

  return (
    <svg class={styles.Graph} width={width()} height={props.height} viewBox={`0 0 ${width()} ${props.height}`} aria-hidden="true">
      {/* Keyed by what a line is, since a list read again brings new arrays for the same lines. */}
      <For each={props.graph.up} keyed={lineKey}>
        {line => <path d={path(line()[0], line()[1], 0, middle())} stroke={laneColor(line()[2])} />}
      </For>
      <For each={props.graph.down} keyed={lineKey}>
        {line => <path d={path(line()[0], line()[1], middle(), props.height)} stroke={laneColor(line()[2])} />}
      </For>
      <circle
        class={props.merge ? styles.GraphMerge : styles.GraphNode}
        cx={x(props.graph.node)}
        cy={middle()}
        r={props.merge ? radius() - 0.5 : radius()}
        stroke={laneColor(props.graph.color)}
        fill={props.merge ? "var(--bg)" : laneColor(props.graph.color)}
      />
    </svg>
  );
}

export default CommitGraph;
