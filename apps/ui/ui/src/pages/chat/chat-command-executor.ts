import {
  normalizeLowercaseStringOrEmpty,
  normalizeOptionalLowercaseString,
} from "@openclaw/normalization-core/string-coerce";
import { GATEWAY_STARTUP_ADMISSION_WAIT_MS } from "../../../../packages/gateway-protocol/src/startup-unavailable.js";
import {
  isSessionDefaultDirectiveValue,
  normalizeUsageDisplay,
  normalizeVerboseLevel,
} from "../../../../src/auto-reply/thinking.shared.js";
import type { GatewayBrowserClient } from "../../api/gateway.ts";
import type {
  AgentsListResult,
  GatewaySessionRow,
  ModelCatalogEntry,
  SessionsListResult,
} from "../../api/types.ts";
import type { ApplicationGatewaySnapshot } from "../../app/gateway.ts";
import { t } from "../../i18n/index.ts";
import { ct, localizeSlashArgs } from "../../polymind/chat/i18n.ts"; // POLYMIND
import { modelRefOf, resolveModelArg } from "../../polymind/chat/model-arg.ts"; // POLYMIND
import { registerChatCommandResultsEnglish } from "../../i18n/locales/en-chat-command-results.ts";
import type { ChatAttachment } from "../../lib/chat/chat-types.ts";
import {
  getSlashCommandCategoryLabel,
  getSlashCommandDescription,
  SLASH_COMMANDS,
} from "../../lib/chat/commands.ts";
import {
  normalizeChatFastModeInput,
  resolveChatFastModeStatus,
} from "../../lib/chat/model-select-state.ts";
import {
  formatThinkingCommandOptionsForSession,
  isThinkingLevelOptionForSession,
  resolveCurrentThinkingLevel,
  resolveThinkingLevelInput,
} from "../../lib/chat/thinking.ts";
import { formatUiError, formatUiExternalText } from "../../lib/format-error.ts";
import { formatCompactTokenCount, formatCost, formatCountdown } from "../../lib/format.ts";
import { loadModelCatalog } from "../../lib/model-catalog-store.ts";
import { readSessionMethodAccess } from "../../lib/session-method-access.ts";
import { resolveSessionContextLimit } from "../../lib/sessions/context-budget.ts";
import type { SessionCapability } from "../../lib/sessions/index.ts";
import {
  DEFAULT_AGENT_ID,
  DEFAULT_MAIN_KEY,
  areUiSessionKeysEquivalent,
  parseAgentSessionKey,
} from "../../lib/sessions/session-key.ts";
import { requestSessionUsage } from "../../lib/sessions/usage.ts";
import { generateUUID } from "../../lib/uuid.ts";
import { buildChatApiAttachments } from "./attachment-api.ts";
import { normalizeChatSendAck } from "./chat-send-ack.ts";
import {
  formatChatSettingError,
  patchChatCommandSessionSettings,
  selectedGlobalScope,
} from "./chat-settings-patches.ts";

registerChatCommandResultsEnglish();

type SlashCommandResult = {
  content?: string;
  action?: "refresh";
  trackRunId?: string;
  pendingInputRunId?: string;
  failed?: boolean;
};

type SlashCommandContext = {
  attachments?: readonly ChatAttachment[];
  sessions: SessionCapability;
  sessionAccessSnapshot: Pick<ApplicationGatewaySnapshot, "client" | "hello" | "phase">;
  readSessionAccessSnapshot?: () => Pick<ApplicationGatewaySnapshot, "client" | "hello" | "phase">;
  isCurrent?: () => boolean;
  runRequest?: { runId: string; signal: AbortSignal };
  chatModelCatalog?: ModelCatalogEntry[];
  defaultAgentId?: string;
  agentId?: string;
  ownsModelOverride?: () => boolean;
};

function commandFailure(key: string, error: unknown): SlashCommandResult {
  return { content: t(key, { error: formatUiError(error) }), failed: true };
}

function assertCurrentSlashCommand(context: SlashCommandContext): void {
  if (context.isCurrent?.() === false) {
    throw new Error(t("chat.commandResults.connectionChanged"));
  }
}

function requireSessionMutationAccess(
  context: SlashCommandContext,
  request: Parameters<typeof readSessionMethodAccess>[1],
): void {
  assertCurrentSlashCommand(context);
  const access = readSessionMethodAccess(
    context.readSessionAccessSnapshot?.() ?? context.sessionAccessSnapshot,
    request,
  );
  if (!access.allowed) {
    throw new Error(access.reason);
  }
}

async function patchSession(
  context: SlashCommandContext,
  sessionKey: string,
  patch: Parameters<typeof patchChatCommandSessionSettings>[2],
  success: () => Pick<SlashCommandResult, "content">,
  failureKey: string,
  options?: Parameters<typeof patchChatCommandSessionSettings>[3],
): Promise<SlashCommandResult> {
  try {
    requireSessionMutationAccess(context, {
      method: "sessions.patch",
      params: { key: sessionKey, ...selectedGlobalScope(sessionKey, context), ...patch },
    });
    await patchChatCommandSessionSettings(context, sessionKey, patch, options);
    return { ...success(), action: "refresh" };
  } catch (err) {
    return { content: formatChatSettingError(failureKey, err), failed: true };
  }
}

export async function executeSlashCommand(
  client: GatewayBrowserClient,
  sessionKey: string,
  commandName: string,
  args: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  switch (commandName) {
    case "help":
      return executeHelp();
    case "plan":
    case "act":
      return executePolymindMode(client, sessionKey, commandName);
    case "compact":
      return executeCompact(sessionKey, context);
    case "model":
      return executeModel(client, sessionKey, args, context);
    case "think":
      return executeThink(client, sessionKey, args, context);
    case "fast":
      return executeFast(sessionKey, args, context);
    case "verbose":
      return executeVerbose(sessionKey, args, context);
    case "usage":
      return executeUsage(client, sessionKey, args, context);
    case "agents":
      return executeAgents(client);
    case "steer":
    case "redirect":
      return executeRunCommand(client, sessionKey, args, context, commandName);
    default:
      return {
        content: t("chat.commandResults.unknownCommand", { command: `/${commandName}` }),
      };
  }
}

// POLYMIND: /plan and /act drive the same RPC as the Plan | Act switch of the composer.
async function executePolymindMode(
  client: GatewayBrowserClient,
  sessionKey: string,
  mode: "plan" | "act",
): Promise<SlashCommandResult> {
  try {
    await client.request("polymind.mode.set", { sessionKey, mode });
    return { content: ct(mode === "plan" ? "cmd.modeSet.plan" : "cmd.modeSet.act") };
  } catch (err) {
    return { content: ct("cmd.modeFailed", { error: formatUiError(err) }), failed: true };
  }
}

function executeHelp(): SlashCommandResult {
  const lines = [`**${t("chat.commandResults.help.availableCommands")}**\n`];
  let currentCategory = "";

  // POLYMIND: group by category (the registry order interleaves them, which repeated the headings).
  const categoryOrder = ["session", "model", "tools", "agents"];
  const ordered = [...SLASH_COMMANDS].sort(
    (a, b) =>
      categoryOrder.indexOf(a.category ?? "session") -
      categoryOrder.indexOf(b.category ?? "session"),
  );
  for (const cmd of ordered) {
    const cat = cmd.category ?? "session";
    if (cat !== currentCategory) {
      currentCategory = cat;
      lines.push(`**${getSlashCommandCategoryLabel(cat)}**`);
    }
    const argStr = cmd.args ? ` ${localizeSlashArgs(cmd.args)}` : ""; // POLYMIND: TR argument hints
    const local = cmd.executeLocal ? "" : ` *(${t("chat.commandResults.help.agentCommand")})*`;
    lines.push(`\`/${cmd.name}${argStr}\` — ${getSlashCommandDescription(cmd)}${local}`);
  }

  lines.push(`\n${t("chat.commandResults.help.openMenu")}`);
  return { content: lines.join("\n") };
}

async function executeCompact(
  sessionKey: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  try {
    const options = selectedGlobalScope(sessionKey, context);
    requireSessionMutationAccess(context, {
      method: "sessions.compact",
      requiredScope: "operator.admin",
    });
    const result = await context.sessions.compact(sessionKey, options);
    if (result?.ok !== true) {
      const reason = typeof result?.reason === "string" ? formatUiExternalText(result.reason) : "";
      return {
        content: reason
          ? t("chat.commandResults.compaction.failedWithReason", { reason })
          : t("chat.commandResults.compaction.failed"),
        failed: true,
      };
    }
    if (result?.compacted) {
      return {
        action: "refresh",
      };
    }
    if (typeof result?.reason === "string" && result.reason.trim()) {
      const reason = formatUiExternalText(result.reason);
      return {
        content: result.result?.details?.pending
          ? t("chat.commandResults.compaction.sentWithReason", { reason })
          : t("chat.commandResults.compaction.skippedWithReason", { reason }),
        action: "refresh",
      };
    }
    return { content: t("chat.commandResults.compaction.skipped"), action: "refresh" };
  } catch (err) {
    return {
      content: t("chat.commandResults.compaction.failedWithReason", { reason: formatUiError(err) }),
      failed: true,
    };
  }
}

async function executeModel(
  client: GatewayBrowserClient,
  sessionKey: string,
  args: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  if (!args.trim()) {
    // POLYMIND: `/model ` with only spaces lists the models too (it used to match every model as "ambiguous")
    try {
      const { session, defaults, models } = await loadModelCommandState(
        client,
        context,
        sessionKey,
      );
      const model = session?.model || defaults?.model || "default";
      const available = models
        .filter((entry) => entry.available !== false && entry.manualSelectionAllowed !== false)
        // POLYMIND: list provider/model refs: a bare id shared by two providers is refused as ambiguous by /model
        .map((entry) => modelRefOf(entry));
      const lines = [t("chat.commandResults.model.current", { model: `\`${model}\`` })];
      if (available.length > 0) {
        const remaining =
          available.length > 10
            ? t("chat.commandResults.model.more", { count: String(available.length - 10) })
            : "";
        lines.push(
          `${t("chat.commandResults.model.available", {
            models: available
              .slice(0, 10)
              .map((m) => `\`${m}\``)
              .join(", "),
          })}${remaining}`,
        );
      }
      return { content: lines.join("\n") };
    } catch (err) {
      return commandFailure("chat.commandResults.model.getFailed", err);
    }
  }

  // POLYMIND: find the model in the catalog first: an unknown id is answered now with suggestions (one note, not a
  // note plus an error banner), not by the next message failing; a model without a key is set with a warning.
  let requestedModel = args.trim();
  let missingKey = false;
  try {
    const { models } = await loadModelCommandState(client, context, sessionKey);
    const found = resolveModelArg(models, requestedModel);
    if (found.kind !== "ok") {
      const list = found.suggestions.map((m) => `\`${m}\``).join(", ");
      const key = found.kind === "ambiguous" ? "model.ambiguous" : list ? "model.unknown" : "model.unknownBare";
      return {
        content: ct(key, { model: `\`${requestedModel}\``, suggestions: list }),
      };
    }
    requestedModel = found.ref;
    missingKey = !found.available;
  } catch {
    // the catalog could not be read: let the server decide (it refuses unknown models too)
  }
  return patchSession(
    context,
    sessionKey,
    { model: requestedModel },
    () => ({
      content: missingKey
        ? ct("model.setNoKey", { model: `\`${requestedModel}\`` })
        : t("chat.commandResults.model.set", { model: `\`${requestedModel}\`` }),
    }),
    "chat.commandResults.model.setFailed",
    { ownsModelOverride: context.ownsModelOverride },
  );
}

async function executeThink(
  client: GatewayBrowserClient,
  sessionKey: string,
  args: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  const rawLevel = args.trim();

  if (!rawLevel) {
    try {
      const { session, defaults, models } = await loadModelCommandState(
        client,
        context,
        sessionKey,
      );
      return {
        content: formatDirectiveOptions(
          t("chat.commandResults.thinking.current", {
            level: resolveCurrentThinkingLevel(session, defaults, models),
          }),
          formatThinkingCommandOptionsForSession(session, defaults, models),
        ),
      };
    } catch (err) {
      return commandFailure("chat.commandResults.thinking.getFailed", err);
    }
  }

  if (isSessionDefaultDirectiveValue(rawLevel)) {
    return patchSession(
      context,
      sessionKey,
      { thinkingLevel: null },
      () => ({ content: t("chat.commandResults.thinking.reset") }),
      "chat.commandResults.thinking.resetFailed",
    );
  }

  try {
    const { session, defaults } = await loadCurrentSessionState(context, sessionKey);
    const modelCatalog = context.chatModelCatalog ?? [];
    const level = resolveThinkingLevelInput(rawLevel, session, defaults, modelCatalog);
    if (
      !level ||
      isThinkingLevelOptionForSession(session, defaults, level, modelCatalog) === false
    ) {
      return {
        content: t(`chat.commandResults.thinking.${level ? "unsupported" : "unrecognized"}`, {
          level: rawLevel,
          options: formatThinkingCommandOptionsForSession(session, defaults, modelCatalog),
        }),
      };
    }
    return patchSession(
      context,
      sessionKey,
      { thinkingLevel: level },
      () => ({ content: t("chat.commandResults.thinking.set", { level: `**${level}**` }) }),
      "chat.commandResults.thinking.setFailed",
    );
  } catch (err) {
    return commandFailure("chat.commandResults.thinking.setFailed", err);
  }
}

async function executeVerbose(
  sessionKey: string,
  args: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  const rawLevel = args.trim();

  if (!rawLevel) {
    try {
      const { session } = await loadCurrentSessionState(context, sessionKey);
      return {
        content: formatDirectiveOptions(
          t("chat.commandResults.verbose.current", {
            level: normalizeVerboseLevel(session?.verboseLevel) ?? "off",
          }),
          "on, full, off",
        ),
      };
    } catch (err) {
      return commandFailure("chat.commandResults.verbose.getFailed", err);
    }
  }

  const level = normalizeVerboseLevel(rawLevel);
  if (!level) {
    return {
      content: t("chat.commandResults.verbose.unrecognized", { level: rawLevel }),
    };
  }

  return patchSession(
    context,
    sessionKey,
    { verboseLevel: level },
    () => ({ content: t("chat.commandResults.verbose.set", { level: `**${level}**` }) }),
    "chat.commandResults.verbose.setFailed",
  );
}

async function executeFast(
  sessionKey: string,
  args: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  const rawMode = normalizeLowercaseStringOrEmpty(args);

  if (!rawMode || rawMode === "status") {
    try {
      const { session } = await loadCurrentSessionState(context, sessionKey);
      return {
        content: formatDirectiveOptions(
          resolveChatFastModeStatus(session),
          t("chat.commandResults.fast.options", {
            seconds: String(session?.fastAutoOnSeconds ?? 60),
          }),
        ),
      };
    } catch (err) {
      return commandFailure("chat.commandResults.fast.getFailed", err);
    }
  }

  const nextMode = isSessionDefaultDirectiveValue(rawMode)
    ? null
    : normalizeChatFastModeInput(rawMode);
  if (nextMode === undefined) {
    return {
      content: t("chat.commandResults.fast.unrecognized", { mode: args.trim() }),
    };
  }

  return patchSession(
    context,
    sessionKey,
    { fastMode: nextMode },
    () => ({
      content:
        nextMode === null
          ? t("chat.commandResults.fast.reset")
          : nextMode === "auto"
            ? t("chat.commandResults.fast.setAuto")
            : t(
                nextMode ? "chat.commandResults.fast.enabled" : "chat.commandResults.fast.disabled",
              ),
    }),
    nextMode === null
      ? "chat.commandResults.fast.resetFailed"
      : "chat.commandResults.fast.setFailed",
  );
}

async function executeUsage(
  client: GatewayBrowserClient,
  sessionKey: string,
  args: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  const rawMode = normalizeOptionalLowercaseString(args)?.trim() ?? "";
  if (rawMode.startsWith("cost")) {
    return executeUsageCost(client, sessionKey, context);
  }
  if (rawMode) {
    if (isSessionDefaultDirectiveValue(rawMode)) {
      return patchSession(
        context,
        sessionKey,
        { responseUsage: null },
        () => ({ content: t("chat.commandResults.usage.footerReset") }),
        "chat.commandResults.usage.footerFailed",
      );
    }
    const requested = normalizeUsageDisplay(rawMode);
    if (!requested) {
      return { content: t("chat.commandResults.usage.hint") };
    }
    return patchSession(
      context,
      sessionKey,
      { responseUsage: requested },
      () => ({ content: t("chat.commandResults.usage.footerSet", { mode: requested }) }),
      "chat.commandResults.usage.footerFailed",
    );
  }
  return executeUsageCard(sessionKey, context);
}

async function executeUsageCard(
  sessionKey: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  try {
    const { session } = await loadCurrentSessionState(context, sessionKey);
    if (!session) {
      return { content: t("chat.commandResults.usage.noActiveThread") };
    }
    const usageAvailable = session.usageReport?.state !== "unavailable";
    const hasInputTokens = usageAvailable && Number.isFinite(session.inputTokens);
    const hasOutputTokens = usageAvailable && Number.isFinite(session.outputTokens);
    const input = hasInputTokens ? (session.inputTokens ?? 0) : 0;
    const output = hasOutputTokens ? (session.outputTokens ?? 0) : 0;
    const cumulativeTotal = hasInputTokens || hasOutputTokens ? input + output : null;
    const contextSnapshotTotal = Number.isFinite(session.totalTokens)
      ? (session.totalTokens ?? null)
      : cumulativeTotal;
    const totalTokensFresh = session.totalTokensFresh !== false;
    const limit = resolveSessionContextLimit(session);
    const ctx = limit.tokens;
    const pct =
      contextSnapshotTotal !== null && totalTokensFresh && ctx > 0
        ? Math.round((contextSnapshotTotal / ctx) * 100)
        : null;
    const totalDisplay =
      cumulativeTotal === null
        ? t("chat.commandResults.usage.notAvailable")
        : `${totalTokensFresh ? "" : "~"}${formatCompactTokenCount(cumulativeTotal)}`;

    const lines = [
      `**${t("chat.commandResults.usage.title")}**`,
      t("chat.commandResults.usage.inputTokens", {
        count: `**${hasInputTokens ? formatCompactTokenCount(input) : t("chat.commandResults.usage.notAvailable")}**`,
      }),
      t("chat.commandResults.usage.outputTokens", {
        count: `**${hasOutputTokens ? formatCompactTokenCount(output) : t("chat.commandResults.usage.notAvailable")}**`,
      }),
      t("chat.commandResults.usage.totalTokens", { count: `**${totalDisplay}**` }),
    ];
    if (pct !== null) {
      lines.push(
        t(
          limit.fromLastPrompt
            ? "chat.commandResults.usage.promptBudget"
            : "chat.commandResults.usage.context",
          {
            percent: `**${pct}%**`,
            total: formatCompactTokenCount(ctx),
          },
        ),
      );
    }
    if (session.model) {
      lines.push(t("chat.commandResults.usage.model", { model: `\`${session.model}\`` }));
    }
    if (session.promptCacheExpiresAt !== undefined) {
      const now = Date.now();
      lines.push(
        session.promptCacheExpiresAt > now
          ? t("chat.commandResults.usage.promptCacheWarm", {
              time: `**${formatCountdown(session.promptCacheExpiresAt, now)}**`,
            })
          : t("chat.commandResults.usage.promptCacheExpired"),
      );
    }
    return { content: lines.join("\n") };
  } catch (err) {
    return commandFailure("chat.commandResults.usage.failed", err);
  }
}

function usageCostSuffix(partial: boolean): string {
  return partial ? t("chat.commandResults.usage.costPartial") : "";
}

function formatUsageCostAmount(totalCost: number | undefined, missingCostEntries?: number): string {
  if (totalCost === undefined || !Number.isFinite(totalCost)) {
    return `**${t("chat.commandResults.usage.notAvailable")}**`;
  }
  if (totalCost === 0 && (missingCostEntries ?? 0) > 0) {
    return `**${t("chat.commandResults.usage.costUnpriced")}**`;
  }
  return `**${formatCost(totalCost)}**`;
}

async function executeUsageCost(
  client: GatewayBrowserClient,
  sessionKey: string,
  context: SlashCommandContext,
): Promise<SlashCommandResult> {
  try {
    const { session } = await loadCurrentSessionState(context, sessionKey);
    if (!session) {
      return { content: t("chat.commandResults.usage.noActiveThread") };
    }
    assertCurrentSlashCommand(context);
    const agentId = resolveSelectedAgentId(sessionKey, context);
    const agentQuery = agentId ? { agentId } : {};
    const [lifetime, window] = await Promise.all([
      requestSessionUsage(
        client,
        { range: "all", scope: "instance", timeZone: "local", ...agentQuery },
        { key: sessionKey },
      ),
      requestSessionUsage(
        client,
        {
          range: "30d",
          scope: "instance",
          timeZone: "local",
          ...agentQuery,
        },
        { projection: "overview" },
      ),
    ]);
    assertCurrentSlashCommand(context);
    const row = lifetime.sessions.find((item) => areUiSessionKeysEquivalent(item.key, sessionKey));
    const usage = row?.usage ?? null;
    const lines = [`**${t("chat.commandResults.usage.costTitle")}**`];
    if (usage) {
      const sessionStale = usage.staleSince !== undefined;
      const sessionPartial =
        !sessionStale &&
        Boolean(lifetime.partial || row?.computing || usage.missingCostEntries > 0);
      const tokens = usage.totalTokens
        ? t("chat.commandResults.usage.costSessionTokens", {
            count: formatCompactTokenCount(usage.totalTokens),
          })
        : "";
      lines.push(
        t("chat.commandResults.usage.costSession", {
          cost: `${formatUsageCostAmount(usage.totalCost, usage.missingCostEntries)}${
            sessionStale
              ? t("chat.commandResults.usage.costStale")
              : usageCostSuffix(sessionPartial)
          }${tokens}`,
        }),
      );
    } else {
      lines.push(
        t("chat.commandResults.usage.costSession", {
          cost: formatUsageCostAmount(undefined),
        }),
      );
    }
    const todayKey = new Date().toLocaleDateString("en-CA");
    const todayEntry = window.aggregates?.costDaily?.find((entry) => entry.date === todayKey);
    lines.push(
      t("chat.commandResults.usage.costToday", {
        cost: `${formatUsageCostAmount(todayEntry?.totalCost, todayEntry?.missingCostEntries)}${usageCostSuffix(Boolean(todayEntry && todayEntry.missingCostEntries > 0))}`,
      }),
    );
    lines.push(
      t("chat.commandResults.usage.costLast30", {
        cost: `${formatUsageCostAmount(window.totals?.totalCost, window.totals?.missingCostEntries)}${usageCostSuffix(window.totals.missingCostEntries > 0)}`,
      }),
    );
    const cacheStatus = window.cacheStatus;
    if (cacheStatus && cacheStatus.status !== "fresh") {
      lines.push(t("chat.commandResults.usage.costCacheNote", { status: cacheStatus.status }));
    }
    return { content: lines.join("\n") };
  } catch (err) {
    return commandFailure("chat.commandResults.usage.failed", err);
  }
}

async function executeAgents(client: GatewayBrowserClient): Promise<SlashCommandResult> {
  try {
    const result = await client.request<AgentsListResult>("agents.list", {});
    const agents = result?.agents ?? [];
    if (agents.length === 0) {
      return { content: t("chat.commandResults.agents.none") };
    }
    const lines = [t("chat.commandResults.agents.title", { count: String(agents.length) }), ""];
    for (const agent of agents) {
      const isDefault = agent.id === result?.defaultId;
      const name = agent.identity?.name || agent.name || agent.id;
      const marker = isDefault ? ` *(${t("chat.commandResults.agents.default")})*` : "";
      const runtime = agent.agentRuntime?.id
        ? t("chat.commandResults.agents.runtime", { runtime: `\`${agent.agentRuntime.id}\`` })
        : "";
      lines.push(`- \`${agent.id}\` — ${name}${marker}${runtime}`);
    }
    return { content: lines.join("\n") };
  } catch (err) {
    return commandFailure("chat.commandResults.agents.failed", err);
  }
}

function resolveSelectedAgentId(
  sessionKey: string,
  context: SlashCommandContext,
): string | undefined {
  const normalizedSessionKey = normalizeOptionalLowercaseString(sessionKey);
  return (
    parseAgentSessionKey(normalizedSessionKey ?? "")?.agentId ??
    normalizeOptionalLowercaseString(context.agentId) ??
    (normalizedSessionKey === DEFAULT_MAIN_KEY
      ? (normalizeOptionalLowercaseString(context.defaultAgentId) ?? DEFAULT_AGENT_ID)
      : undefined)
  );
}

function formatDirectiveOptions(text: string, options: string): string {
  return `${text}\n${t("chat.commandResults.options", { options })}`;
}

async function loadCurrentSessionState(
  context: SlashCommandContext,
  sessionKey: string,
): Promise<{
  session: GatewaySessionRow | undefined;
  defaults: SessionsListResult["defaults"] | undefined;
}> {
  const selectedAgentId = resolveSelectedAgentId(sessionKey, context);
  const { session } = await context.sessions.describe({
    key: sessionKey,
    agentId: selectedAgentId,
  });
  assertCurrentSlashCommand(context);
  const defaultAgentId =
    normalizeOptionalLowercaseString(context.defaultAgentId) ?? DEFAULT_AGENT_ID;
  if (session || (selectedAgentId && selectedAgentId !== defaultAgentId)) {
    return { session: session ?? undefined, defaults: undefined };
  }
  const listed = await context.sessions.list({ agentId: selectedAgentId, limit: 1 });
  assertCurrentSlashCommand(context);
  if (!listed) {
    throw new Error(t("chat.commandResults.sessionUnavailable"));
  }
  return { session: undefined, defaults: listed.defaults };
}

async function loadModelCommandState(
  client: GatewayBrowserClient,
  context: SlashCommandContext,
  sessionKey: string,
) {
  const modelCatalog = context.chatModelCatalog;
  const agentId = resolveSelectedAgentId(sessionKey, context);
  const [state, models] = await Promise.all([
    loadCurrentSessionState(context, sessionKey),
    modelCatalog
      ? Promise.resolve(modelCatalog)
      : loadModelCatalog(client, { agentId, sessionKey }).then((result) => result.models),
  ]);
  return {
    ...state,
    models,
  };
}

async function executeRunCommand(
  client: GatewayBrowserClient,
  sessionKey: string,
  args: string,
  context: SlashCommandContext,
  command: "steer" | "redirect",
): Promise<SlashCommandResult> {
  try {
    const message = args.trim();
    if (!message) {
      return {
        content: t(`chat.commandResults.${command}.usage`),
        ...(context.attachments?.length ? { failed: true } : {}),
      };
    }
    assertCurrentSlashCommand(context);
    const runId = context.runRequest?.runId ?? generateUUID();
    const response = await client.request<{ runId?: unknown; status?: unknown }>(
      "chat.send",
      {
        sessionKey,
        ...selectedGlobalScope(sessionKey, context),
        message,
        attachments: buildChatApiAttachments(context.attachments),
        ...(command === "steer"
          ? { deliver: false, queueMode: "steer" }
          : { queueMode: "interrupt" }),
        idempotencyKey: runId,
      },
      {
        timeoutMs: GATEWAY_STARTUP_ADMISSION_WAIT_MS,
        signal: context.runRequest?.signal,
        retainSentResultOnAbort: true,
      },
    );
    const { status: ackStatus, runId: pendingInputRunId } = normalizeChatSendAck(response, runId);
    if (ackStatus === "timeout" || ackStatus === "error") {
      return {
        content: t(
          `chat.commandResults.${command}.${ackStatus === "timeout" ? "timeout" : "failed"}`,
        ),
        failed: true,
      };
    }
    if (ackStatus === "ok") {
      return { content: t(`chat.commandResults.${command}.succeeded`) };
    }
    if (command === "steer") {
      return { pendingInputRunId };
    }
    return {
      content: t("chat.commandResults.redirect.requested"),
      trackRunId: typeof response?.runId === "string" ? response.runId : undefined,
    };
  } catch (err) {
    return commandFailure(`chat.commandResults.${command}.requestFailed`, err);
  }
}
