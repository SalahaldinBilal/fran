export type JsonScalar = { kind: "string" | "number" | "word", text: string };
export type JsonGroup = { kind: "object" | "array", items: JsonItem[] };
export type JsonItem = { label: string, value: JsonNode };
export type JsonNode = JsonScalar | JsonGroup;

const TOKENS = /"(?:[^"\\]|\\.)*"|[{}[\]:,]|[^\s{}[\]:,"]+/g;

export function isGroup(node: JsonNode): node is JsonGroup {
  return node.kind === "object" || node.kind === "array";
}

// Strings are unescaped, other values stay as written, since JSON.parse would round big numbers and drop repeated keys.
function read(tokens: string[], at: { index: number }): JsonNode {
  const token = tokens[at.index++] ?? "";
  if (token.startsWith('"')) return { kind: "string", text: JSON.parse(token) as string };
  if (token !== "{" && token !== "[") return { kind: /^-?\d/.test(token) ? "number" : "word", text: token };

  const kind = token === "{" ? "object" : "array";
  const close = token === "{" ? "}" : "]";
  const items: JsonItem[] = [];
  while (at.index < tokens.length && tokens[at.index] !== close) {
    if (tokens[at.index] === ",") {
      at.index++;
      continue;
    }
    let label = String(items.length);
    if (kind === "object") {
      label = JSON.parse(tokens[at.index]) as string;
      at.index += 2;
    }
    items.push({ label, value: read(tokens, at) });
  }
  at.index++;
  return { kind, items };
}

// `text` has to be valid JSON.
export function readJson(text: string): JsonNode {
  return read(text.match(TOKENS) ?? [], { index: 0 });
}

// One line of what's inside, cut off at about `limit` characters.
export function previewJson(node: JsonNode, limit: number): string {
  if (!isGroup(node)) return node.text;
  let inside = "";
  for (const { label, value } of node.items) {
    if (inside.length > limit) break;
    const shown = previewJson(value, limit - inside.length);
    inside += `${inside ? ", " : ""}${node.kind === "object" ? `${label}: ${shown}` : shown}`;
  }
  const cut = inside.length > limit ? `${inside.slice(0, limit)}...` : inside;
  return node.kind === "object" ? `{${cut}}` : `[${cut}]`;
}
