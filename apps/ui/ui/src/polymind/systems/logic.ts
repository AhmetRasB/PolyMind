// POLYMIND: pure helpers for the Systems page. Values come from the server, so unknown states and missing numbers fall back
// to safe labels instead of crashing the page.
import type { SysKey } from "./strings.ts";

export type StatusKind = "ok" | "warn" | "danger" | "muted" | "running";

const MCP_STATES: Record<string, { label: SysKey; kind: StatusKind }> = {
  running: { label: "mcpState_running", kind: "ok" },
  starting: { label: "mcpState_starting", kind: "running" },
  stopped: { label: "mcpState_stopped", kind: "muted" },
  error: { label: "mcpState_error", kind: "danger" },
  disabled: { label: "mcpState_disabled", kind: "muted" },
};

/** Label key and badge kind for an MCP server state; a state this build does not know reads as stopped. */
export function mcpStateView(state: unknown): { label: SysKey; kind: StatusKind } {
  return (typeof state === "string" && Object.hasOwn(MCP_STATES, state) ? MCP_STATES[state] : undefined) ?? MCP_STATES.stopped;
}

/** Megabytes as gigabytes with one decimal under 10 GB, or null when the value is missing. */
export function gbText(mb: number | null | undefined): string | null {
  if (mb == null || !Number.isFinite(mb) || mb < 0) {
    return null;
  }
  return (mb / 1024).toFixed(mb >= 10 * 1024 ? 0 : 1);
}

/** Uptime as a translation key plus its numbers: the two largest units, like the shared formatter, but translatable. */
export function uptimeParts(ms: number): { key: SysKey; params: Record<string, number> } {
  const s = Math.max(0, Math.floor((Number.isFinite(ms) ? ms : 0) / 1000));
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) {
    return { key: "uptimeDays", params: { d, h } };
  }
  if (h > 0) {
    return { key: "uptimeHours", params: { h, m } };
  }
  return m > 0 ? { key: "uptimeMinutes", params: { m } } : { key: "uptimeSeconds", params: { s } };
}
