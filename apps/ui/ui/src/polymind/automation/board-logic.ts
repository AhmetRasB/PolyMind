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

/** Why `cron.run` answered `{ ran: false }`, in the UI language. `activeHours` comes with "outside-active-hours". */
export function runRefusal(reason: string | undefined, activeHours?: { start?: string; end?: string } | null): string {
  switch (reason) {
    case "outside-active-hours":
      return activeHours?.start && activeHours.end
        ? ta("outsideActiveHours", { hours: `${activeHours.start}–${activeHours.end}` })
        : ta("outsideActiveHoursPlain");
    case "already-running":
      return ta("alreadyRunning");
    case "invalid-spec":
      return ta("emptyPrompt");
    case "disabled":
      return ta("pausedRefusal");
    default:
      return ta("actionFailed");
  }
}

/** A run's length in the largest unit that keeps it short: "42 s", "3 min", "1 h 5 min". Empty for a missing value. */
export function durationText(ms: number | null | undefined): string {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) {
    return "";
  }
  const seconds = Math.max(1, Math.round(ms / 1000));
  if (seconds < 60) {
    return ta("duration", { n: seconds });
  }
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) {
    return ta("durationMin", { n: minutes });
  }
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? ta("durationHoursMin", { h: hours, m: rest }) : ta("durationHours", { n: hours });
}

/** A count with the UI language's digit grouping ("12,345" / "12.345"). */
export function countText(n: number): string {
  try {
    return new Intl.NumberFormat(getLocale()).format(n);
  } catch {
    return String(n);
  }
}

/** This device's UTC offset at the given moment, as the scheduler writes it ("+03:00", "-05:30"). */
export function utcOffsetAt(ms: number): string {
  const total = -new Date(ms).getTimezoneOffset();
  const abs = Math.abs(total);
  const hh = String(Math.floor(abs / 60)).padStart(2, "0");
  const mm = String(abs % 60).padStart(2, "0");
  return `${total < 0 ? "-" : "+"}${hh}:${mm}`;
}
