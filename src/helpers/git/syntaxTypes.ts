// A token's class is its place in this list.
export const SYNTAX_CLASSES = ["keyword", "control", "string", "escape", "regexp", "number", "comment", "function", "type", "variable", "property", "constant", "tag", "meta", "link", "invalid"] as const;

export type SyntaxClass = typeof SYNTAX_CLASSES[number];

export type SyntaxRequest =
  // Colors these bytes on their own.
  | { kind: "color", id: number, filename: string, bytes: ArrayBuffer }
  // Parses a whole large file in steps and keeps it under `key`, answered once it's done.
  | { kind: "keep", id: number, key: string, filename: string, bytes: ArrayBuffer }
  // Colors some lines of a kept file, so they continue from the ones before them.
  | { kind: "lines", id: number, key: string, first: number, last: number }
  | { kind: "drop", key: string };

// `starts` says where each line's tokens start, counted in tokens. Empty when the language isn't known. `missing` when
// a kept file isn't kept anymore.
export type SyntaxReply = { id: number, starts: Uint32Array, tokens: Uint32Array, missing?: boolean };
