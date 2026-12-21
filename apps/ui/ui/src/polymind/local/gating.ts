// POLYMIND: the Local models page is only offered when the gateway advertises its methods.
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";

export function localRouteEnabled(snapshot: Parameters<typeof isGatewayMethodAdvertised>[0], routeId: string): boolean {
  return routeId !== "local-models" || isGatewayMethodAdvertised(snapshot, "polymind.local.recommend") === true;
}
