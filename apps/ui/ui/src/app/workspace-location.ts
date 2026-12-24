// POLYMIND: "Back to app" in Settings returns to the last page outside Settings (S2-36). Alias routes such as
// `plugins` (the rail's Customize) only redirect to a Settings page (polymind/shell/route-gates.ts ROUTE_ALIASES),
// so they must not be remembered as that page: Back then opened Skills & plugins again and later clicks did nothing.

import { isSettingsTakeover } from "../app-navigation.ts";
import type { RouteId } from "../app-routes.ts";
import { isRouteAlias } from "../polymind/shell/route-gates.ts";

/**
 * Pages opened from inside Settings (Memory > Import, Accounts > setup guide) that are not Settings pages themselves.
 * Remembered, Back would open them again instead of the last chat.
 */
const SETTINGS_ERRANDS: ReadonlySet<string> = new Set(["memory-import", "setup"]);

/** Is this route a page "Back to app" may return to? */
export function isWorkspaceLocation(...args: Parameters<typeof isSettingsTakeover>): boolean {
  const [routeId] = args;
  return (
    routeId !== undefined &&
    !SETTINGS_ERRANDS.has(routeId) &&
    !isSettingsTakeover(...args) &&
    !isRouteAlias(routeId as RouteId)
  );
}
