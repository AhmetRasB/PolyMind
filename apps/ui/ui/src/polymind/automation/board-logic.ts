// POLYMIND: pure helpers of the Workboard (no DOM, no gateway): time and schedule wording, refused-run reasons.
import { getLocale } from "../../lib/reactive/i18n.ts";
import { ta } from "./strings.ts";

type ScheduleLike = { kind: string; expr?: string; everyMs?: number; at?: string } | null | undefined;

/** "09:00" today, "12 Mar 09:00" otherwise: short and in the UI language. */
export function formatWhen(ms: number | null | undefined, now = Date.now()): string {
  if (!ms || !Number.isFinite(ms)) {
    return "";
  }
  const d = new Date(ms);
  const sameDay = d.toDateString() === new Date(now).toDateString();
  const time = d.toLocaleTimeString(getLocale(), { hour: "2-digit", minute: "2-digit" });
  if (sameDay) {
    return time;
  }
  return `${d.toLocaleDateString(getLocale(), { day: "numeric", month: "short" })} ${time}`;
}

export function scheduleSummary(card: { schedule?: ScheduleLike }): string {
  const s = card.schedule;
  if (!s) {
    return "";
  }
  if (s.kind === "every" && s.everyMs && s.everyMs > 0) {
    if (s.everyMs < 60_000) {
      return ta("everySeconds", { n: Math.max(1, Math.round(s.everyMs / 1000)) });
    }
    const minutes = Math.round(s.everyMs / 60_000);
    return minutes % 60 === 0 ? ta("everyHours", { n: minutes / 60 }) : ta("everyMinutes", { n: minutes });
  }
  if (s.kind === "cron") {
    return s.expr ?? ta("cron");
  }
  const when = formatWhen(s.at ? Date.parse(s.at) : null);
  return when ? `${ta("once")} · ${when}` : ta("once");
}

/** Why `cron.run` answered `{ ran: false }`, in the UI language. */
export function runRefusal(reason: string | undefined): string {
  switch (reason) {
    case "already-running":
      return ta("alreadyRunning");
    case "invalid-spec":
      return ta("emptyPrompt");
    case "disabled":
      return ta("paused");
    default:
      return ta("actionFailed");
  }
}
