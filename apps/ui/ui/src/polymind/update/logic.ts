// POLYMIND: update. Pure helpers for the update popup, the Updates card and the schedule (no DOM, no gateway).

export const FIRST_CHECK_MS = 15_000;
export const CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;
export const SNOOZE_MS = 24 * 60 * 60 * 1000;
/** After a check that could not reach the server (disconnected, timed out): wait this long before the next try. */
export const RETRY_MS = 5 * 60 * 1000;

export type UpdatePhase = "idle" | "downloading" | "ready" | "restarting" | "failed";
export type UpdateErrorInfo = { code: string; detail: string };
export type RunningTasks = { total: number; chat: number; council: number; recording: number; automation: number };

/** Answer of `polymind.update.status` / `check` / `install` / `restart`. */
export type UpdateState = {
  supported?: boolean;
  current: string;
  lastChecked: number | null;
  autoCheck: boolean;
  available: boolean;
  version: string | null;
  notes: string | null;
  skippedVersion: string | null;
  snoozedUntil: number | null;
  /** Server decision: newer version, not skipped, not snoozed. */
  notify: boolean;
  phase: UpdatePhase;
  installVersion: string | null;
  progress: { downloaded: number; total: number | null; percent: number | null } | null;
  error: UpdateErrorInfo | null;
  checkError: UpdateErrorInfo | null;
  running: RunningTasks;
  updated: { version: string; notes: string | null } | null;
  blocked?: boolean;
};

/**
 * When should the next automatic check run? `null` = never (switched off, or not connected to an updater).
 * First check shortly after start, then every 6 hours counted from the last check that really ran.
 */
export function nextCheckDelay(opts: {
  enabled: boolean;
  supported: boolean;
  lastRunAt: number | null;
  now: number;
  /** When the last attempt failed to reach the server; a failure never makes the next try sooner than RETRY_MS. */
  lastFailedAt?: number | null;
}): number | null {
  if (!opts.enabled || !opts.supported) {
    return null;
  }
  const due = opts.lastRunAt === null ? FIRST_CHECK_MS : Math.max(0, opts.lastRunAt + CHECK_INTERVAL_MS - opts.now);
  if (opts.lastFailedAt == null) {
    return due;
  }
  return Math.max(due, opts.lastFailedAt + RETRY_MS - opts.now, 0);
}

export type PopupMode = "available" | "downloading" | "ready" | "restarting" | "failed" | "hidden";

/** What the corner popup shows. `closed` = the user closed the failed/ready popup for this phase. */
export function popupMode(s: UpdateState | null, closed: boolean): PopupMode {
  if (!s || s.supported === false) {
    return "hidden";
  }
  if (s.phase === "restarting") {
    return closed ? "hidden" : "restarting";
  }
  if (s.phase === "downloading") {
    // hidden on request: the download goes on, and the popup comes back when it is ready or fails
    return closed ? "hidden" : s.phase;
  }
  if (s.phase === "failed" || s.phase === "ready") {
    return closed ? "hidden" : s.phase;
  }
  return s.available && s.notify ? "available" : "hidden";
}

/** The dot on the avatar menu's Settings item and on the Updates card. */
export function showUpdateDot(s: UpdateState | null): boolean {
  return Boolean(s && s.supported !== false && ((s.available && s.notify) || s.phase === "ready"));
}

const MARKUP = /^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|>\s*)/;

/** First lines of the release notes as plain text (markdown markers removed). Headings are skipped unless nothing else is there. */
export function notesPreview(notes: string | null | undefined, maxLines = 4, maxChars = 140): string[] {
  if (!notes) {
    return [];
  }
  const body: string[] = [];
  const headings: string[] = [];
  for (const raw of notes.split(/\r?\n/)) {
    const heading = /^\s{0,3}#{1,6}\s+/.test(raw);
    const line = raw
      .replace(MARKUP, "")
      .replace(/\*\*|__|`/g, "")
      .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
      .trim();
    if (!line) {
      continue;
    }
    (heading ? headings : body).push(line.length > maxChars ? `${line.slice(0, maxChars - 1).trimEnd()}…` : line);
  }
  return (body.length > 0 ? body : headings).slice(0, maxLines);
}

/** "2.4 MB"; with `decimalComma` (Turkish) "2,4 MB". */
export function formatBytes(n: number, decimalComma = false): string {
  if (!Number.isFinite(n) || n < 0) {
    return "";
  }
  if (n < 1024 * 1024) {
    return `${Math.max(1, Math.round(n / 1024))} KB`;
  }
  const mb = (n / (1024 * 1024)).toFixed(n < 10 * 1024 * 1024 ? 1 : 0);
  return `${decimalComma ? mb.replace(".", ",") : mb} MB`;
}

/** "Updating will stop N running tasks": the parts that are non-zero, for the dialog. */
export function runningBreakdown(r: RunningTasks): Array<{ key: "chat" | "council" | "recording" | "automation"; count: number }> {
  return (["chat", "council", "recording", "automation"] as const).map((key) => ({ key, count: r[key] })).filter((x) => x.count > 0);
}

/** Progress percent for the bar: a whole number between 0 and 100. */
export function clampPercent(p: number | null | undefined): number {
  return p == null || !Number.isFinite(p) ? 0 : Math.min(100, Math.max(0, Math.round(p)));
}
