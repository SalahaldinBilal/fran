import { TileNode, leaf, split } from "./tiling";

export const HOME_PANELS = ["databases", "hosts", "recent", "repositories", "forwards", "snippets", "vpn"] as const;

export type HomePanelId = typeof HOME_PANELS[number];

export function isHomePanel(panel: string): panel is HomePanelId {
  return (HOME_PANELS as readonly string[]).includes(panel);
}

// What you open on the left, what you opened lately on the right, repositories and VPNs under it. Port forwards and
// snippets are in the Panels menu. A panel whose part is off is hidden, and the others take its space.
export function defaultHomeLayout(): TileNode {
  const lower = split("col", leaf("repositories"), leaf("vpn"), 0.5);
  return split("row", split("col", leaf("databases"), leaf("hosts"), 0.58), split("col", leaf("recent"), lower, 0.45), 0.72);
}

function shape(node: TileNode): string {
  return node.type === "panel" ? node.panel : `${node.dir}(${shape(node.a)},${shape(node.b)})`;
}

// Earlier defaults as read today, with the Open now panel already dropped and ratios ignored.
// A layout still shaped like one of them was never arranged by hand.
const OLD_DEFAULTS = [
  "row(col(databases,col(hosts,recent)),col(forwards,snippets))",
  "row(col(databases,hosts),recent)",
  "row(col(databases,hosts),col(recent,vpn))",
];

export function isOldDefaultLayout(node: TileNode): boolean {
  return OLD_DEFAULTS.includes(shape(node));
}
