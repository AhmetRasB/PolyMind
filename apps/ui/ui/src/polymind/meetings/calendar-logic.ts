// POLYMIND: pure helpers of the calendar panel (no gateway, no DOM) so they can be unit tested.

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

/** Last instant that still belongs to the event (all-day events end at the start of the day after their last day). */
function endOf(e: CalEvent): number {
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
  const sorted = [...events].sort((a, b) => a.startMs - b.startMs || a.title.localeCompare(b.title));
  for (const e of sorted) {
    if (endOf(e) <= nowMs) {
      continue;
    }
    if (!e.allDay && e.startMs <= nowMs) {
      buckets.now.push(e);
    } else if (e.startMs < tomorrow) {
      buckets.today.push(e);
    } else if (e.startMs < dayAfter) {
      buckets.tomorrow.push(e);
    } else if (e.startMs < weekEnd) {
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
    .filter((e) => !e.allDay && !dismissed.has(e.id) && e.startMs - nowMs <= leadMin * 60_000 && nowMs - e.startMs < 5 * 60_000)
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

function localeTag(lang: string): string | undefined {
  return lang === "tr" ? "tr-TR" : undefined;
}

export function timeRange(e: CalEvent, lang: string): string {
  const f = new Intl.DateTimeFormat(localeTag(lang), { hour: "2-digit", minute: "2-digit" });
  if (e.endMs > e.startMs) {
    return `${f.format(e.startMs)} - ${f.format(e.endMs)}`;
  }
  return f.format(e.startMs);
}

export function dayLabel(e: CalEvent, lang: string): string {
  const d = e.allDay && e.startDate ? new Date(`${e.startDate}T12:00:00`) : new Date(e.startMs);
  return new Intl.DateTimeFormat(localeTag(lang), { weekday: "short", day: "numeric", month: "short" }).format(d);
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
