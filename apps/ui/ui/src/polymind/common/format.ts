// POLYMIND: number and size formatting shared by the hub pages (no money, ever).
export function formatBytes(n: number | null | undefined): string {
  if (n == null || !Number.isFinite(n)) {
    return "-";
  }
  if (n < 1024) {
    return `${Math.round(n)} B`;
  }
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  // 1023.7 KB would round to "1024 KB": move up a unit when the rounded value reaches 1024.
  while (Math.round(v) >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v >= 100 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

export function formatCount(n: number | null | undefined): string {
  if (n == null || !Number.isFinite(n)) {
    return "-";
  }
  // Thresholds compare the rounded value, so 999 999 reads "1.0M" (not "1000k") and 9 960 reads "10k" (not "10.0k").
  if (Math.round(n / 1000) >= 1000) {
    return `${(n / 1_000_000).toFixed(n >= 9_950_000 ? 0 : 1)}M`;
  }
  if (n >= 9_950) {
    return `${Math.round(n / 1000)}k`;
  }
  if (n >= 999.5) {
    return `${(n / 1000).toFixed(1)}k`;
  }
  return String(Math.round(n));
}

export function formatDuration(ms: number): string {
  const s = Math.floor(ms / 1000);
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) {
    return `${d}d ${h}h`;
  }
  if (h > 0) {
    return `${h}h ${m}m`;
  }
  return m > 0 ? `${m}m` : `${s}s`;
}

/** Start of the user's local day in unix ms (the server counts "today" from here). */
export function localDayStart(now = new Date()): number {
  return new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
}
