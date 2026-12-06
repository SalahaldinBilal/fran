import { EditorView } from "@codemirror/view";
import { HighlightStyle } from "@codemirror/language";
import { tags } from "@lezer/highlight";

export const editorTheme = EditorView.theme({
  "&": {
    height: "100%",
    color: "var(--syntax-text)",
    backgroundColor: "var(--bg)",
    fontSize: "13px",
  },
  "&.cm-focused": {
    outline: "none",
  },
  ".cm-scroller": {
    fontFamily: "var(--font-mono)",
    lineHeight: "1.6",
  },
  ".cm-content": {
    padding: "6px 0",
    caretColor: "var(--text-strong)",
  },
  ".cm-cursor, .cm-dropCursor": {
    borderLeftColor: "var(--text-strong)",
    borderLeftWidth: "2px",
  },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
    backgroundColor: "#214283",
  },
  // Translucent because the selection layer is drawn underneath the lines.
  ".cm-activeLine": {
    backgroundColor: "rgb(255 255 255 / 6%)",
  },
  ".cm-activeStatement": {
    backgroundColor: "rgb(74 134 240 / 8%)",
  },
  ".cm-activeStatement.cm-activeLine": {
    backgroundColor: "rgb(74 134 240 / 14%)",
  },
  ".cm-selectionMatch": {
    backgroundColor: "#373b39",
  },
  "&.cm-focused .cm-matchingBracket": {
    backgroundColor: "#43454a",
    color: "var(--text-strong)",
  },
  ".cm-gutters": {
    backgroundColor: "var(--bg)",
    color: "var(--text-faint)",
    border: "none",
  },
  ".cm-lineNumbers .cm-gutterElement": {
    padding: "0 10px 0 14px",
    minWidth: "40px",
  },
  ".cm-activeLineGutter": {
    backgroundColor: "transparent",
    color: "var(--text-muted)",
  },
  ".cm-foldGutter .cm-gutterElement": {
    color: "var(--text-faint)",
  },
  ".cm-tooltip": {
    border: "1px solid var(--border-strong)",
    borderRadius: "var(--radius-md)",
    backgroundColor: "var(--surface-raised)",
    boxShadow: "var(--shadow-float)",
    overflow: "hidden",
  },
  ".cm-tooltip-autocomplete > ul": {
    fontFamily: "var(--font-mono)",
    fontSize: "12px",
    maxHeight: "260px",
  },
  ".cm-tooltip-autocomplete > ul > li": {
    padding: "3px 10px 3px 6px",
  },
  ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
    backgroundColor: "var(--accent)",
    color: "#fff",
  },
  ".cm-completionDetail": {
    color: "var(--text-faint)",
    fontStyle: "normal",
  },
  ".cm-lintRange-error": {
    backgroundImage: "none",
    textDecoration: "underline wavy var(--danger)",
    textDecorationSkipInk: "none",
    textUnderlineOffset: "3px",
  },
  ".cm-tooltip-hover, .cm-tooltip-autocomplete": {
    animation: "editor-tooltip-in var(--duration) var(--ease)",
  },
  ".cm-tooltip.cm-tooltip-leaving": {
    animation: "editor-tooltip-out var(--duration-fast) var(--ease) forwards",
    pointerEvents: "none",
  },
  ".cm-tooltip-lint": {
    padding: "0",
  },
  ".cm-diagnostic": {
    padding: "5px 9px",
    fontFamily: "var(--font-sans)",
    fontSize: "12px",
  },
  ".cm-diagnostic-error": {
    borderLeft: "3px solid var(--danger)",
  },
  ".cm-panels": {
    backgroundColor: "var(--surface)",
    color: "var(--text)",
  },
  ".cm-panels.cm-panels-bottom": {
    borderTop: "1px solid var(--border)",
  },
  ".cm-searchMatch": {
    backgroundColor: "rgb(240 180 76 / 25%)",
  },
  ".cm-searchMatch.cm-searchMatch-selected": {
    backgroundColor: "rgb(240 180 76 / 45%)",
  },
  ".cm-textfield": {
    backgroundColor: "var(--control)",
    border: "1px solid var(--control-border)",
    borderRadius: "var(--radius-sm)",
    color: "var(--text-strong)",
  },
  ".cm-button": {
    backgroundImage: "none",
    backgroundColor: "var(--control)",
    border: "1px solid var(--control-border)",
    borderRadius: "var(--radius-sm)",
    color: "var(--text)",
  },
}, { dark: true });

export const highlightStyle = HighlightStyle.define([
  { tag: [tags.keyword, tags.modifier, tags.self, tags.operatorKeyword, tags.definitionKeyword, tags.bool, tags.null], color: "var(--syntax-keyword)" },
  { tag: [tags.controlKeyword, tags.moduleKeyword], color: "var(--syntax-control)" },
  { tag: [tags.typeName, tags.standard(tags.name)], color: "var(--syntax-keyword)" },
  { tag: [tags.className, tags.namespace], color: "var(--syntax-type)" },
  { tag: [tags.string, tags.special(tags.string), tags.character, tags.attributeValue, tags.docString, tags.quote], color: "var(--syntax-string)" },
  { tag: tags.escape, color: "var(--syntax-escape)" },
  { tag: tags.regexp, color: "var(--syntax-regexp)" },
  { tag: [tags.number, tags.unit, tags.color], color: "var(--syntax-number)" },
  { tag: [tags.lineComment, tags.blockComment, tags.comment, tags.docComment], color: "var(--syntax-comment)" },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName), tags.function(tags.definition(tags.variableName)), tags.macroName], color: "var(--syntax-function)" },
  { tag: [tags.operator, tags.punctuation, tags.bracket], color: "var(--syntax-text)" },
  { tag: [tags.special(tags.name), tags.propertyName, tags.attributeName, tags.definition(tags.propertyName)], color: "var(--syntax-variable)" },
  { tag: [tags.atom, tags.constant(tags.variableName)], color: "var(--syntax-constant)" },
  { tag: [tags.tagName, tags.heading], color: "var(--syntax-tag)" },
  { tag: [tags.link, tags.url], color: "var(--syntax-link)", textDecoration: "underline" },
  { tag: tags.name, color: "var(--syntax-text)" },
  { tag: tags.invalid, color: "var(--danger)" },
]);
