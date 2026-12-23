// POLYMIND: pure helpers of the Workboard (no DOM, no gateway): time and schedule wording, refused-run reasons.
import { getLocale } from "../../lib/reactive/i18n.ts";
import { parseCronSentence, type CronSentence } from "../../pages/cron/schedule-sentence.ts";
import { ta } from "./strings.ts";

type ScheduleLike = { kind: string; expr?: string; everyMs?: number; at?: string } | null | undefined;

/** "09:00" today, "12 Mar 09:00" this year, "12 Mar 2027 09:00" in another year: short and in the UI language. */
export function formatWhen(ms: number | null | undefined, now = Date.now()): string {
  if (!ms || !Number.isFinite(ms)) {
    return "";
  }
  const d = new Date(ms);
  const today = new Date(now);
  const sameDay = d.toDateString() === today.toDateString();
  const time = d.toLocaleTimeString(getLocale(), { hour: "2-digit", minute: "2-digit" });
  if (sameDay) {
    return time;
  }
  const sameYear = d.getFullYear() === today.getFullYear();
  const date = d.toLocaleDateString(getLocale(), sameYear ? { day: "numeric", month: "short" } : { day: "numeric", month: "short", year: "numeric" });
  return `${date} ${time}`;
}

const hhmm = (hour: number, minute: number) => `${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}`;

/** "Mon, Wed" (or "Pzt, Çar") for cron weekday numbers (0 = Sunday). */
function dayNames(days: readonly number[]): string {
  const fmt = new Intl.DateTimeFormat(getLocale(), { weekday: "short" });
  // 2023-01-01 was a Sunday
  return days.map((d) => fmt.format(new Date(2023, 0, 1 + d))).join(", ");
}

function daysText(days: readonly number[]): string {
  const key = [...days].sort((a, b) => a - b).join(",");
  if (key === "0,1,2,3,4,5,6") {
    return ta("everyDay");
  }
  if (key === "1,2,3,4,5") {
    return ta("weekdays");
  }
  if (key === "0,6") {
    return ta("weekends");
  }
  return dayNames(days);
}

/** A cron expression in words ("Weekdays at 09:00"), or null when it is not one of the simple shapes. */
export function cronText(expr: string): string | null {
  const s: CronSentence | null = parseCronSentence(expr);
  if (!s) {
    return null;
  }
  switch (s.frequency) {
    case "hourly":
      return s.hours
        ? ta("cronHourlyBetween", { days: daysText(s.days), from: hhmm(s.hours.from, 0), until: hhmm(s.hours.until, 0) })
        : ta("cronHourly", { days: daysText(s.days) });
    case "daily":
      return ta("cronAt", { days: daysText(s.days), time: hhmm(s.hour, s.minute) });
    case "weekly":
      return ta("cronAt", { days: dayNames([s.day]), time: hhmm(s.hour, s.minute) });
    case "monthly":
      return ta("cronMonthly", { day: s.dayOfMonth, time: hhmm(s.hour, s.minute) });
  }
}

type RunCardLike = { kind: string; deliveryStatus?: string };
type BoardLike<C extends RunCardLike> = {
  columns: { scheduled: C[]; running: C[]; done: C[]; failed: C[] };
  counts?: Partial<Record<"scheduled" | "running" | "done" | "failed", number>>;
};

/** A run that finished but whose answer could not be delivered (chat, channel or webhook). */
export const deliveryFailed = (card: RunCardLike) => card.kind === "run" && card.deliveryStatus === "not-delivered";

/**
 * A run whose answer was not delivered did not do its job: it moves from Done to Failed (where "Run again" is), and
 * the column counts follow.
 */
export function withDeliveryFailures<C extends RunCardLike, B extends BoardLike<C>>(board: B): B {
  const moved = board.columns.done.filter(deliveryFailed);
  if (moved.length === 0) {
    return board;
  }
  const counts = board.counts ? { ...board.counts } : undefined;
  if (counts) {
    counts.done = Math.max(0, (counts.done ?? board.columns.done.length) - moved.length);
    counts.failed = (counts.failed ?? board.columns.failed.length) + moved.length;
  }
  return {
    ...board,
    columns: {
      ...board.columns,
      done: board.columns.done.filter((c) => !deliveryFailed(c)),
      failed: [...moved, ...board.columns.failed],
    },
    counts,
  };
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
    return (s.expr && cronText(s.expr)) ?? s.expr ?? ta("cron");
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

/** How many cards of a column the board left out (it sends the newest runs only); 0 when it shows them all. */
export function hiddenCards(total: number | undefined, shown: number): number {
  return typeof total === "number" && total > shown ? total - shown : 0;
}

type JobCardLike = { jobId?: string; runningAtMs?: number | null };

/** Whether the board still shows job `jobId` running (a card in Running, or a job card with a start time). */
export function jobRunning(
  board: { columns: Record<"scheduled" | "running" | "done" | "failed", readonly JobCardLike[]> } | null,
  jobId: string,
): boolean {
  if (!board) {
    return true;
  }
  const { columns } = board;
  return (
    columns.running.some((c) => c.jobId === jobId) ||
    [...columns.scheduled, ...columns.done, ...columns.failed].some((c) => c.jobId === jobId && c.runningAtMs != null)
  );
}

/**
 * An "already running" note is about one job: it goes away once the board no longer shows that job running
 * (S2-140). Other notes stay until dismissed or replaced.
 */
export function noticeAfterLoad<N extends { text: string; whileRunning?: string }>(
  notice: N | null,
  board: Parameters<typeof jobRunning>[0],
): N | null {
  return notice?.whileRunning && !jobRunning(board, notice.whileRunning) ? null : notice;
}
