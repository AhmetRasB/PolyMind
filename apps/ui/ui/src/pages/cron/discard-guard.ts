// POLYMIND: leaving the automation editor with unsaved edits asks "Discard unsaved changes?" first (S2-21). A plain
// variable, not a signal, stops a second click or key press from opening a second dialog while one is open.
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { t } from "../../lib/reactive/i18n.ts";

export function confirmDiscardCronEdits(): Promise<boolean> {
  return showConfirmDialog({
    title: t("configView.discardChangesTitle"),
    message: t("cron.form.discardMessage"),
    confirmLabel: t("configView.discardChanges"),
    cancelLabel: t("channels.config.keepEditing"),
    danger: true,
  });
}

/** Wrap a "leave the editor" action: it runs at once without edits, after a confirmation with them. */
export function createCronDiscardGuard(
  hasEdits: () => boolean,
  confirm: () => Promise<boolean> = confirmDiscardCronEdits,
) {
  let asking = false;
  return async (leave: () => void): Promise<void> => {
    if (asking) {
      return;
    }
    if (!hasEdits()) {
      leave();
      return;
    }
    asking = true;
    try {
      if (await confirm()) {
        leave();
      }
    } finally {
      asking = false;
    }
  };
}
