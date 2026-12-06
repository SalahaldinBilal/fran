import { LanguageDescription } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { Parser, Tree } from "@lezer/common";
import { highlightTree, tagHighlighter, tags } from "@lezer/highlight";
import { SYNTAX_CLASSES, SyntaxReply, SyntaxRequest } from "@core/helpers/git/syntaxTypes";

const LONGEST_PARSE_MS = 4000;
// A kept file is parsed a slice at a time, so pieces of other files are colored meanwhile.
const KEPT_PARSE_MS = 60_000;
const SLICE_MS = 20;
const KEPT_FILES = 2;

const highlighter = tagHighlighter([
  { tag: [tags.keyword, tags.modifier, tags.self, tags.operatorKeyword, tags.definitionKeyword, tags.bool, tags.null], class: "keyword" },
  { tag: [tags.controlKeyword, tags.moduleKeyword], class: "control" },
  { tag: [tags.string, tags.special(tags.string), tags.character, tags.attributeValue, tags.docString], class: "string" },
  { tag: tags.escape, class: "escape" },
  { tag: tags.regexp, class: "regexp" },
  { tag: [tags.number, tags.unit, tags.color], class: "number" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment, tags.docComment], class: "comment" },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName), tags.function(tags.definition(tags.variableName)), tags.macroName], class: "function" },
  { tag: [tags.typeName, tags.className, tags.namespace], class: "type" },
  { tag: [tags.variableName, tags.definition(tags.variableName), tags.labelName], class: "variable" },
  { tag: [tags.propertyName, tags.attributeName, tags.definition(tags.propertyName)], class: "property" },
  { tag: [tags.atom, tags.constant(tags.variableName)], class: "constant" },
  { tag: [tags.tagName, tags.heading], class: "tag" },
  { tag: [tags.meta, tags.annotation, tags.processingInstruction], class: "meta" },
  { tag: [tags.link, tags.url], class: "link" },
  { tag: tags.invalid, class: "invalid" },
]);

const parsers = new Map<string, Promise<Parser | null>>();

function parserFor(filename: string): Promise<Parser | null> {
  const name = filename.slice(filename.lastIndexOf("/") + 1);
  const found = LanguageDescription.matchFilename(languages, name);
  if (!found) return Promise.resolve(null);
  let parser = parsers.get(found.name);
  if (!parser) {
    parser = found.load().then(support => support.language.parser, () => null);
    parsers.set(found.name, parser);
  }
  return parser;
}

function parse(parser: Parser, text: string) {
  const parse = parser.startParse(text);
  const deadline = performance.now() + LONGEST_PARSE_MS;
  for (;;) {
    const tree = parse.advance();
    if (tree) return tree;
    if (performance.now() > deadline) parse.stopAt(parse.parsedPos);
  }
}

async function parseInSteps(parser: Parser, text: string): Promise<Tree> {
  const parse = parser.startParse(text);
  const deadline = performance.now() + KEPT_PARSE_MS;
  let slice = performance.now() + SLICE_MS;
  for (;;) {
    const tree = parse.advance();
    if (tree) return tree;
    if (performance.now() > deadline) parse.stopAt(parse.parsedPos);
    if (performance.now() > slice) {
      await new Promise(resolve => setTimeout(resolve, 0));
      slice = performance.now() + SLICE_MS;
    }
  }
}

type Kept = { text: string, tree: Tree, lineStarts: number[] };

const kept = new Map<string, Kept>();
// Files dropped while they were being parsed aren't kept once the parse is done.
const keeping = new Set<string>();

function decode(bytes: ArrayBuffer): { text: string, lineStarts: number[] } {
  // A byte order mark counts as a column, like it does in the rows.
  const text = new TextDecoder("utf-8", { ignoreBOM: true }).decode(bytes);
  const lineStarts = [0];
  for (let at = text.indexOf("\n"); at !== -1; at = text.indexOf("\n", at + 1)) lineStarts.push(at + 1);
  return { text, lineStarts };
}

// Three numbers per token: where it starts and ends in its line, and its class. `starts` is counted from `first`.
function tokensOf(id: number, { text, tree, lineStarts }: Kept, first: number, last: number): SyntaxReply {
  last = Math.min(last, lineStarts.length);
  first = Math.min(first, last);
  const end = last < lineStarts.length ? lineStarts[last] : text.length;
  const tokens: number[] = [];
  const starts = new Uint32Array(last - first + 1);
  let line = first;
  highlightTree(tree, highlighter, (from, to, classes) => {
    const kind = SYNTAX_CLASSES.findIndex(name => classes.split(" ", 1)[0] === name);
    if (kind === -1) return;
    from = Math.max(from, lineStarts[first]);
    to = Math.min(to, end);
    while (line + 1 < last && lineStarts[line + 1] <= from) starts[++line - first] = tokens.length / 3;
    let start = from;
    while (start < to) {
      const next = line + 1 < lineStarts.length ? lineStarts[line + 1] : text.length + 1;
      const stop = Math.min(to, next - 1);
      if (stop > start) tokens.push(start - lineStarts[line], stop - lineStarts[line], kind);
      if (to < next || line + 1 >= last) break;
      start = next;
      starts[++line - first] = tokens.length / 3;
    }
  }, lineStarts[first], end);
  while (line < last) starts[++line - first] = tokens.length / 3;
  return { id, starts, tokens: Uint32Array.from(tokens) };
}

function emptyReply(id: number, missing = false): SyntaxReply {
  return { id, starts: new Uint32Array(0), tokens: new Uint32Array(0), missing };
}

async function answer(request: Exclude<SyntaxRequest, { kind: "drop" }>): Promise<SyntaxReply> {
  if (request.kind === "lines") {
    const found = kept.get(request.key);
    return found ? tokensOf(request.id, found, request.first, request.last) : emptyReply(request.id, true);
  }
  const parser = await parserFor(request.filename);
  if (!parser) return emptyReply(request.id);
  const { text, lineStarts } = decode(request.bytes);
  if (request.kind === "color") return tokensOf(request.id, { text, lineStarts, tree: parse(parser, text) }, 0, lineStarts.length);

  keeping.add(request.key);
  const tree = await parseInSteps(parser, text);
  if (!keeping.delete(request.key)) return emptyReply(request.id, true);
  kept.set(request.key, { text, tree, lineStarts });
  while (kept.size > KEPT_FILES) kept.delete(kept.keys().next().value!);
  return emptyReply(request.id);
}

self.addEventListener("message", (event: MessageEvent<SyntaxRequest>) => {
  const request = event.data;
  if (request.kind === "drop") {
    kept.delete(request.key);
    keeping.delete(request.key);
    return;
  }
  void answer(request).catch(() => emptyReply(request.id)).then(reply => {
    self.postMessage(reply, { transfer: [reply.starts.buffer, reply.tokens.buffer] });
  });
});
