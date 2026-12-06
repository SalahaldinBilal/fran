import { createRoot, createSignal } from "solid-js";
import { LucideIcon } from "@core/icons";
import { Position } from "@core/types";

export type MenuAction = {
  label: string,
  icon?: LucideIcon,
  hint?: string,
  danger?: boolean,
  // A function keeps it current while the menu is open.
  disabled?: boolean | (() => boolean),
  onSelect?: (event: MouseEvent) => void,
  children?: MenuItem[],
};

export type MenuItem = MenuAction | { separator: true };

export function isDisabled(item: MenuAction): boolean {
  return typeof item.disabled === "function" ? item.disabled() : item.disabled ?? false;
}

type OpenMenu = { position: Position, items: MenuItem[] };

export function isSeparator(item: MenuItem): item is { separator: true } {
  return "separator" in item;
}

function useContextMenuStateInner() {
  const [menu, setMenu] = createSignal<OpenMenu | null>(null);

  function openContextMenu(event: MouseEvent, items: MenuItem[]) {
    event.preventDefault();
    event.stopPropagation();
    setMenu({ position: { x: event.clientX, y: event.clientY }, items });
  }

  function openMenuAt(position: Position, items: MenuItem[]) {
    setMenu({ position, items });
  }

  function closeContextMenu() {
    setMenu(null);
  }

  return { menu, openContextMenu, openMenuAt, closeContextMenu };
}

const useContextMenuState = createRoot(useContextMenuStateInner);
export default useContextMenuState;
