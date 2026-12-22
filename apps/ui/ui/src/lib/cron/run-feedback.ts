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
