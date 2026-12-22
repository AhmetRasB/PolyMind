import { describe, expect, it } from "vitest";
import { bareDashboardLocation, INTERNAL_SESSION_PATH_PARAM } from "../../app-route-paths.ts";
import { DEFAULT_AGENT_FILTER, jobMatchesAgentFilter } from "../../components/automations-agent-filter.ts";
import { CommandPaletteModes } from "../../components/command-palette-mode.ts";
import {
  clickKeyLabel,
  formatKeyboardShortcutParts,
  KEYBOARD_SHORTCUT_COMBOS,
  UNAVAILABLE_SHORTCUT_IDS,
} from "../../lib/keyboard-shortcut-contract.ts";
import { td } from "../debug/strings.ts";
import { createPopupFocus, isPopupEscape } from "../update/popup-focus.ts";
import { focusMenuEdge, moveMenuFocus, nextMenuIndex } from "./menu-keys.ts";

describe("routes people type", () => {
  it("sends a bare /dashboard to the Dashboard page, but keeps session dashboards", () => {
    expect(bareDashboardLocation({ pathname: "/dashboard", search: "", hash: "" })?.pathname).toBe("/dashboards");
    expect(bareDashboardLocation({ pathname: "/dashboard/", search: "", hash: "" })?.pathname).toBe("/dashboards");
    expect(bareDashboardLocation({ pathname: "/ui/dashboard", search: "", hash: "" }, "/ui")?.pathname).toBe(
      "/ui/dashboards",
    );
    expect(bareDashboardLocation({ pathname: "/dashboard/main", search: "", hash: "" })).toBeUndefined();
    const bridged = `?${INTERNAL_SESSION_PATH_PARAM}=${encodeURIComponent("/dashboard/main/abc")}`;
    expect(bareDashboardLocation({ pathname: "/dashboard", search: bridged, hash: "" })).toBeUndefined();
    expect(bareDashboardLocation({ pathname: "/dashboards", search: "", hash: "" })).toBeUndefined();
  });
});

describe("keyboard shortcuts dialog", () => {
  it("names the mouse click in the UI language", () => {
    expect(clickKeyLabel("en")).toBe("Click");
    expect(clickKeyLabel("tr")).toBe("Tıklama");
    expect(formatKeyboardShortcutParts(KEYBOARD_SHORTCUT_COMBOS.toggleSessionSelect, true, "tr")).toEqual([
      "⌥",
      "Tıklama",
    ]);
    expect(formatKeyboardShortcutParts(KEYBOARD_SHORTCUT_COMBOS.extendSessionSelect, true, "en")).toEqual([
      "⇧",
      "Click",
    ]);
  });

  it("does not list panels Polymind does not have", () => {
    for (const id of ["browserPanel", "desktopPanel", "discussionPanel", "dashboardPanel"]) {
      expect(UNAVAILABLE_SHORTCUT_IDS.has(id)).toBe(true);
    }
    for (const id of ["workspaceFiles", "sideChat", "reviewPanel", "terminalPanel"]) {
      expect(UNAVAILABLE_SHORTCUT_IDS.has(id)).toBe(false);
    }
  });
});

describe("command palette mode", () => {
  it("picking New session composes once and the next opening is Search again", () => {
    let switched = 0;
    const modes = new CommandPaletteModes({
      draft: () => ({ prompt: false, empty: true }),
      locked: () => false,
      switched: () => (switched += 1),
    });
    modes.open();
    expect(modes.current).toBe("search");
    modes.composeOnce();
    expect(modes.current).toBe("compose");
    expect(switched).toBe(1);
    // An empty draft does not flip it back while the palette is open.
    modes.follow();
    expect(modes.current).toBe("compose");
    modes.open();
    expect(modes.current).toBe("search");
    expect(modes.handoffMode).toBeUndefined();
  });
});

describe("Pages menu arrow keys", () => {
  it("moves between links and wraps around", () => {
    expect(nextMenuIndex("ArrowDown", -1, 3)).toBe(0);
    expect(nextMenuIndex("ArrowDown", 2, 3)).toBe(0);
    expect(nextMenuIndex("ArrowUp", 0, 3)).toBe(2);
    expect(nextMenuIndex("ArrowUp", -1, 3)).toBe(2);
    expect(nextMenuIndex("Home", 2, 3)).toBe(0);
    expect(nextMenuIndex("End", 0, 3)).toBe(2);
    expect(nextMenuIndex("Tab", 0, 3)).toBeNull();
    expect(nextMenuIndex("ArrowDown", -1, 0)).toBeNull();
  });

  it("focuses the next link in the container", () => {
    const focused: string[] = [];
    const link = (name: string) => ({ focus: () => focused.push(name) });
    const items = [link("a"), link("b"), link("c")];
    const container = { querySelectorAll: () => items };
    expect(moveMenuFocus(container, "ArrowDown", items[1])).toBe(true);
    expect(moveMenuFocus(container, "Enter", items[1])).toBe(false);
    expect(focused).toEqual(["c"]);
  });

  it("waits for a lazy menu before focusing its first link", () => {
    const queue: (() => void)[] = [];
    const focused: string[] = [];
    let items: { focus(): void }[] = [];
    focusMenuEdge(() => ({ querySelectorAll: () => items }), "ArrowDown", (fn) => queue.push(fn));
    queue.shift()?.();
    expect(focused).toEqual([]);
    items = [{ focus: () => focused.push("first") }, { focus: () => focused.push("last") }];
    queue.shift()?.();
    expect(focused).toEqual(["first"]);
  });
});

describe("automations agent filter", () => {
  it("offers Default: automations without an agent or on the default agent", () => {
    expect(jobMatchesAgentFilter(undefined, DEFAULT_AGENT_FILTER, "main")).toBe(true);
    expect(jobMatchesAgentFilter("Main", DEFAULT_AGENT_FILTER, "main")).toBe(true);
    expect(jobMatchesAgentFilter("coder", DEFAULT_AGENT_FILTER, "main")).toBe(false);
    expect(jobMatchesAgentFilter(undefined, DEFAULT_AGENT_FILTER, undefined)).toBe(true);
  });

  it("keeps the all-agents and per-agent behaviour", () => {
    expect(jobMatchesAgentFilter("coder", null, "main")).toBe(true);
    expect(jobMatchesAgentFilter("coder", "coder", "main")).toBe(true);
    expect(jobMatchesAgentFilter(undefined, "main", "main")).toBe(true);
    expect(jobMatchesAgentFilter(undefined, "coder", "main")).toBe(false);
  });
});

describe("update popup keyboard", () => {
  const fakeDoc = (active: unknown) => ({ activeElement: active, body: "body" });

  it("Esc is only taken when nothing else handled it", () => {
    expect(isPopupEscape({ key: "Escape", defaultPrevented: false, isComposing: false })).toBe(true);
    expect(isPopupEscape({ key: "Escape", defaultPrevented: true, isComposing: false })).toBe(false);
    expect(isPopupEscape({ key: "Escape", defaultPrevented: false, isComposing: true })).toBe(false);
    expect(isPopupEscape({ key: "Enter", defaultPrevented: false, isComposing: false })).toBe(false);
  });

  it("gives focus back to where it came from after the popup closes", async () => {
    const calls: string[] = [];
    const before = { focus: () => calls.push("before"), isConnected: true };
    const main = { focus: () => calls.push("main") };
    let active: unknown = "body";
    const focus = createPopupFocus({ doc: () => fakeDoc(active), fallback: () => main, schedule: (fn) => fn() });
    focus.enter(before as unknown as EventTarget, () => false);
    await focus.dismiss(() => calls.push("close"), true);
    expect(calls).toEqual(["close", "before"]);
    // No remembered element: the main content gets focus.
    calls.length = 0;
    await focus.dismiss(() => undefined, true);
    expect(calls).toEqual(["main"]);
    // Focus was not in the popup (a mouse user on another field): nothing moves.
    calls.length = 0;
    focus.enter(before as unknown as EventTarget, () => false);
    await focus.dismiss(() => undefined, false);
    expect(calls).toEqual([]);
    // Something else already has focus: leave it.
    active = { isConnected: true };
    await focus.dismiss(() => undefined, true);
    expect(calls).toEqual([]);
  });
});

describe("debug page", () => {
  it("the manual call row title is not the button text", () => {
    expect(td("callRowTitle")).not.toBe("Call");
  });
});

describe("shared dialogs", () => {
  it("count the length limit in characters", async () => {
    const { clipToCharacters, nativeMaxLength } = await import("../../components/dialog-guards.ts");
    expect(clipToCharacters("😀😀😀", 2)).toBe("😀😀");
    expect(clipToCharacters("abc", 5)).toBe("abc");
    expect(clipToCharacters("kişisel", undefined)).toBe("kişisel");
    expect(nativeMaxLength(64)).toBe(128);
  });

  it("close on browser Back", async () => {
    const { abortOnHistoryNavigation } = await import("../../components/dialog-guards.ts");
    const target = new EventTarget();
    const guard = abortOnHistoryNavigation(undefined, target);
    expect(guard.signal.aborted).toBe(false);
    target.dispatchEvent(new Event("popstate"));
    expect(guard.signal.aborted).toBe(true);
    guard.dispose();
    const outer = new AbortController();
    const second = abortOnHistoryNavigation(outer.signal, target);
    outer.abort();
    expect(second.signal.aborted).toBe(true);
    second.dispose();
  });
});
