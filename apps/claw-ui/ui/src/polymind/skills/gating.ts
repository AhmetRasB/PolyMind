// POLYMIND: the Skills & plugins page is only offered when the gateway advertises its methods.
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";

export function skillPacksRouteEnabled(snapshot: Parameters<typeof isGatewayMethodAdvertised>[0], routeId: string): boolean {
  return routeId !== "skill-packs" || isGatewayMethodAdvertised(snapshot, "polymind.skills.list") === true;
}
