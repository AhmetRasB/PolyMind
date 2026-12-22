// POLYMIND: pure helpers for the Dashboard page. The server answer comes over the wire, so every lookup tolerates values a
// newer or older server may send (an unknown health, job status or kind) instead of crashing the page.
import type { DashKey } from "./strings.ts";

export type StatusKind = "ok" | "warn" | "danger" | "muted" | "running";

const HEALTH: Record<string, { label: DashKey; kind: StatusKind }> = {
  ok: { label: "healthOk", kind: "ok" },
  no_key: { label: "healthNoKey", kind: "warn" },
  auth_error: { label: "healthAuth", kind: "danger" },
  rate_limited: { label: "healthRate", kind: "warn" },
  down: { label: "healthDown", kind: "danger" },
  not_installed: { label: "healthNotInstalled", kind: "muted" },
  unknown: { label: "healthUnknown", kind: "muted" },
};

/** Label key and badge kind for a provider health value; anything unknown reads as "not tested yet". */
export function healthView(health: unknown): { label: DashKey; kind: StatusKind } {
  return (typeof health === "string" && Object.hasOwn(HEALTH, health) ? HEALTH[health] : undefined) ?? HEALTH.unknown;
}

const STATUS_KEYS = new Set<string>(["completed", "failed", "cancelled", "queued", "running", "succeeded"]);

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
