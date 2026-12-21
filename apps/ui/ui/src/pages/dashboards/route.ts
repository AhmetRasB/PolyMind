// POLYMIND: the Dashboards route shows the Polymind overview (the upstream per-session dashboard gallery needs OpenClaw
// agents that build dashboards, which Polymind does not have). `dashboardsRouteData` stays for the upstream gallery view.
import { defineSolidPage } from "../../app-route-types.tsx";
import type { ApplicationContext } from "../../app/context.ts";
import type { SessionListSnapshot } from "../../lib/sessions/index.ts";
import { resolveSessionNavigationAgentId } from "../../lib/sessions/route-navigation.ts";
import {
  isUiGlobalScopeConfigured,
  resolveUiConfiguredMainKey,
} from "../../lib/sessions/session-key.ts";
import { dashboardSessionListQuery } from "../../lib/sessions/session-requests.ts";
import type { DashboardsRouteData } from "./gallery-filters.ts";

export function dashboardsRouteData(
  context: ApplicationContext,
  snapshot: SessionListSnapshot,
): DashboardsRouteData {
  const sessionConfig = {
    agentsList: context.agents.state.agentsList,
    hello: context.gateway.snapshot.hello,
  };
  return {
    result: snapshot.result,
    error: snapshot.error,
    basePath: context.basePath,
    fallbackAgentId: resolveSessionNavigationAgentId(context),
    agents: context.agents.state.agentsList?.agents ?? [],
    globalScope: isUiGlobalScopeConfigured(sessionConfig),
    mainKey: resolveUiConfiguredMainKey(sessionConfig),
  };
}

export const page = defineSolidPage("dashboards", () =>
  import("../../polymind/dashboard/dashboard-page.tsx").then((module) => module.DashboardPage),
);
