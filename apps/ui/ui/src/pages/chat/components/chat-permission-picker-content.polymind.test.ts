// POLYMIND: which entry the permission menu ticks, and which choice is sent, when the chat's mode is inherited.
import { createRoot, flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";

// the menu's parts need a browser; only the choice is tested here
vi.mock("../../../components/solid/icon.tsx", () => ({}));
vi.mock("./chat-permission-picker.tsx", () => ({ modeLabel: () => "", permissionIcon: () => "" }));

import { ChatPermissionPickerContent, permissionPickerState } from "./chat-permission-picker-content.tsx";
import type { ChatPermissionPickerContentProps } from "./chat-permission-picker.tsx";

type Picker = ChatPermissionPickerContentProps["picker"] & { modeInherited?: boolean };

/** Chooses `id` in the menu and gives back what was sent. */
function choose(picker: Partial<Picker>, id: string) {
  const onSelect = vi.fn();
  createRoot((dispose) => {
    let select: ((id: string) => void) | undefined;
    ChatPermissionPickerContent({
      picker: { canSelectFull: true, ...picker, onSelect },
      renderItems: () => null,
      readMenu: () => undefined,
      onReady: (content) => {
        select = content?.select ?? select;
      },
    });
    flush();
    expect(select).toBeTypeOf("function");
    select?.(id);
    dispose();
  });
  return onSelect.mock.calls.map(([mode]) => mode as unknown);
}

describe("permission menu: inherited mode (S2-293, S2-211)", () => {
  it("ticks Agent default, with the mode that applies now, when the mode is inherited", () => {
    expect(permissionPickerState({ mode: "full", modeInherited: true })).toEqual({ selected: null, defaultMode: "full" });
    expect(permissionPickerState({ mode: "guarded", defaultMode: "full", modeInherited: true })).toEqual({ selected: null, defaultMode: "guarded" });
  });

  it("ticks the chat's own mode, also when an older server does not say", () => {
    expect(permissionPickerState({ mode: "guarded", modeInherited: false }).selected).toBe("guarded");
    expect(permissionPickerState({ mode: "guarded", defaultMode: "full" })).toEqual({ selected: "guarded", defaultMode: "full" });
    expect(permissionPickerState({}).selected).toBeNull();
  });

  it("ticks the invited mode for a guest", () => {
    expect(permissionPickerState({ mode: "guarded", participant: true, modeInherited: true }).selected).toBe("guarded");
  });

  it("stores the shown mode when it was only inherited", () => {
    expect(choose({ mode: "guarded", modeInherited: true }, "guarded")).toEqual(["guarded"]);
    expect(choose({ mode: "guarded", modeInherited: true }, "default")).toEqual([]);
  });

  it("sends nothing for the chat's own mode, and null to go back to the default", () => {
    expect(choose({ mode: "guarded" }, "guarded")).toEqual([]);
    expect(choose({ mode: "guarded" }, "default")).toEqual([null]);
  });
});
