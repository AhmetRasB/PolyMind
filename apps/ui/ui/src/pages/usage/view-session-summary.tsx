import { For } from "solid-js";
import { formatDurationCompact } from "../../lib/format-duration.ts";
import { formatDateTimeRangeMs, formatMs } from "../../lib/reactive/format.ts";
import { getLocale, t } from "../../lib/reactive/i18n.ts";
import type { ParsedSessionLog } from "./helpers.ts";
import { formatUsagePercent, formatUsageTokens } from "./metrics.ts";
import type { UsageSessionEntry } from "./types.ts";
import { renderInsightList } from "./view-overview.tsx";

export function renderSessionSummary(
  session: UsageSessionEntry,
  filteredUsage?: UsageSessionEntry["usage"],
  filteredLogs?: ParsedSessionLog[] | null,
) {
  const usage = filteredUsage || session.usage;
  if (!usage) {
    return <div class="usage-empty-block">{t("usage.details.noUsageData")}</div>;
  }

  const formatActivitySpan = (first?: number, last?: number): string => {
    if (!first || !last) {
      return first || last ? formatMs((first || last)!) : t("usage.common.emptyValue");
    }
    return formatDateTimeRangeMs(first, last);
  };
  const hasInterval = filteredLogs !== undefined;
  const datedLogs = filteredLogs?.filter(({ log }) => log.timestamp > 0);
  const messageCounts = !hasInterval
    ? usage.messageCounts
    : datedLogs?.length
      ? datedLogs.reduce(
          (counts, { log: { role } }) => {
            if (role === "user" || role === "assistant") {
              counts[role] += 1;
              counts.total += 1;
            }
            return counts;
          },
          { total: 0, user: 0, assistant: 0 },
        )
      : undefined;

  const badges = [
    session.channel && `channel:${session.channel}`,
    session.agentId && `agent:${session.agentId}`,
    (session.modelProvider || session.providerOverride) &&
      `provider:${session.modelProvider ?? session.providerOverride}`,
    session.model && `model:${session.model}`,
  ].filter(Boolean);

  const modelItems =
    usage.modelUsage?.slice(0, 6).map((entry) => ({
      label: entry.model ?? t("usage.common.unknown"),
      value: formatUsageTokens(entry.totals.totalTokens),
      weight: entry.totals.totalTokens,
      sub: `${entry.count.toLocaleString(getLocale())} ${t("usage.overview.requestsAbbrev")}`,
    })) ?? [];
  const cards = [
    {
      labelKey: "usage.overview.requests",
      value: messageCounts?.total ?? (hasInterval ? t("usage.common.emptyValue") : 0),
      meta: (
        <>
          {" "}
          {hasInterval && !messageCounts
            ? t("usage.common.emptyValue")
            : t("usage.overview.requestCounts", {
                ok: (messageCounts?.assistant ?? 0).toLocaleString(getLocale()),
                failed: (usage.messageCounts?.errors ?? 0).toLocaleString(getLocale()),
              })}
          {hasInterval ? (
            <>
              {" "}
              <br />
              {t("usage.details.loadedIntervalMessages")}{" "}
            </>
          ) : undefined}{" "}
        </>
      ),
    },
    {
      labelKey: "usage.overview.avgLatency",
      value: usage.latency ? formatDurationCompact(usage.latency.avgMs) : t("usage.common.emptyValue"),
      meta: (
        <>
          {" "}
          {usage.latency ? `p95 ${formatDurationCompact(usage.latency.p95Ms ?? usage.latency.maxMs)}` : ""}{" "}
        </>
      ),
    },
    {
      labelKey: "usage.overview.errors",
      value: hasInterval ? t("usage.common.emptyValue") : (usage.messageCounts?.errors ?? 0),
      meta: (
        <>
          {" "}
          {hasInterval || !usage.messageCounts?.total
            ? t("usage.common.emptyValue")
            : formatUsagePercent((usage.messageCounts.errors / usage.messageCounts.total) * 100, 1)}{" "}
          {t("usage.overview.failedShare")}{" "}
        </>
      ),
    },
    {
      labelKey: "usage.details.duration",
      value: formatDurationCompact(usage.durationMs) ?? t("usage.common.emptyValue"),
      meta: <> {formatActivitySpan(usage.firstActivity, usage.lastActivity)} </>,
    },
  ];

  return (
    <>
      {badges.length > 0 ? (
        <div class="usage-badges">
          <For each={badges}>
            {(b) => (
              <>
                {" "}
                <span class="settings-row__value">{b}</span>{" "}
              </>
            )}
          </For>
        </div>
      ) : undefined}
      <div class="session-summary-grid">
        <For each={cards}>
          {({ labelKey, value, meta }) => (
            <div class="stat session-summary-card">
              <div class="session-summary-title">{t(labelKey)}</div>
              <div class="stat-value session-summary-value">
                {typeof value === "number" ? value.toLocaleString() : value}
              </div>
              <div class="session-summary-meta">{meta}</div>
            </div>
          )}
        </For>
      </div>
      <div class="usage-insights-grid usage-insights-grid--tight">
        {renderInsightList(
          t("usage.details.modelMix"),
          modelItems,
          t("usage.overview.noModelData"),
        )}
      </div>
    </>
  );
}
