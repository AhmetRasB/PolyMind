// POLYMIND: the Council page is only offered when the gateway advertises its methods.
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";

export function councilRouteEnabled(snapshot: Parameters<typeof isGatewayMethodAdvertised>[0], routeId: string): boolean {
  return routeId !== "council" || isGatewayMethodAdvertised(snapshot, "polymind.council.discuss") === true;
}
