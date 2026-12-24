import type { SessionsResolveResult } from "../../../../packages/gateway-protocol/src/index.js";
import type { GatewayBrowserClient } from "../../api/gateway.ts";
import { pathForRoute } from "../../app-route-paths.ts";
import { waitForGatewayClient } from "../../app/gateway-readiness.ts";
import type { BoardFace } from "../../lib/board/settings.ts";
import { sessionNavigationTarget } from "../../lib/sessions/route-navigation.ts";
import {
  buildAgentMainSessionKey,
  normalizeAgentId,
  resolveUiConfiguredMainKey,
  resolveUiDefaultAgentId,
} from "../../lib/sessions/session-key.ts";
import { subscribeToSharedRequest } from "../../lib/shared-request-subscription.ts";
import type { SessionRouteContext as ApplicationContext } from "./route-loader-context.ts";
import {
  sessionReferenceResolution,
  type SessionReferenceResolution,
} from "./route-loader-short-resolve.ts";

export type MissingSessionRouteData = {
  kind: "missing-session";
  face: BoardFace;
  currentSessionHref: string;
  sessionsHref: string;
  /** POLYMIND: the link names an agent that does not exist; `currentSessionHref` opens the default agent (S2-107). */
  missingAgent?: true;
};

type SessionReferenceSearch = { agentId: string; key: string; slug?: string };

type PendingSessionReference = {
  controller: AbortController;
  promise: Promise<SessionReferenceResolution | null>;
  subscribers: Set<AbortSignal>;
};

const resolutionCache = new WeakMap<GatewayBrowserClient, Map<string, PendingSessionReference>>();

/**
 * POLYMIND: does the link name an agent the server does not have (S2-107)? Only a list that was read from the server
 * says so: while disconnected, or when the list cannot be read, the agent counts as known and the chat opens.
 */
export async function isUnknownAgent(
  context: Pick<ApplicationContext, "agents" | "gateway">,
  agentId: string,
): Promise<boolean> {
  const wanted = normalizeAgentId(agentId);
  const isWanted = (id: string | null | undefined) => Boolean(id) && normalizeAgentId(id) === wanted;
  const { agents, gateway } = context;
  const listed = () =>
    agents.state.agentsList?.agents?.some((agent) => isWanted(agent.id)) === true ||
    isWanted(agents.state.pendingAgent?.id) ||
    isWanted(agents.state.recentlyCreatedAgentId);
  if (
    gateway.snapshot.phase !== "connected" ||
    isWanted(gateway.snapshot.assistantAgentId) ||
    listed()
  ) {
    return false;
  }
  // The held list may be older than the agent (created in another window), so a miss in it is asked again once.
  const held = agents.state.agentsList;
  let roster = await agents.ensureList();
  if (held && roster === held && !listed()) {
    roster = await agents.refreshList();
  }
  return Boolean(roster?.agents) && !listed();
}

export async function missingSessionRouteData(
  context: ApplicationContext,
  face: BoardFace,
  agentId: string,
): Promise<MissingSessionRouteData> {
  if (await isUnknownAgent(context, agentId)) {
    return missingAgentRouteData(context, face);
  }
  const { registerSessionNotFoundEnglish } =
    await import("../../i18n/locales/en-session-not-found.ts");
  registerSessionNotFoundEnglish();
  const mainKey = resolveUiConfiguredMainKey({
    agentsList: context.agents.state.agentsList,
    hello: context.gateway.snapshot.hello,
  });
  const mainSessionKey = buildAgentMainSessionKey({ agentId, mainKey });
  return {
    kind: "missing-session",
    face,
    currentSessionHref: sessionNavigationTarget({
      context,
      face,
      sessionKey: mainSessionKey,
      agentId,
    }).href,
    sessionsHref: pathForRoute("sessions", context.basePath),
  };
}

/** POLYMIND: the not-found page of a link to an agent that does not exist (S2-107). */
export async function missingAgentRouteData(
  context: ApplicationContext,
  face: BoardFace,
): Promise<MissingSessionRouteData> {
  const { registerSessionNotFoundEnglish } =
    await import("../../i18n/locales/en-session-not-found.ts");
  registerSessionNotFoundEnglish();
  const configured = {
    agentsList: context.agents.state.agentsList,
    hello: context.gateway.snapshot.hello,
  };
  const agentId = resolveUiDefaultAgentId(configured);
  const sessionKey = buildAgentMainSessionKey({
    agentId,
    mainKey: resolveUiConfiguredMainKey(configured),
  });
  return {
    kind: "missing-session",
    missingAgent: true,
    face,
    currentSessionHref: sessionNavigationTarget({ context, face: "chat", sessionKey, agentId }).href,
    sessionsHref: pathForRoute("sessions", context.basePath),
  };
}

export async function querySessionReference(
  context: ApplicationContext,
  search: SessionReferenceSearch,
  signal: AbortSignal,
): Promise<SessionReferenceResolution | null> {
  const client = await waitForGatewayClient(context.gateway, signal);
  signal.throwIfAborted();
  const cache = resolutionCache.get(client) ?? new Map<string, PendingSessionReference>();
  resolutionCache.set(client, cache);
  const cacheKey = JSON.stringify([normalizeAgentId(search.agentId), search.key, search.slug]);
  let pending = cache.get(cacheKey);
  if (!pending || pending.controller.signal.aborted) {
    const controller = new AbortController();
    const { hello } = context.gateway.snapshot;
    const isCurrent = () =>
      context.gateway.snapshot.phase === "connected" &&
      context.gateway.snapshot.client === client &&
      context.gateway.snapshot.hello === hello;
    pending = {
      controller,
      promise: Promise.resolve().then(async () => {
        controller.signal.throwIfAborted();
        if (!isCurrent()) {
          return null;
        }
        try {
          const result = await client.request<SessionsResolveResult>("sessions.resolve", {
            reference: { key: search.key, ...(search.slug ? { slug: search.slug } : {}) },
            agentId: search.agentId,
            includeGlobal: true,
            includeUnknown: true,
            allowMissing: true,
          });
          return isCurrent() ? sessionReferenceResolution(result) : null;
        } catch (error) {
          if (!isCurrent()) {
            return null;
          }
          throw error;
        }
      }),
      subscribers: new Set(),
    };
    cache.set(cacheKey, pending);
  }
  const shared = pending;
  return await subscribeToSharedRequest(shared, signal, signal, () => {
    if (shared.subscribers.size === 0 && cache.get(cacheKey) === shared) {
      cache.delete(cacheKey);
    }
  });
}
