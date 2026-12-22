// POLYMIND: the single source of truth for pages Polymind does not have. The upstream Control UI ships many pages whose
// gateway methods Polymind never implements (plugins, cron, meetings, usage, ...). Hidden pages are not offered
// anywhere (rail, Pages menu, palette, settings navigation and search, avatar menu, skip links) and, opened by URL,
// show one friendly "not part of Polymind" state instead of raw "unknown method" errors.

/** Route ids (see APP_ROUTE_IDS in app-route-paths.ts) that Polymind does not ship. */
export const HIDDEN_ROUTES: ReadonlySet<string> = new Set([
  "communications", // an empty config section (messages / tts / transcripts): channels live on "channels", voice on "talk"
  "custodian",
  "lobsterdex",
]);

/** Hidden pages that have a Polymind page doing the same job. Links inside other pages are sent there. */
export const HIDDEN_ROUTE_REPLACEMENTS: Readonly<Record<string, string>> = {
  communications: "channels",
};

/**
 * Upstream routes that are a second copy of a page Polymind already has (plugins, skills, model providers, MCP,
 * updates). They are not hidden: opening one lands on the real page (a redirect page in polymind/access/route.tsx),
 * but they are not listed in menus next to the page they lead to. Value: [target route, query string].
 */
export const ROUTE_ALIASES = {
  plugins: ["skill-packs", ""],
  "plugin-settings": ["skill-packs", ""],
  plugin: ["skill-packs", ""],
  skills: ["skill-packs", ""],
  "skill-settings": ["skill-packs", ""],
  "skill-workshop": ["skill-packs", ""],
  "model-providers": ["accounts", ""],
  "model-setup": ["accounts", ""],
  updates: ["accounts", "?section=updates"],
  mcp: ["studio", "?tab=tools"],
} as const satisfies Readonly<Record<string, readonly [string, string]>>;

export function isRouteAlias(routeId: string | undefined | null): boolean {
  return routeId !== undefined && routeId !== null && Object.hasOwn(ROUTE_ALIASES, routeId);
}

/** The route to open instead of `routeId` when it is hidden (the same id when it is not). Typed URLs are not redirected. */
export function redirectHiddenRoute<T extends string>(routeId: T): T | string {
  return isRouteHidden(routeId) ? (HIDDEN_ROUTE_REPLACEMENTS[routeId] ?? routeId) : routeId;
}

export function isRouteHidden(routeId: string | undefined | null): boolean {
  return routeId !== undefined && routeId !== null && HIDDEN_ROUTES.has(routeId);
}

/** Keeps only the routes Polymind offers. */
export function visibleRouteIds<T extends string>(routeIds: readonly T[]): T[] {
  return routeIds.filter((routeId) => !HIDDEN_ROUTES.has(routeId));
}

/** Hidden "settings" entries in free-text lists (settings search targets etc.) are matched by route id. */
export function filterVisibleByRoute<T extends { routeId?: string }>(items: readonly T[]): T[] {
  return items.filter((item) => !isRouteHidden(item.routeId));
}

/** Kept for the sidebar `enabledRouteIds` chain. */
export function upstreamRouteSupported(_snapshot: unknown, routeId: string): boolean {
  return !HIDDEN_ROUTES.has(routeId);
}
