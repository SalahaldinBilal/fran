import { onCleanup } from "solid-js";
import { BookPlus, ClipboardPaste, Copy, Scissors, TextSelect } from "@core/icons";
import useContextMenuState, { MenuItem } from "@core/states/contextMenuState";
import { pasteText } from "./clipboard";
import { safeInvoke } from "./safeInvoke";

const WORD = /[\p{L}\p{M}]+(?:['’][\p{L}\p{M}]+)*/gu;

type Word = { start: number, end: number, text: string };

function editableTarget(target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof HTMLElement)) return null;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) return target;
  const editor = target.closest<HTMLElement>(".cm-content");
  if (editor) return editor;
  const editable = target.closest<HTMLElement>("[contenteditable]");
  return editable?.isContentEditable ? editable : null;
}

function isWritable(element: HTMLElement): boolean {
  if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement) {
    return !element.readOnly && !element.disabled;
  }
  return element.isContentEditable;
}

function hasSelection(element: HTMLElement): boolean {
  if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement) {
    return element.selectionStart !== element.selectionEnd;
  }
  return (window.getSelection()?.toString() ?? "") !== "";
}

// The right-click puts the caret in the word, or selects it, before the menu opens.
function wordAtCaret(field: HTMLInputElement | HTMLTextAreaElement): Word | null {
  const start = field.selectionStart ?? 0;
  const end = field.selectionEnd ?? start;
  for (const match of field.value.matchAll(WORD)) {
    const word = { start: match.index, end: match.index + match[0].length, text: match[0] };
    if (word.start <= start && start <= word.end) return end === start || (word.start === start && word.end === end) ? word : null;
  }
  return null;
}

async function spellingItems(target: HTMLElement): Promise<MenuItem[]> {
  if (!(target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) || !target.spellcheck || !isWritable(target)) return [];
  const word = wordAtCaret(target);
  const suggestions = word ? await safeInvoke("spelling_suggestions", { word: word.text }).catch(() => null) : null;
  if (!word || !suggestions) return [];
  const { start, end, text: misspelled } = word;
  const field = target;

  function replace(text: string) {
    field.focus();
    field.setSelectionRange(start, end);
    document.execCommand("insertText", false, text);
  }

  async function addWord() {
    await safeInvoke("spelling_add", { word: misspelled }).catch(() => undefined);
    // Turning the checking off and on makes the webview check the field again, so the word loses its underline.
    field.spellcheck = false;
    requestAnimationFrame(() => field.spellcheck = true);
  }

  const fixes: MenuItem[] = suggestions.length > 0
    ? suggestions.map(text => ({ label: text, onSelect: () => replace(text) }))
    : [{ label: "No suggestions", disabled: true }];
  return [...fixes, { label: "Add to dictionary", icon: BookPlus, onSelect: () => void addWord() }, { separator: true }];
}

// The webview's own menu (reload, inspect) never shows. Text fields get a plain edit menu instead.
export function installGlobalContextMenu() {
  const { openContextMenu } = useContextMenuState;

  async function onContextMenu(event: MouseEvent) {
    if (event.defaultPrevented) return;
    event.preventDefault();

    const target = editableTarget(event.target);
    if (!target) return;

    const writable = isWritable(target);
    const selected = hasSelection(target);
    const spelling = await spellingItems(target);

    openContextMenu(event, [
      ...spelling,
      { label: "Cut", icon: Scissors, hint: "Ctrl+X", disabled: !writable || !selected, onSelect: () => document.execCommand("cut") },
      { label: "Copy", icon: Copy, hint: "Ctrl+C", disabled: !selected, onSelect: () => document.execCommand("copy") },
      {
        label: "Paste",
        icon: ClipboardPaste,
        hint: "Ctrl+V",
        disabled: !writable,
        onSelect: async () => {
          const text = await pasteText();
          if (text) {
            target.focus();
            document.execCommand("insertText", false, text);
          }
        },
      },
      { separator: true },
      { label: "Select all", icon: TextSelect, hint: "Ctrl+A", onSelect: () => {
        target.focus();
        document.execCommand("selectAll");
      } },
    ]);
  }

  document.addEventListener("contextmenu", onContextMenu);
  onCleanup(() => document.removeEventListener("contextmenu", onContextMenu));
}
