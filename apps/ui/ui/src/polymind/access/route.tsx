// POLYMIND: routes of Access, Roles, Connected apps, Labs, Infrastructure, Exports (portals) and Background runs
// (cloud-workers), plus the routes that only exist upstream as a second copy of a page Polymind already has
// (plugins, skills, model providers, MCP, updates...). Those open the real page instead of the "not part of Polymind" card.
import { definePage, redirect } from "@openclaw/uirouter";
import { pathForRoute, routePageSpec, type RouteId } from "../../app-route-paths.ts";
import { defineSolidPage } from "../../app-route-types.tsx";
import type { ApplicationContext } from "../../app/context.ts";
import { ROUTE_ALIASES } from "../shell/route-gates.ts";

export const accessPage = defineSolidPage("access", () => import("./access-page.tsx").then((m) => m.AccessPage));
export const appsPage = defineSolidPage("apps", () => import("./apps-page.tsx").then((m) => m.AppsPage));
export const portalsPage = defineSolidPage("portals", () => import("./portals-page.tsx").then((m) => m.PortalsPage));
export const rolesPage = defineSolidPage("roles", () => import("./roles-page.tsx").then((m) => m.RolesPage));
export const cloudWorkersPage = defineSolidPage("cloud-workers", () => import("./workers-page.tsx").then((m) => m.WorkersPage));
export const labsPage = defineSolidPage("labs", () => import("./labs-page.tsx").then((m) => m.LabsPage));
export const infrastructurePage = defineSolidPage("infrastructure", () => import("./infra-page.tsx").then((m) => m.InfraPage));

export const ALIAS_TARGETS = ROUTE_ALIASES;

export type AliasRouteId = keyof typeof ROUTE_ALIASES;

function aliasPage(id: AliasRouteId) {
  const [target, search] = ROUTE_ALIASES[id] as readonly [RouteId, string];
  return definePage({
    ...routePageSpec(id),
    loaderDeps: () => id,
    loader: (context: ApplicationContext) => redirect({ pathname: pathForRoute(target, context.basePath), search, hash: "" }),
    component: async () => ({ renderSolid: () => null }),
  });
}

export const aliasPages = (Object.keys(ALIAS_TARGETS) as AliasRouteId[]).map(aliasPage);
