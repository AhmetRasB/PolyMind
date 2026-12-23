// POLYMIND: turning YOLO on from Settings > Advanced (config.set, config.apply, config.patch) asks for the same
// acknowledgement as the coding panel (S2-38). The server refuses such a write with details.code
// YOLO_NOT_ACKNOWLEDGED; the user is then asked, and only on "I understand" is the same write sent again with
// acknowledgeYolo: true. Cancel keeps the server's refusal, so nothing is applied.
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { pt } from "../../polymind/coding/i18n.ts";

export const YOLO_NOT_ACKNOWLEDGED = "YOLO_NOT_ACKNOWLEDGED";

type Requester = { request<T>(method: string, params?: unknown): Promise<T> };

export function isYoloNotAcknowledged(error: unknown): boolean {
  const details = (error as { details?: unknown } | null)?.details;
  return (
    !!details && typeof details === "object" && (details as { code?: unknown }).code === YOLO_NOT_ACKNOWLEDGED
  );
}

/** The confirmation the coding panel shows before YOLO is turned on, in the window's language. */
export function confirmYoloFromSettings(): Promise<boolean> {
  return showConfirmDialog({
    title: pt("approve.yolo"),
    message: pt("approve.yolo.warning"),
    confirmLabel: pt("approve.yolo.confirm"),
    cancelLabel: pt("approve.yolo.cancel"),
    danger: true,
  });
}

/**
 * Send a config write. When the server says it turns YOLO on without the acknowledgement, ask the user and resend it
 * once with `acknowledgeYolo: true`. A refusal by the user rethrows the server's error.
 */
export async function requestConfigWithYoloAcknowledgement<T>(
  client: Requester,
  method: string,
  params: Record<string, unknown>,
  confirm: () => Promise<boolean> = confirmYoloFromSettings,
): Promise<T> {
  try {
    return await client.request<T>(method, params);
  } catch (error) {
    if (!isYoloNotAcknowledged(error) || !(await confirm())) {
      throw error;
    }
    return client.request<T>(method, { ...params, acknowledgeYolo: true });
  }
}
