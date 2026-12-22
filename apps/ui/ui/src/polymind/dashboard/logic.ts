// POLYMIND: pure helpers for the Dashboard page. The server answer comes over the wire, so every lookup tolerates values a
// newer or older server may send (an unknown health, job status or kind) instead of crashing the page.
import type { DashKey } from "./strings.ts";

export type StatusKind = "ok" | "warn" | "danger" | "muted" | "running";

const HEALTH_UNKNOWN: { label: DashKey; kind: StatusKind } = { label: "healthUnknown", kind: "muted" };

const HEALTH: Record<string, { label: DashKey; kind: StatusKind }> = {
  ok: { label: "healthOk", kind: "ok" },
  no_key: { label: "healthNoKey", kind: "warn" },
  auth_error: { label: "healthAuth", kind: "danger" },
  rate_limited: { label: "healthRate", kind: "warn" },
  down: { label: "healthDown", kind: "danger" },
  not_installed: { label: "healthNotInstalled", kind: "muted" },
  unknown: HEALTH_UNKNOWN,
};

/** Label key and badge kind for a provider health value; anything unknown reads as "not tested yet". */
export function healthView(health: unknown): { label: DashKey; kind: StatusKind } {
  return (typeof health === "string" && Object.hasOwn(HEALTH, health) ? HEALTH[health] : undefined) ?? HEALTH_UNKNOWN;
}

const STATUS_KEYS = new Set<string>(["completed", "failed", "cancelled", "queued", "running", "succeeded"]);

/**
 * Whether the "No model is ready yet" setup hint shows. It used to need zero sessions as well, so it never appeared once
 * any session existed (the main session always does), even with every provider off.
 */
export function needsSetupNudge(providers: { freeModels?: unknown; healthy?: unknown } | null | undefined): boolean {
  const n = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);
  return Boolean(providers) && n(providers?.freeModels) === 0 && n(providers?.healthy) === 0;
}

/** Translation key for a council or studio status, or null when the status has no translation (shown as sent). */
export function statusKey(status: unknown): DashKey | null {
  return typeof status === "string" && STATUS_KEYS.has(status) ? (`st_${status}` as DashKey) : null;
}

/** Badge kind for a studio job status. */
export function jobStatusKind(status: unknown): StatusKind {
  switch (status) {
    case "succeeded":
      return "ok";
    case "failed":
      return "danger";
    case "running":
    case "queued":
      return "running";
    default:
      return "muted";
  }
}

/** Badge kind for a council session status. */
export function councilStatusKind(status: unknown): StatusKind {
  return status === "completed" ? "ok" : status === "failed" ? "danger" : "muted";
}

const KINDS = new Set<string>(["image", "video", "speech", "transcription", "music"]);

/** Translation key for a studio job kind, or null for a kind this build does not know. */
export function kindKey(kind: unknown): DashKey | null {
  return typeof kind === "string" && KINDS.has(kind) ? (`k_${kind}` as DashKey) : null;
}

/** Title line of a studio job: the prompt, the file name for a transcription (its prompt is the input file path), or null. */
export function jobTitle(kind: unknown, prompt: unknown): string | null {
  const text = typeof prompt === "string" ? prompt.trim() : "";
  if (!text) {
    return null;
  }
  if (kind === "transcription" && /[\\/]/.test(text)) {
    const name = text.split(/[\\/]/).filter(Boolean).pop();
    return name ?? text;
  }
  return text;
}

/** Council report time `YYYY-MM-DD_HH-MM-SS` (written in the server's local time) as `YYYY-MM-DD HH:MM`, or "" if unreadable. */
export function councilWhen(timestamp: unknown): string {
  const m = typeof timestamp === "string" ? /^(\d{4}-\d{2}-\d{2})_(\d{2})-(\d{2})/.exec(timestamp) : null;
  return m ? `${m[1]} ${m[2]}:${m[3]}` : "";
}

/** Milliseconds until the next local midnight (DST-safe: built from the calendar date, not by adding 24 h). */
export function msUntilNextLocalDay(now = new Date()): number {
  const next = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime();
  return Math.max(1_000, next - now.getTime());
}

/**
 * Coalesces bursts of events into one refresh: waits `delayMs` after the last event, but never longer than `maxWaitMs`
 * after the first one, so a long stream of events (a chat answering token by token) still refreshes the page.
 */
export function createRefreshThrottle(fn: () => void, delayMs = 1200, maxWaitMs = 5000) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let firstAt: number | null = null;
  const fire = () => {
    timer = undefined;
    firstAt = null;
    fn();
  };
  return {
    poke() {
      const now = Date.now();
      firstAt ??= now;
      clearTimeout(timer);
      timer = setTimeout(fire, Math.max(0, Math.min(delayMs, firstAt + maxWaitMs - now)));
    },
    dispose() {
      clearTimeout(timer);
      timer = undefined;
      firstAt = null;
    },
  };
}
