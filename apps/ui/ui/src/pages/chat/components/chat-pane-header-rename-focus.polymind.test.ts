// S2-123: Enter or Escape in the header's rename input gives keyboard focus back to the title button.
import { describe, expect, it, vi } from "vitest";
import { createRenameFocusReturn } from "./chat-pane-header-rename-focus.ts";

function setup() {
  const body = {};
  const page = { body, activeElement: body as unknown };
  const button = { isConnected: true, ownerDocument: page, focus: vi.fn() };
  let inInput = true;
  const focus = createRenameFocusReturn(
    () => button,
    () => inInput,
  );
  focus.editingChanged(false);
  focus.editingChanged(true);
  return { page, button, focus, leaveInput: () => (inInput = false) };
}

describe("focus after a rename in the chat header", () => {
  it("returns to the title button after Enter or Escape", () => {
    const { button, focus, leaveInput } = setup();
    const finish = vi.fn();
    focus.close(finish);
    // the browser fires blur, and so a second commit, while the focused input is removed
    leaveInput();
    focus.close(finish);
    focus.editingChanged(false);
    expect(finish).toHaveBeenCalledTimes(2);
    expect(button.focus).toHaveBeenCalledTimes(1);
  });

  it("is not taken when a click elsewhere closed the input", () => {
    const { button, focus, leaveInput } = setup();
    leaveInput();
    focus.close(() => undefined);
    focus.editingChanged(false);
    expect(button.focus).not.toHaveBeenCalled();
  });

  it("is not taken from another control that already has it", () => {
    const { page, button, focus } = setup();
    focus.close(() => undefined);
    page.activeElement = {};
    focus.editingChanged(false);
    expect(button.focus).not.toHaveBeenCalled();
  });

  it("is not moved before a rename started", () => {
    const button = {
      isConnected: true,
      ownerDocument: { body: null, activeElement: null },
      focus: vi.fn(),
    };
    createRenameFocusReturn(
      () => button,
      () => true,
    ).editingChanged(false);
    expect(button.focus).not.toHaveBeenCalled();
  });
});
