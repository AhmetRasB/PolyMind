// POLYMIND (S2-123): keyboard focus after the session title is renamed in the chat header.

type FocusTarget = {
  readonly isConnected: boolean;
  readonly ownerDocument: { readonly activeElement: unknown; readonly body: unknown };
  focus(options?: FocusOptions): void;
};

/**
 * Enter and Escape close the rename input while it has focus, and removing it would drop focus on the page. Focus goes
 * back to the title button then. A click elsewhere closes the input through blur: focus stays where the user put it.
 */
export function createRenameFocusReturn(
  target: () => FocusTarget | undefined,
  inputFocused: () => boolean,
) {
  let wasEditing = false;
  let closedFromInput = false;
  return {
    /** Runs a commit or cancel of the input and remembers whether a key in the input caused it. */
    close(finish: () => void): void {
      closedFromInput ||= inputFocused();
      finish();
    },
    /** Call after the page shows the new state (input or title button). */
    editingChanged(editing: boolean): void {
      const returnFocus = wasEditing && !editing && closedFromInput;
      wasEditing = editing;
      closedFromInput = false;
      const element = returnFocus ? target() : undefined;
      if (!element?.isConnected) {
        return;
      }
      const { activeElement, body } = element.ownerDocument;
      if (activeElement === null || activeElement === body) {
        element.focus({ preventScroll: true });
      }
    },
  };
}
