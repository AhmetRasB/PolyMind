// POLYMIND: upstream pages whose backing gateway methods Polymind does not implement are not offered. Without this
// the pages are reachable from the sidebar and show raw "unknown method: ..." errors.
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";

/** Route id -> the method the page cannot work without. Routes not listed here are never gated. */
const REQUIRED_METHOD: Record<string, string> = {
  cron: "cron.list", // the "Automations" page; M7 (cron screens), not implemented yet
  plugins: "plugins.catalog.browse", // OpenClaw plugin catalog; Polymind has "Skills & plugins" under settings
  meetings: "transcripts.list", // docs/MEETINGS_PLAN.md
  systems: "environments.list",
  portals: "portal.list",
  usage: "sessions.usage", // upstream page is cost-centred; Polymind has no billing. A Polymind usage page is planned.
};

/** Pages with no method of their own that Polymind never supports. */
const NEVER = new Set(["dashboards"]);

export function upstreamRouteSupported(
  snapshot: Parameters<typeof isGatewayMethodAdvertised>[0],
  routeId: string,
): boolean {
  if (NEVER.has(routeId)) {
    return false;
  }
  const method = REQUIRED_METHOD[routeId];
  return method === undefined || isGatewayMethodAdvertised(snapshot, method) === true;
}
