// POLYMIND: update. Keyboard handling of the corner popup.
// - Esc while focus is inside the popup closes it (the same as Later / Hide / Close).
// - Closing the popup removed the focused button from the page, so focus fell to <body> and the next Tab started from
//   the top. Focus now goes back to where it was before it entered the popup, or to the main content.

type FocusTarget = { focus(options?: FocusOptions): void; isConnected?: boolean };
type DocLike = { activeElement: unknown; body: unknown };

export type PopupFocus = {
  /** Call from the popup's `focusin`: remembers where focus came from (outside the popup only). */
  enter(from: EventTarget | null, inside: (node: unknown) => boolean): void;
  /** Runs `close` (which may wait for the server), then gives focus back if it was inside the popup. */
  dismiss(close: () => void | Promise<void>, focusWasInside: boolean): Promise<void>;
};

export function createPopupFocus(opts: {
  doc: () => DocLike;
  fallback: () => FocusTarget | null | undefined;
  schedule?: (fn: () => void) => unknown;
}): PopupFocus {
  let returnTo: FocusTarget | null = null;
  const schedule = opts.schedule ?? ((fn: () => void) => requestAnimationFrame(fn));
  return {
    enter(from, inside) {
      if (from && typeof (from as Partial<FocusTarget>).focus === "function" && !inside(from)) {
        returnTo = from as unknown as FocusTarget;
      }
    },
    async dismiss(close, focusWasInside) {
      const target = returnTo;
      await close();
      if (!focusWasInside) {
        return;
      }
      returnTo = null;
      schedule(() => {
        const doc = opts.doc();
        const active = doc.activeElement as { isConnected?: boolean } | null;
        // Focus already moved somewhere real (for example a dialog that opened): leave it there.
        if (active && active !== doc.body && active.isConnected !== false) {
          return;
        }
        const next = target && target.isConnected !== false ? target : opts.fallback();
        next?.focus({ preventScroll: true });
      });
    },
  };
}

/** True when the key event should close the popup. */
export function isPopupEscape(event: Pick<KeyboardEvent, "key" | "defaultPrevented" | "isComposing">): boolean {
  return event.key === "Escape" && !event.defaultPrevented && !event.isComposing;
}

type TopLayerDialog = { open: boolean; showModal?: () => void; setAttribute(name: string, value: string): void };

/**
 * Opens the running-tasks warning in the browser's top layer. A plain fixed `<div>` with a z-index was drawn under any
 * open `<dialog>` modal (those sit in the top layer, and the page behind them is inert), so the warning could not be
 * seen or used. A dialog opened with showModal() later than the other one is drawn above it.
 * Returns false when showModal is missing (old engines, tests): the dialog is then just marked open.
 */
export function openInTopLayer(dialog: TopLayerDialog): boolean {
  if (dialog.open) {
    return true;
  }
  if (typeof dialog.showModal === "function") {
    try {
      dialog.showModal();
      return true;
    } catch {
      // not connected yet, or another engine refused: fall through
    }
  }
  dialog.setAttribute("open", "");
  return false;
}
