import { isRecord } from "@openclaw/normalization-core/record-coerce";
import type { CronRunResult } from "../../api/types.ts";
import { t } from "../../i18n/index.ts";
import { registerCronEnglish } from "../../i18n/locales/en-cron.ts";
import { ta } from "../../polymind/automation/strings.ts";

registerCronEnglish();

const NOT_STARTED_MESSAGES = new Map([
  ["already-running", "cron.runNotStarted.alreadyRunning"],
  ["invalid-spec", "cron.runNotStarted.invalidSpec"],
  ["stopped", "cron.runNotStarted.stopped"],
]);

const NOTICE_REASONS = new Set(["already-running", "outside-active-hours"]);

export function isCronRunNotStartedNotice(result: CronRunResult): boolean {
  return "reason" in result && NOTICE_REASONS.has(result.reason);
}

/** POLYMIND: "Run now" outside the active hours is refused, as the editor's active-hours help promises. */
export function outsideActiveHoursText(hours: unknown): string {
  const h = hours && typeof hours === "object" ? (hours as { start?: unknown; end?: unknown }) : null;
  return typeof h?.start === "string" && typeof h.end === "string"
    ? ta("outsideActiveHours", { hours: `${h.start}–${h.end}` })
    : ta("outsideActiveHoursPlain");
}

export function cronRunNotStartedMessage(result: CronRunResult): string {
  if ("reason" in result && (result.reason as string) === "outside-active-hours") {
    return outsideActiveHoursText((result as { activeHours?: unknown }).activeHours);
  }
  return t(
    ("reason" in result && NOT_STARTED_MESSAGES.get(result.reason)) || "cron.runNotStarted.unknown",
  );
}

/** POLYMIND: an "already running" answer is only true while that run lasts (S2-140). */
export function isCronAlreadyRunning(result: CronRunResult): boolean {
  return "reason" in result && result.reason === "already-running";
}

/**
 * POLYMIND: drop the "already running" notice of a job once a `cron` event says its run finished (S2-140). Before,
 * the notice stayed on screen long after the run was over. Returns true when a notice was dropped.
 */
export function clearFinishedRunNotice(
  feedback: Map<string, { whileRunning?: boolean }>,
  event: unknown,
): boolean {
  if (!isRecord(event) || event.action !== "finished" || typeof event.jobId !== "string") {
    return false;
  }
  if (!feedback.get(event.jobId)?.whileRunning) {
    return false;
  }
  return feedback.delete(event.jobId);
}
