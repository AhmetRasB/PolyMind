import {
  COMMAND_PALETTE_SHORTCUT,
  COMMAND_PALETTE_SHORTCUTS,
  isApplePlatform,
  matchesKeyboardShortcut,
  resolveAsciiShortcutKey,
  type KeyboardShortcutDefinition,
  type KeyboardShortcutModifier,
} from "../../../src/shared/keyboard-shortcuts.ts";
import { isNativeWebChromeHost } from "../app/native-web-chrome.ts";
import { getLocale } from "./reactive/i18n.ts";

export { isApplePlatform } from "../../../src/shared/keyboard-shortcuts.ts";

export const KEYBOARD_SHORTCUT_COMBOS = {
  commandPalette: COMMAND_PALETTE_SHORTCUT,
  newSession: { modifiers: ["mod", "shift"], key: "o", platformSpecific: true },
  nativeNewSession: { modifiers: ["mod"], key: "n", platformSpecific: true },
  archiveSession: { modifiers: ["mod", "shift"], key: "a", platformSpecific: true },
  keyboardShortcuts: { modifiers: ["mod"], key: "/" },
  toggleSidebar: { modifiers: ["mod"], key: "b", platformSpecific: true },
  debugOverlay: { modifiers: ["mod", "shift"], key: "d" },
  appearanceSettings: { modifiers: ["mod", "shift"], key: "Comma" },
  escape: { modifiers: [], key: "Escape" },
  sendMessage: { modifiers: [], key: "Enter" },
  modifiedEnter: { modifiers: ["mod"], key: "Enter" },
  newline: { modifiers: ["shift"], key: "Enter" },
  transcriptSearch: { modifiers: ["mod"], key: "f", platformSpecific: true },
  terminalPanel: { modifiers: ["ctrl"], key: "Backquote" },
  homePanel: { modifiers: ["mod", "shift"], key: "h" },
  workspaceFiles: { modifiers: ["mod", "shift"], key: "b" },
  sideChat: { modifiers: ["mod", "shift"], key: "s" },
  browserPanel: { modifiers: ["mod", "alt", "shift"], key: "u" },
  desktopPanel: { modifiers: ["mod", "alt", "shift"], key: "d" },
  discussionPanel: { modifiers: ["mod", "alt", "shift"], key: "j" },
  dashboardPanel: { modifiers: ["mod", "alt", "shift"], key: "g" },
  reviewPanel: { modifiers: ["mod", "alt", "shift"], key: "e" },
  approveAlways: { modifiers: ["mod", "shift"], key: "Enter" },
  denyApproval: { modifiers: ["mod"], key: "d" },
  historyPrevious: { modifiers: [], key: "ArrowUp" },
  historyNext: { modifiers: [], key: "ArrowDown" },
  zoomIn: { modifiers: [], key: "+" },
  zoomOut: { modifiers: [], key: "-" },
  zoomReset: { modifiers: [], key: "0" },
  imagePanLeft: { modifiers: ["shift"], key: "ArrowLeft" },
  imagePanRight: { modifiers: ["shift"], key: "ArrowRight" },
  imagePanUp: { modifiers: ["shift"], key: "ArrowUp" },
  imagePanDown: { modifiers: ["shift"], key: "ArrowDown" },
  toggleSessionSelect: { modifiers: ["alt"], key: "Click" },
  extendSessionSelect: { modifiers: ["shift"], key: "Click" },
} as const satisfies Record<string, KeyboardShortcutDefinition>;

type KeyboardShortcutKey =
  | (typeof KEYBOARD_SHORTCUT_COMBOS)[keyof typeof KEYBOARD_SHORTCUT_COMBOS]["key"]
  | (typeof COMMAND_PALETTE_SHORTCUTS)[number]["key"];
export type KeyboardShortcutCombo = KeyboardShortcutDefinition<KeyboardShortcutKey>;

export function resolveNewSessionShortcut(): KeyboardShortcutCombo {
  return isNativeWebChromeHost()
    ? KEYBOARD_SHORTCUT_COMBOS.nativeNewSession
    : KEYBOARD_SHORTCUT_COMBOS.newSession;
}

/** POLYMIND: the mouse "key" of a combo ("⌥ Click") in the UI language; the raw name showed in Turkish too. */
export function clickKeyLabel(locale: string = getLocale()): string {
  return locale === "tr" || locale.startsWith("tr-") ? "Tıklama" : "Click";
}

/**
 * POLYMIND: panel shortcuts that Polymind has no panel for (pressing them does nothing). The shortcuts dialog does not
 * list them.
 */
export const UNAVAILABLE_SHORTCUT_IDS: ReadonlySet<string> = new Set([
  "browserPanel",
  "desktopPanel",
  "discussionPanel",
  "dashboardPanel",
]);

export function formatKeyboardShortcutParts(
  combo: KeyboardShortcutCombo,
  applePlatform = isApplePlatform(),
  locale?: string,
): string[] {
  const modifiers: Record<KeyboardShortcutModifier, string> = applePlatform
    ? { mod: "⌘", ctrl: "⌃", shift: "⇧", alt: "⌥" }
    : { mod: "Ctrl", ctrl: "Ctrl", shift: "⇧", alt: "Alt" };
  const keys: Partial<Record<KeyboardShortcutKey, string>> = {
    Backquote: "`",
    Comma: ",",
    Enter: applePlatform ? "⏎" : "Enter",
    Escape: applePlatform ? "esc" : "Esc",
    ArrowUp: "↑",
    ArrowDown: "↓",
    ArrowLeft: "←",
    ArrowRight: "→",
    Click: clickKeyLabel(locale),
  };
  return [
    ...combo.modifiers.map((modifier) => modifiers[modifier]),
    keys[combo.key] ?? combo.key.toUpperCase(),
  ];
}

export function matchesShortcutCombo(combo: KeyboardShortcutCombo, event: KeyboardEvent): boolean {
  return matchesKeyboardShortcut(combo, event, isApplePlatform(), resolveAsciiShortcutKey(event));
}

export type KeyboardShortcutsDialogElement = HTMLElement & {
  isOpen: boolean;
  toggle: () => void;
};
