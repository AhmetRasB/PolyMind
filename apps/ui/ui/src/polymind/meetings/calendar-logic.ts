// POLYMIND: pure helpers of the calendar panel (no gateway, no DOM) so they can be unit tested.
import { getLocale } from "../../lib/reactive/i18n.ts";

export type Provider = "meet" | "teams" | "zoom";
export type CalPerson = { name?: string | null; email?: string | null; status?: string | null };
export type CalEvent = {
  id: string;
  uid: string;
  title: string;
  startMs: number;
  endMs: number;
  allDay: boolean;
  startDate?: string | null;
  endDate?: string | null;
  organizer?: CalPerson | null;
  attendees: CalPerson[];
  location?: string | null;
  description?: string | null;
  joinUrl?: string | null;
  provider?: Provider | null;
  recurring: boolean;
  sourceId: string;
  sourceName: string;
  meetingId?: string | null;
};
export type CalSource = {
  id: string;
  kind: "ics-url" | "ics-file";
  name: string;
  enabled: boolean;
  urlHint?: string | null;
  lastSyncAt?: number | null;
  lastOk?: boolean | null;
  lastError?: string | null;
  eventCount: number;
};
export type ConnectorState = "notInstalled" | "stopped" | "starting" | "error" | "noTool" | "needsEmail" | "off" | "ready";
export type CalConnector = {
  id: string;
  key: "google" | "microsoft";
  catalogId: string;
  installed: boolean;
  state: ConnectorState;
  enabled: boolean;
  serverError?: string | null;
  lastSyncAt?: number | null;
  lastOk?: boolean | null;
  lastError?: string | null;
  eventCount: number;
};
export type CalSettings = {
  intervalMinutes: number;
  notify: boolean;
  leadMinutes: number;
  useGoogleMcp: boolean;
  useMicrosoftMcp: boolean;
  googleEmail: string;
  demo?: boolean;
};

export type GroupKey = "now" | "today" | "tomorrow" | "week" | "later";
export type EventGroup = { key: GroupKey; events: CalEvent[] };

const DAY = 86_400_000;

function startOfDay(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Local midnight of a `YYYY-MM-DD` date, or null when it is not one. */
function localDay(date: string | null | undefined): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/u.exec(date ?? "");
  if (!m) {
    return null;
  }
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return Number.isFinite(d.getTime()) ? d.getTime() : null;
}

/**
 * Start of the event on this screen's clock. An all-day event is a set of calendar days, not instants: its
 * `startMs` is midnight in the server's time zone, so a window in another zone (a browser elsewhere) would put
 * the day under the wrong heading. Its dates are used when the server sent them.
 */
function startOf(e: CalEvent): number {
  return (e.allDay ? localDay(e.startDate) : null) ?? e.startMs;
}

/** Last instant that still belongs to the event (all-day events end at the start of the day after their last day). */
function endOf(e: CalEvent): number {
  if (e.allDay) {
    const last = localDay(e.endDate ?? e.startDate);
    if (last !== null) {
      // The day after the last day, through the calendar so a daylight-saving day is not cut short.
      const d = new Date(last);
      d.setDate(d.getDate() + 1);
      return d.getTime();
    }
  }
  return e.endMs > e.startMs ? e.endMs : e.startMs + (e.allDay ? DAY : 0);
}

/**
 * Buckets events for the list: running now, today, tomorrow, the rest of the next 7 days, later. Finished events
 * are dropped. All-day events count for the days they cover and are never "now".
 */
export function groupEvents(events: CalEvent[], nowMs: number): EventGroup[] {
  const today = startOfDay(nowMs);
  const tomorrow = startOfDay(today + DAY + 3_600_000);
  const dayAfter = startOfDay(tomorrow + DAY + 3_600_000);
  const weekEnd = startOfDay(today + 7 * DAY + 3_600_000);
  const buckets: Record<GroupKey, CalEvent[]> = { now: [], today: [], tomorrow: [], week: [], later: [] };
  const sorted = [...events]
    .filter((e) => Number.isFinite(e.startMs))
    .sort((a, b) => startOf(a) - startOf(b) || (a.title ?? "").localeCompare(b.title ?? "", getLocale()));
  for (const e of sorted) {
    const start = startOf(e);
    if (endOf(e) <= nowMs) {
      continue;
    }
    if (!e.allDay && start <= nowMs) {
      buckets.now.push(e);
    } else if (start < tomorrow) {
      buckets.today.push(e);
    } else if (start < dayAfter) {
      buckets.tomorrow.push(e);
    } else if (start < weekEnd) {
      buckets.week.push(e);
    } else {
      buckets.later.push(e);
    }
  }
  return (["now", "today", "tomorrow", "week", "later"] as GroupKey[]).filter((k) => buckets[k].length > 0).map((key) => ({ key, events: buckets[key] }));
}

/** Events that start within `leadMin` minutes (or began less than 5 minutes ago) and have not been dismissed. */
export function startingSoon(events: CalEvent[], nowMs: number, leadMin: number, dismissed: ReadonlySet<string>): CalEvent[] {
  return events
    .filter((e) => !e.allDay && Number.isFinite(e.startMs) && !dismissed.has(e.id) && e.startMs - nowMs <= leadMin * 60_000 && nowMs - e.startMs < 5 * 60_000)
    .sort((a, b) => a.startMs - b.startMs);
}

export function minutesUntil(e: CalEvent, nowMs: number): number {
  return Math.max(0, Math.ceil((e.startMs - nowMs) / 60_000));
}

/** People on the invitation (organizer included, no duplicates). */
export function peopleCount(e: CalEvent): number {
  const seen = new Set<string>();
  for (const p of [e.organizer, ...e.attendees]) {
    const k = (p?.email || p?.name || "").trim().toLowerCase();
    if (k) {
      seen.add(k);
    }
  }
  return seen.size;
}

/** The app language, not the browser's: an English page shows English dates on a Turkish system too. */
function localeTag(lang: string): string {
  return lang === "tr" ? "tr-TR" : "en-US";
}

/** Intl formatting that never throws: a damaged time (NaN, out of range) gives "". */
function fmt(ms: number, lang: string, options: Intl.DateTimeFormatOptions): string {
  if (!Number.isFinite(ms)) {
    return "";
  }
  try {
    return new Intl.DateTimeFormat(localeTag(lang), options).format(ms);
  } catch {
    return "";
  }
}

export function timeRange(e: Pick<CalEvent, "startMs" | "endMs">, lang: string): string {
  // 24 h "16:42" in Turkish, "4:42 PM" (no leading zero) in English.
  const opts: Intl.DateTimeFormatOptions = { hour: lang === "tr" ? "2-digit" : "numeric", minute: "2-digit" };
  if (e.endMs > e.startMs) {
    return `${fmt(e.startMs, lang, opts)} \u2013 ${fmt(e.endMs, lang, opts)}`;
  }
  return fmt(e.startMs, lang, opts);
}

/** "Tue, Dec 22" / "Sal, 22 Ara" for a time: the weekday first, as people say it. */
export function meetingDayText(ms: number, lang: string): string {
  const weekday = fmt(ms, lang, { weekday: "short" });
  const day = fmt(ms, lang, { day: "numeric", month: "short" });
  return weekday && day ? `${weekday}, ${day}` : "";
}

export function dayLabel(e: CalEvent, lang: string): string {
  const day = e.allDay ? localDay(e.startDate) : null;
  return meetingDayText(day === null ? e.startMs : day + 12 * 3_600_000, lang);
}

/** "x minutes ago" as a key + number for the i18n dictionary. */
export function agoParts(at: number | null | undefined, nowMs: number): { key: "time.justNow" | "time.minAgo" | "time.hourAgo" | "time.dayAgo"; n: number } | null {
  if (!at) {
    return null;
  }
  const m = Math.floor((nowMs - at) / 60_000);
  if (m < 1) {
    return { key: "time.justNow", n: 0 };
  }
  if (m < 60) {
    return { key: "time.minAgo", n: m };
  }
  if (m < 1440) {
    return { key: "time.hourAgo", n: Math.floor(m / 60) };
  }
  return { key: "time.dayAgo", n: Math.floor(m / 1440) };
}

/** Why a pasted link cannot be right, as a short key; null when it looks fine. */
export function linkProblem(text: string): "empty" | "scheme" | null {
  const t = text.trim();
  if (!t) {
    return "empty";
  }
  return /^(https?|webcals?):\/\//iu.test(t) ? null : "scheme";
}

/** The steps still missing for a connector, as dictionary keys, shortest first. */
export function connectorSteps(c: Pick<CalConnector, "key" | "state">): Array<
  | "conn.step.google.install"
  | "conn.step.google.email"
  | "conn.step.google.signin"
  | "conn.step.ms.azure"
  | "conn.step.ms.install"
  | "conn.step.ms.login"
  | "conn.step.start"
  | "conn.step.noTool"
  | "conn.step.turnOn"
> {
  switch (c.state) {
    case "notInstalled":
      return c.key === "google" ? ["conn.step.google.install", "conn.step.google.email", "conn.step.google.signin"] : ["conn.step.ms.azure", "conn.step.ms.install", "conn.step.ms.login"];
    case "stopped":
    case "error":
      return ["conn.step.start"];
    case "noTool":
      return ["conn.step.noTool"];
    case "needsEmail":
      return ["conn.step.google.email"];
    case "off":
      return ["conn.step.turnOn"];
    default:
      return [];
  }
}

export function connectorBadge(state: ConnectorState): "ok" | "warn" | "muted" {
  if (state === "ready") {
    return "ok";
  }
  return state === "off" || state === "starting" ? "muted" : "warn";
}

/** Only .ics files, at most 5 MB. */
export function icsFileProblem(file: { name: string; size: number }): "notIcs" | "tooBig" | null {
  if (!/\.ics$/iu.test(file.name)) {
    return "notIcs";
  }
  return file.size > 5 * 1024 * 1024 ? "tooBig" : null;
}

export function isAdvertised(methods: readonly string[] | null | undefined, method: string): boolean {
  return Array.isArray(methods) && methods.includes(method);
}

/** Sources that failed their last read. */
export function failedCount(sources: CalSource[], connectors: CalConnector[]): number {
  return sources.filter((s) => s.enabled && s.lastOk === false).length + connectors.filter((c) => c.enabled && c.lastOk === false).length;
}

/** How many events the server left out of `polymind.calendar.events` (it sends at most `limit`, and says the total). */
export function hiddenEventCount(answer: { events?: unknown; total?: unknown; truncated?: unknown } | null | undefined): number {
  const shown = Array.isArray(answer?.events) ? answer.events.length : 0;
  const total = typeof answer?.total === "number" && Number.isFinite(answer.total) ? Math.floor(answer.total) : shown;
  return answer?.truncated === false ? 0 : Math.max(0, total - shown);
}
