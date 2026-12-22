// POLYMIND: pure helpers for the Systems page. Values come from the server, so unknown states and missing numbers fall back
// to safe labels instead of crashing the page.
import type { UpdateState } from "../update/logic.ts";
import type { SysKey } from "./strings.ts";

export type StatusKind = "ok" | "warn" | "danger" | "muted" | "running";

const MCP_STOPPED: { label: SysKey; kind: StatusKind } = { label: "mcpState_stopped", kind: "muted" };

const MCP_STATES: Record<string, { label: SysKey; kind: StatusKind }> = {
  running: { label: "mcpState_running", kind: "ok" },
  starting: { label: "mcpState_starting", kind: "running" },
  stopped: MCP_STOPPED,
  error: { label: "mcpState_error", kind: "danger" },
  disabled: { label: "mcpState_disabled", kind: "muted" },
};

/** Label key and badge kind for an MCP server state; a state this build does not know reads as stopped. */
export function mcpStateView(state: unknown): { label: SysKey; kind: StatusKind } {
  return (typeof state === "string" && Object.hasOwn(MCP_STATES, state) ? MCP_STATES[state] : undefined) ?? MCP_STOPPED;
}

/** Megabytes as gigabytes with one decimal under 10 GB, or null when the value is missing. */
export function gbText(mb: number | null | undefined, lang: "en" | "tr" = "en"): string | null {
  if (mb == null || !Number.isFinite(mb) || mb < 0) {
    return null;
  }
  const text = (mb / 1024).toFixed(mb >= 10 * 1024 ? 0 : 1);
  return lang === "tr" ? text.replace(".", ",") : text;
}

const ARCH_NAMES: Record<string, string> = {
  aarch64: "arm64",
  arm64: "arm64",
  x86_64: "x64",
  amd64: "x64",
  x86: "x86 (32-bit)",
  i686: "x86 (32-bit)",
};

/** Processor architecture as people know it: Apple silicon on a Mac, arm64 / x64 elsewhere (Rust reports "aarch64"). */
export function archName(arch: unknown, os?: unknown): string {
  if (typeof arch !== "string" || !arch.trim()) {
    return "";
  }
  const a = arch.trim().toLowerCase();
  if (os === "macos" && (a === "aarch64" || a === "arm64")) {
    return "Apple silicon";
  }
  if (os === "macos" && a === "x86_64") {
    return "Intel";
  }
  return (Object.hasOwn(ARCH_NAMES, a) ? ARCH_NAMES[a] : undefined) ?? arch.trim();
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

type Text = { key: SysKey; params?: Record<string, string | number> };

const OS_NAMES: Record<string, string> = { macos: "macOS", windows: "Windows", linux: "Linux" };

/** Display name of the server's operating system (as Rust reports it), or the raw value when this build does not know it. */
export function osName(os: unknown): string {
  if (typeof os !== "string") {
    return "";
  }
  return (Object.hasOwn(OS_NAMES, os) ? OS_NAMES[os] : undefined) ?? os;
}

/** Processor line: name plus thread count, the name alone when the count is unknown, "Unknown" without a name. */
export function cpuText(name: string | null | undefined, cores: number | null | undefined): Text {
  const n = typeof name === "string" ? name.trim() : "";
  if (!n) {
    return { key: "unknown" };
  }
  return typeof cores === "number" && Number.isFinite(cores) && cores > 0
    ? { key: cores === 1 ? "cpuValueOne" : "cpuValue", params: { name: n, n: cores } }
    : { key: "cpuValueName", params: { name: n } };
}

/** Disk line. A missing free value must not read as "0 GB free" (the disk would look full). */
export function diskText(freeGb: number | null | undefined, totalGb: number | null | undefined): Text {
  const ok = (v: number | null | undefined): v is number => typeof v === "number" && Number.isFinite(v) && v >= 0;
  if (!ok(totalGb) || totalGb <= 0) {
    return { key: "unknown" };
  }
  const total = Math.round(totalGb);
  return ok(freeGb) ? { key: "diskValue", params: { free: Math.round(Math.min(freeGb, totalGb)), total } } : { key: "diskValueTotal", params: { total } };
}

/** What the Updates row says, from the shared update state (the same state the corner popup and the Updates card show). */
export type UpdateLine = { kind: "none" } | ({ kind: "text" } & Text) | { kind: "error"; code: string; detail: string; install: boolean };

export function updateLine(s: UpdateState | null | undefined): UpdateLine {
  if (!s) {
    return { kind: "none" };
  }
  const v = s.installVersion ?? s.version ?? "";
  switch (s.phase) {
    case "downloading":
      return { kind: "text", key: v ? "updDownloading" : "updDownloadingNoVersion", params: { v } };
    case "restarting":
      return { kind: "text", key: "updRestarting" };
    case "ready":
      return { kind: "text", key: v ? "updReady" : "updReadyNoVersion", params: { v } };
    case "failed":
      return { kind: "error", code: s.error?.code ?? "other", detail: s.error?.detail ?? "", install: true };
    default:
      break;
  }
  if (s.checkError) {
    return { kind: "error", code: s.checkError.code, detail: s.checkError.detail, install: false };
  }
  if (s.available) {
    return s.version ? { kind: "text", key: "updAvailable", params: { v: s.version } } : { kind: "text", key: "updAvailableNoVersion" };
  }
  if (s.lastChecked) {
    return s.current ? { kind: "text", key: "updUpToDate", params: { v: s.current } } : { kind: "text", key: "updUpToDateNoVersion" };
  }
  return { kind: "text", key: "updNotChecked" };
}

/** True when the Updates card has something to act on (install, restart, retry). */
export function updateNeedsCard(s: UpdateState | null | undefined): boolean {
  return Boolean(s && (s.available || s.phase !== "idle"));
}
