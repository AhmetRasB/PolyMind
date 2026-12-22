import { normalizeLowercaseStringOrEmpty } from "@openclaw/normalization-core/string-coerce";
import type { SessionsUsageAggregates } from "../../../../src/shared/usage-types.js";
import { t } from "../../i18n/index.ts";
import { registerUsageEnglish } from "../../i18n/locales/en-usage.ts";
import {
  createMsFormatter,
  formatCompactTokenCount,
  formatNumber,
  formatTimeMs,
} from "../../lib/format.ts";

registerUsageEnglish();

const CHARS_PER_TOKEN = 4;
const dayLabelFormatter = createMsFormatter({ month: "short", day: "numeric", timeZone: "UTC" });
const fullDateFormatter = createMsFormatter({
  month: "long",
  day: "numeric",
  year: "numeric",
  timeZone: "UTC",
});

function charsToTokens(chars: number): number {
  return Math.round(chars / CHARS_PER_TOKEN);
}

function formatUsageTokens(n: number): string {
  return formatCompactTokenCount(n, { thousandsSuffix: "K", trimTrailingZero: false });
}

function formatHourLabel(hour: number): string {
  const date = new Date(Date.UTC(1970, 0, 1, hour));
  return formatTimeMs(date.getTime(), { hour: "numeric", timeZone: "UTC" });
}

function buildPeakErrorHours(hourMsgs: number[], hourErrors: number[]) {
  return hourMsgs
    .map((msgs, hour) => ({
      hour,
      msgs,
      errors: hourErrors[hour] ?? 0,
      rate: msgs > 0 ? (hourErrors[hour] ?? 0) / msgs : 0,
    }))
    .filter((entry) => entry.msgs > 0 && entry.errors > 0)
    .toSorted((a, b) => b.rate - a.rate)
    .slice(0, 5)
    .map((entry) => ({
      label: formatHourLabel(entry.hour),
      value: formatUsagePercent(entry.rate * 100, 2),
      weight: entry.rate,
      sub: `${Math.round(entry.errors).toLocaleString()} ${normalizeLowercaseStringOrEmpty(t("usage.overview.errors"))} · ${Math.round(entry.msgs).toLocaleString()} ${t("usage.overview.messagesAbbrev")}`,
    }));
}

function parseYmdDate(dateStr: string): Date | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dateStr);
  if (!match) {
    return null;
  }
  const year = Number(match[1]);
  const month = Number(match[2]) - 1;
  const day = Number(match[3]);
  const date = new Date(Date.UTC(year, month, day));
  return date.getUTCFullYear() === year && date.getUTCMonth() === month && date.getUTCDate() === day
    ? date
    : null;
}

function formatDayLabel(dateStr: string): string {
  const date = parseYmdDate(dateStr);
  if (!date) {
    return dateStr;
  }
  return dayLabelFormatter(date.getTime());
}

function formatFullDate(dateStr: string): string {
  const date = parseYmdDate(dateStr);
  if (!date) {
    return dateStr;
  }
  return fullDateFormatter(date.getTime());
}

type UsageInsightStats = {
  durationCount: number;
  avgDurationMs: number;
  throughputTokensPerMin?: number;
  errorRate: number;
};

export function usageThroughputStats(
  { latency, dailyLatency }: Pick<SessionsUsageAggregates, "latency" | "dailyLatency">,
  selectedDays: readonly string[],
): Pick<UsageInsightStats, "throughputTokensPerMin"> {
  const samples = selectedDays.length
    ? (dailyLatency ?? []).filter((day) => selectedDays.includes(day.date))
    : latency
      ? [latency]
      : [];
  let activeMs = 0;
  let tokens = 0;
  for (const sample of samples) {
    activeMs += sample.timedMs ?? 0;
    tokens += sample.timedTokens ?? 0;
  }
  if (activeMs <= 0) {
    return {};
  }
  const minutes = activeMs / 60_000;
  return { throughputTokensPerMin: tokens / minutes };
}

export type { UsageInsightStats };
export {
  buildPeakErrorHours,
  charsToTokens,
  formatDayLabel,
  formatFullDate,
  formatUsageTokens,
};

/**
 * POLYMIND: a percentage (0-100) in the UI language: "0.00%" in English, "%0,00" in Turkish. `toFixed()+"%"` gave
 * Turkish users an English number.
 */
export function formatUsagePercent(percent: number, digits: number): string {
  const value = Number.isFinite(percent) ? percent / 100 : 0;
  return formatNumber(value, {
    style: "percent",
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}

/** A plain decimal number in the UI language ("12.5" / "12,5"), for texts that add their own "%". */
export function formatUsageDecimal(value: number, digits: number): string {
  return formatNumber(Number.isFinite(value) ? value : 0, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}
