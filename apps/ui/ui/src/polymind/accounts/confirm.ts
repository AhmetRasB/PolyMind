// POLYMIND: styled confirm for destructive account actions (the browser's native confirm is not reliable in the desktop webview).
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { ta } from "./strings.ts";

export function askConfirm(message: string, confirmLabel: string): Promise<boolean> {
  return showConfirmDialog({ title: confirmLabel, message, confirmLabel, cancelLabel: ta("cancel"), danger: true });
}
