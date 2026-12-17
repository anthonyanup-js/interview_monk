import type { Platform } from "../types";

const MODIFIER_CODES = new Set([
  "AltLeft",
  "AltRight",
  "CapsLock",
  "ControlLeft",
  "ControlRight",
  "Fn",
  "FnLock",
  "MetaLeft",
  "MetaRight",
  "NumLock",
  "OSLeft",
  "OSRight",
  "ScrollLock",
  "ShiftLeft",
  "ShiftRight",
]);

export function isModifierCode(code: string): boolean {
  return MODIFIER_CODES.has(code);
}

export function isReloadShortcut(event: KeyboardEvent): boolean {
  if (event.key === "F5" || event.code === "F5") {
    return true;
  }
  const primary = event.ctrlKey || event.metaKey;
  if (!primary) {
    return false;
  }
  return event.code === "KeyR" || event.key.toLowerCase() === "r";
}

export function installKeyboardGuards(): void {
  window.addEventListener(
    "keydown",
    (event) => {
      if (!isReloadShortcut(event)) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
    },
    true,
  );

  window.addEventListener(
    "contextmenu",
    (event) => {
      const target = event.target;
      const editable =
        target instanceof HTMLElement &&
        (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable);
      if (!editable) {
        event.preventDefault();
      }
    },
    true,
  );
}

export function buildAccelerator(event: KeyboardEvent, platform: Platform): string | null {
  if (!event.code || event.code === "Unidentified" || isModifierCode(event.code)) {
    return null;
  }

  const isMac = platform === "macos";
  const modifiers: string[] = [];

  if (event.ctrlKey) {
    modifiers.push(isMac ? "Control" : "CommandOrControl");
  }
  if (event.metaKey) {
    modifiers.push(isMac ? "CommandOrControl" : "Super");
  }
  if (event.altKey) {
    modifiers.push("Alt");
  }
  if (event.shiftKey) {
    modifiers.push("Shift");
  }

  if (modifiers.length === 0) {
    return "";
  }

  return [...modifiers, event.code].join("+");
}
