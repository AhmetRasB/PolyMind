// POLYMIND: number and size formatting shared by the hub pages (no money, ever).
// `lang` "tr" writes Turkish numbers: a decimal comma ("1,5 MB") and Turkish short units ("3,0 B" = bin, "1,2 Mn").

export type NumLang = "en" | "tr";

/** Decimal comma for Turkish. */
export function localDecimal(text: string, lang: NumLang = "en"): string {
  return lang === "tr" ? text.replace(".", ",") : text;
}

export function formatBytes(n: number | null | undefined, lang: NumLang = "en"): string {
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
  return `${localDecimal(v >= 100 ? String(Math.round(v)) : v.toFixed(1), lang)} ${units[i]}`;
}

export function formatCount(n: number | null | undefined, lang: NumLang = "en"): string {
  if (n == null || !Number.isFinite(n)) {
    return "-";
  }
  // Thresholds compare the rounded value, so 999 999 reads "1.0M" (not "1000k") and 9 960 reads "10k" (not "10.0k").
  const k = lang === "tr" ? " B" : "k";
  const m = lang === "tr" ? " Mn" : "M";
  if (Math.round(n / 1000) >= 1000) {
    return `${localDecimal((n / 1_000_000).toFixed(n >= 9_950_000 ? 0 : 1), lang)}${m}`;
  }
  if (n >= 9_950) {
    return `${Math.round(n / 1000)}${k}`;
  }
  if (n >= 999.5) {
    return `${localDecimal((n / 1000).toFixed(1), lang)}${k}`;
  }
  return String(Math.round(n));
}

const DURATION_UNITS = {
  en: { d: "d", h: "h", m: "m", s: "s" },
  tr: { d: " gün", h: " sa", m: " dk", s: " sn" },
} as const;

/** "2d 3h", "1h 5m", "4m", "12s"; with `lang` "tr": "2 gün 3 sa", "1 sa 5 dk", "4 dk", "12 sn". Not a number or negative: "-". */
export function formatDuration(ms: number, lang: "en" | "tr" = "en"): string {
  if (!Number.isFinite(ms) || ms < 0) {
    return "-";
  }
  const u = DURATION_UNITS[lang] ?? DURATION_UNITS.en;
  const s = Math.floor(ms / 1000);
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) {
    return `${d}${u.d} ${h}${u.h}`;
  }
  if (h > 0) {
    return `${h}${u.h} ${m}${u.m}`;
  }
  return m > 0 ? `${m}${u.m}` : `${s}${u.s}`;
}

/** Start of the user's local day in unix ms (the server counts "today" from here). */
export function localDayStart(now = new Date()): number {
  return new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
}
