// POLYMIND: starts a meeting recording from anywhere (detection toast, calendar row). The first recording ever needs
// the one-time recording notice: it is asked right here instead of failing with "confirm the notice first".
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { pmr } from "./record-i18n.ts";
import { serverCode } from "./server-i18n.ts";

const START = "polymind.meetings.record.start";

type Call = <T>(method: string, params?: Record<string, unknown>) => Promise<T>;

/**
 * Starts a recording. When the server asks for the recording notice first, the notice is shown; confirmed, it is
 * stored and the start is tried once more. Null when the user declined the notice. Other errors are thrown.
 */
export async function startRecordingWithNotice<T>(call: Call, params: Record<string, unknown>): Promise<T | null> {
  try {
    return await call<T>(START, params);
  } catch (e) {
    if (serverCode(e) !== "CONSENT_REQUIRED") {
      throw e;
    }
  }
  const ok = await showConfirmDialog({
    title: pmr("consent.title"),
    message: pmr("consent.body"),
    confirmLabel: pmr("consent.confirm"),
    cancelLabel: pmr("consent.cancel"),
  });
  if (!ok) {
    return null;
  }
  await call("polymind.meetings.record.consent", { confirm: true });
  return await call<T>(START, params);
}
