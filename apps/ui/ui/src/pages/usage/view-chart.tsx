import { createMemo, createSignal, For, Show } from "solid-js";
import { createEmptyCostUsageTotals } from "../../../../src/infra/session-cost-usage-totals.js";
import { getLocale, t } from "../../lib/reactive/i18n.ts";
import { createMediaQuery } from "../../lib/reactive/platform.ts";
import { useProviderDisplayLabel } from "../../lib/reactive/provider-presentation.tsx";
import "../../components/tooltip.ts";
import { formatUsageTokens, formatDayLabel, formatFullDate, formatUsagePercent } from "./metrics.ts";
import { type ProviderSeries, UNASSIGNED_SERIES_COLOR } from "./provider-series.ts";
import type { CostDailyEntry, UsageProps, UsageTotals } from "./types.ts";

function tokenCategory<Key extends "output" | "input" | "cacheWrite" | "cacheRead">(
  key: Key,
  hintKey: string,
  short: string,
) {
  return {
    key,
    className: `usage-token-${key.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`)}`,
    labelKey: `usage.breakdown.${key}`,
    hintKey,
    short,
  };
}

export const USAGE_TOKEN_CATEGORIES = [
  tokenCategory("output", "usage.details.assistantOutputTokens", "Out"),
  tokenCategory("input", "usage.details.userToolInputTokens", "In"),
  tokenCategory("cacheWrite", "usage.details.tokensWrittenToCache", "CW"),
  tokenCategory("cacheRead", "usage.details.tokensReadFromCache", "CR"),
] as const;

type UsageChartRange = { startDate: string; endDate: string; complete: boolean };

type ChartSeries = { id: string; label: string; color: string; values: number[] };

const TOKEN_TYPE_COLORS = {
  output: "var(--accent)",
  input: "var(--ok)",
  cacheWrite: "var(--warn)",
  cacheRead: "var(--info)",
} as const;

function niceCeiling(value: number): number {
  if (value <= 0) {
    return 0;
  }
  const step = 10 ** Math.floor(Math.log10(value));
  return ([1, 2, 5, 10].find((factor) => factor * step >= value * (1 - 1e-9)) ?? 10) * step;
}

export function DailyChartCompact(props: {
  dailyEntries: CostDailyEntry[];
  selectedDays: string[];
  chartMode: "tokens";
  dailyChartMode: UsageProps["display"]["dailyChartMode"];
  providerSeries: ProviderSeries[];
  onSelectDay: UsageProps["callbacks"]["filters"]["onSelectDay"];
  range: UsageChartRange;
}) {
  const providerDisplayLabel = useProviderDisplayLabel();
  const calendar = createMemo((): { days: CostDailyEntry[]; pending: Set<string> } => {
    const daily = props.dailyEntries;
    const range = props.range;
    const start = Date.parse(range.startDate);
    const end = Date.parse(range.endDate);
    const count = (end - start) / 86_400_000 + 1;
    if (!Number.isInteger(count) || count < 1 || count > 366) {
      return { days: daily.toSorted((a, b) => a.date.localeCompare(b.date)), pending: new Set() };
    }
    const recorded = new Map(daily.map((day) => [day.date, day]));
    const pending = new Set<string>();
    const days = Array.from({ length: count }, (_, index) => {
      const date = new Date(start + index * 86_400_000).toISOString().slice(0, 10);
      const day = recorded.get(date);
      if (!day && !range.complete) {
        pending.add(date);
      }
      return day ?? { ...createEmptyCostUsageTotals(), date };
    });
    return { days, pending };
  });
  const days = () => calendar().days;
  // POLYMIND: usage ("All" starts at 1970-01-01: show the first day with data instead)
  const rangeStart = () =>
    props.range.startDate === "1970-01-01"
      ? (props.dailyEntries.map((day) => day.date).toSorted()[0] ?? props.range.endDate)
      : props.range.startDate;
  const dates = createMemo(() => days().map((day) => day.date));
  const dayTotal = (day: CostDailyEntry | undefined) => day?.totalTokens ?? 0;
  const measure = (value: number) => formatUsageTokens(value);
  const axisLabel = (value: number) => formatUsageTokens(value);
  const series = createMemo((): ChartSeries[] => {
    const daily = days();
    if (props.dailyChartMode === "by-type") {
      return USAGE_TOKEN_CATEGORIES.map(({ key, labelKey }) => ({
        id: key,
        label: t(labelKey),
        color: TOKEN_TYPE_COLORS[key],
        values: daily.map((day) => day[key] ?? 0),
      })).filter(
        (entry) => entry.id === "output" || entry.id === "input" || entry.values.some((v) => v > 0),
      );
    }
    if (props.dailyChartMode === "by-provider") {
      const providers = props.providerSeries
        .map((provider) => ({
          id: provider.id,
          label: providerDisplayLabel(provider.id),
          color: provider.color,
          values: daily.map((day) => provider.byDate.get(day.date)?.tokens ?? 0),
        }))
        .filter((entry) => entry.values.some((value) => value > 0));
      const other = daily.map((day, index) => {
        const total = dayTotal(day);
        const rest = total - providers.reduce((sum, entry) => sum + (entry.values[index] ?? 0), 0);
        return rest > total * 0.001 ? rest : 0;
      });
      if (other.some((value) => value > 0)) {
        providers.push({
          id: "other",
          label: t("usage.daily.other"),
          color: UNASSIGNED_SERIES_COLOR,
          values: other,
        });
      }
      return providers;
    }
    return [
      {
        id: "total",
        label: t("usage.metrics.tokens"),
        color: "var(--accent)",
        values: daily.map(dayTotal),
      },
    ];
  });
  const totals = createMemo(() =>
    dates().map((_, index) => series().reduce((sum, entry) => sum + (entry.values[index] ?? 0), 0)),
  );
  const scale = createMemo(() => niceCeiling(Math.max(...totals(), 0)));
  const sharesKnown = () => props.range.complete;
  const shares = createMemo(() => {
    const sum = totals().reduce((total, value) => total + value, 0);
    return series().map((entry) => ({
      id: entry.id,
      label: entry.label,
      color: entry.color,
      share: sum > 0 ? entry.values.reduce((total, value) => total + value, 0) / sum : 0,
    }));
  });
  const selected = createMemo(() => new Set(props.selectedDays));
  const [hover, setHover] = createSignal<{ index: number } | null>(null);
  const narrow = createMediaQuery("(max-width: 360px)");
  const labelEvery = createMemo(() => Math.max(1, Math.ceil(dates().length / (narrow() ? 5 : 7))));
  const dimmed = (index: number) => {
    const active = hover();
    return active
      ? active.index !== index
      : selected().size > 0 && !selected().has(dates()[index] ?? "");
  };
  const dayLabel = (index: number, dateLabel: string) => {
    const day = days()[index];
    if (day && calendar().pending.has(day.date)) {
      return `${dateLabel}: ${t("usage.daily.pending")}`;
    }
    const tokens = `${formatUsageTokens(day?.totalTokens ?? 0)} ${t("usage.metrics.tokens").toLowerCase()}`;
    const requests = `${(day?.requests ?? 0).toLocaleString()} ${t("usage.overview.requestsAbbrev")}`;
    return `${dateLabel}: ${tokens}, ${requests}`;
  };
  const tipPosition = (index: number) => {
    const share = (index + 0.5) / Math.max(1, dates().length);
    return {
      left: `${share * 100}%`,
      transform: `translateX(${share < 0.15 ? "-10%" : share > 0.85 ? "-90%" : "-50%"})`,
    };
  };
  return (
    <div class="daily-chart-compact">
      <div class="daily-chart-header">
        <div class="card-title">
          {t("usage.daily.tokensTitle")}
          <div class="card-sub daily-chart-range">
            {formatFullDate(rangeStart())} – {formatFullDate(props.range.endDate)}
          </div>
        </div>
      </div>
      <Show
        when={dates().length > 0}
        fallback={<div class="usage-empty-block">{t("usage.empty.noData")}</div>}
      >
        <div class="daily-chart">
          <div class="daily-chart-scale" aria-hidden="true">
            <span>{axisLabel(scale())}</span>
            <span>{axisLabel(scale() / 2)}</span>
            <span>{axisLabel(0)}</span>
          </div>
          <div class="daily-chart-plot" onPointerLeave={() => setHover(null)}>
            <div class="daily-chart-bars" style={{ "--daily-columns": String(dates().length) }}>
              <For each={dates()} keyed={false}>
                {(date, index) => {
                  const dateLabel = createMemo(() => {
                    getLocale();
                    return formatFullDate(date());
                  });
                  return (
                    <button
                      type="button"
                      class={[
                        "daily-bar-wrapper",
                        {
                          selected: selected().has(date()),
                          "daily-bar-wrapper--dim": dimmed(index),
                          "daily-bar-wrapper--pending": calendar().pending.has(date()),
                        },
                      ]}
                      aria-pressed={selected().has(date()) ? "true" : "false"}
                      aria-label={dayLabel(index, dateLabel())}
                      onPointerEnter={() => setHover({ index })}
                      onFocus={() => setHover({ index })}
                      onBlur={() => setHover(null)}
                      onKeyDown={(event: KeyboardEvent) => {
                        if (event.key === "Enter" || event.key === " ") {
                          event.preventDefault();
                          props.onSelectDay(date(), event.shiftKey, dates());
                        }
                      }}
                      onClick={(event: MouseEvent) =>
                        props.onSelectDay(date(), event.shiftKey, dates())
                      }
                    >
                      <span
                        class={["daily-bar", { "daily-bar--empty": !totals()[index] }]}
                        style={{
                          height: `${scale() > 0 ? (((totals()[index] ?? 0) / scale()) * 100).toFixed(2) : 0}%`,
                        }}
                      >
                        <For
                          each={series().filter((entry) => (entry.values[index] ?? 0) > 0)}
                          keyed={(entry) => entry.id}
                        >
                          {(entry) => (
                            <span
                              class="cost-segment"
                              style={{
                                background: entry().color,
                                "flex-grow": String(entry().values[index] ?? 0),
                              }}
                            />
                          )}
                        </For>
                      </span>
                      <span
                        class={[
                          "daily-bar-label",
                          { "daily-bar-label--hidden": index % labelEvery() !== 0 },
                        ]}
                      >
                        {index % labelEvery() === 0 ? formatDayLabel(date()) : ""}
                      </span>
                    </button>
                  );
                }}
              </For>
            </div>
            <Show when={hover()}>
              {(active) => (
                <div class="daily-chart-tip" role="status" style={tipPosition(active().index)}>
                  <strong>
                    {formatFullDate(dates()[active().index] ?? "")} ·{" "}
                    {calendar().pending.has(dates()[active().index] ?? "")
                      ? t("usage.daily.pending")
                      : measure(dayTotal(days()[active().index]))}
                  </strong>
                  <Show when={series().length > 1}>
                    <For each={series().filter((entry) => (entry.values[active().index] ?? 0) > 0)}>
                      {(entry) => (
                        <span>
                          <i style={{ background: entry.color }} />
                          {entry.label}
                          <b>{measure(entry.values[active().index] ?? 0)}</b>
                        </span>
                      )}
                    </For>
                  </Show>
                </div>
              )}
            </Show>
          </div>
        </div>
        <Show when={shares().length > 1}>
          <ul class="daily-chart-legend">
            <For each={shares().toSorted((a, b) => b.share - a.share)}>
              {(entry) => (
                <li>
                  <span class="daily-chart-legend__key" style={{ background: entry.color }} />
                  {entry.label}
                  <Show when={sharesKnown()}>
                    <b>{formatUsagePercent(entry.share * 100, entry.share < 0.1 ? 1 : 0)}</b>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </Show>
    </div>
  );
}

export function CostBreakdownCompact(props: { totals: UsageTotals; mode: "tokens" }) {
  const state = createMemo(() => {
    const totals = props.totals;
    const total = totals.totalTokens || 1;
    const categories = USAGE_TOKEN_CATEGORIES.filter(
      ({ key }) => key === "output" || key === "input" || (totals[key] ?? 0) > 0,
    ).map(({ key, className, labelKey }) => {
      const value = totals[key] ?? 0;
      return {
        className,
        labelKey,
        percentage: (value / total) * 100,
        formatted: formatUsageTokens(value),
      };
    });

    return { categories, totals };
  });
  return (
    <div class="cost-breakdown cost-breakdown-compact">
      <div class="cost-breakdown-header">
        {t("usage.breakdown.tokensByType")}
      </div>
      <div class="cost-breakdown-bar">
        <For each={state().categories}>
          {({ className, labelKey, percentage, formatted }) => (
            <div
              class={["cost-segment", className]}
              style={{ width: `${percentage.toFixed(1)}%` }}
              title={`${t(labelKey)}: ${formatted}`}
            />
          )}
        </For>
      </div>
      <div class="cost-breakdown-legend">
        <For each={state().categories}>
          {({ className, labelKey, formatted }) => (
            <span class="legend-item">
              <span class={["legend-dot", className]} />
              {t(labelKey)} {formatted}
            </span>
          )}
        </For>
      </div>
      <div class="cost-breakdown-total">
        {t("usage.breakdown.total")}:{" "}
        {formatUsageTokens(state().totals.totalTokens)}
      </div>
    </div>
  );
}
