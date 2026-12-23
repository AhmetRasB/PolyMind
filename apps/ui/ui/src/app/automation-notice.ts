// POLYMIND: an automation whose result is delivered as an app notification belongs to no chat, so the server sends it
// as its own event (`polymind.automation.notice`: {jobId, name, status, text, ts}) and the window shows it as a
// toast. A run that failed comes the same way, with `status: "error"` and the reason as its text.

import { formatUiExternalText } from "../lib/format-error.ts";
import { showToast } from "../lib/toast.ts";
import { ta } from "../polymind/automation/strings.ts";
import { automationFailedTitle } from "./automation-notice.strings.ts";
import type { ApplicationGateway } from "./gateway.ts";

export const AUTOMATION_NOTICE_EVENT = "polymind.automation.notice";

/** Longest text in the toast, in characters. The whole answer is in the run history. */
const MAX_TEXT = 280;
const VISIBLE_MS = 20_000;

type AutomationNotice = { jobId: string; name: string; text: string; failed: boolean };

export function readAutomationNotice(payload: unknown): AutomationNotice | null {
  const value = payload as
    | { jobId?: unknown; name?: unknown; status?: unknown; text?: unknown }
    | null
    | undefined;
  if (typeof value?.jobId !== "string" || !value.jobId || typeof value.text !== "string") {
    return null;
  }
  const text = [...formatUiExternalText(value.text)];
  const failed = value.status === "error";
  // a failure without a reason is still worth knowing; an empty answer is not
  if (text.length === 0 && !failed) {
    return null;
  }
  const name = typeof value.name === "string" ? value.name.trim() : "";
  return {
    jobId: value.jobId,
    name: name || value.jobId,
    text: text.length > MAX_TEXT ? `${text.slice(0, MAX_TEXT - 1).join("")}…` : text.join(""),
    failed,
  };
}

export function bindAutomationNotices(
  gateway: Pick<ApplicationGateway, "subscribeEvents">,
  openAutomation: (jobId: string) => void,
): () => void {
  return gateway.subscribeEvents((event) => {
    const notice =
      event.event === AUTOMATION_NOTICE_EVENT ? readAutomationNotice(event.payload) : null;
    if (!notice) {
      return;
    }
    showToast({
      message: notice.failed ? automationFailedTitle(notice.name) : notice.name,
      description: notice.text || undefined,
      severity: notice.failed ? "error" : "info",
      placement: "top-right",
      // Nobody is looking at a hidden window: the result stays until it is closed.
      durationMs: document.visibilityState === "hidden" ? null : VISIBLE_MS,
      dedupeKey: `automation:${notice.jobId}`,
      actionLabel: ta("hubOpenCron"),
      onAction: () => openAutomation(notice.jobId),
    });
  });
}
