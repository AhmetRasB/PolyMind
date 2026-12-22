import { createRouter } from "@openclaw/uirouter";
import type {
  PageDefinition,
  RouteLocation,
  RouteMatch,
  RouteNotFound,
  Router,
  RouterHistory,
} from "@openclaw/uirouter";
import type { JSX } from "@solidjs/web";
import {
  agentRouteFromPath,
  canonicalPluginTabLocation,
  dynamicRouteFromPath,
  isApplicationEntryPath,
  isSessionRouteId,
  pathForAgentPanel,
  pathForRoute,
  locationForRoute,
  pluginTabSlugFromPath,
  routeIdFromPath,
  setPluginTabSlugs,
  sameRouteLocation,
  type RouteId,
} from "./app-route-paths.ts";
import type { SolidRouteProps } from "./app-route-types.tsx";
import { retireBootComposer } from "./app/boot-composer.ts";
import { blockingRouteLeaveGuard } from "./app/route-leave-guard.ts";
import type { ApplicationContext } from "./app/context.ts";
import { gatewayPresentationScope } from "./app/gateway-presentation-scope.ts";
import { retryControlUiImport } from "./app/stale-chunk-reload.ts";
import { i18n } from "./i18n/lib/translate.ts";
import { page as aboutPage } from "./pages/about/route.ts";
import { retiredAccessPluginLocation } from "./pages/access/access-location.ts";
import { page as activityPage } from "./pages/activity/route.ts";
import { page as agentsPage } from "./pages/agents/route.ts";
import { page as approvalsPage } from "./pages/approvals/route.ts";
import { page as channelsPage } from "./polymind/channels/route.ts"; // POLYMIND: channels (Polymind page instead of the upstream plugin-driven one)
import { pages as chatPages } from "./pages/chat/route.ts";
import type { ChatRouteData } from "./pages/chat/session-route-data.ts";
import { canonicalSettingsLocation, pages as configPages } from "./pages/config/route.ts";
import { page as connectionPage } from "./pages/connection/route.ts";
import { page as cronPage } from "./pages/cron/route.tsx";
import { page as custodianPage } from "./pages/custodian/route.tsx";
import { page as dashboardsPage } from "./pages/dashboards/route.ts";
import { page as debugPage } from "./pages/debug/route.ts";
import {
  page as devicePage,
  permissionsPage as devicePermissionsPage,
} from "./pages/device/route.ts";
import { page as devicesPage } from "./pages/devices/route.ts";
import { page as lobsterdexPage } from "./pages/lobsterdex/route.ts";
import { page as logsPage } from "./pages/logs/route.ts";
import { page as meetingsPage } from "./polymind/meetings/route.tsx"; // POLYMIND: meetings (the Polymind page replaces the upstream read-only archive)
import { memoryImportPage, memoryPage, searchPage } from "./polymind/memory/route.tsx"; // POLYMIND: memory (own Memory, Search and Import pages)
import { accessPage, aliasPages, appsPage, cloudWorkersPage, infrastructurePage, labsPage, portalsPage, rolesPage } from "./polymind/access/route.tsx"; // POLYMIND: access (Access, Roles, Apps, Labs, Infrastructure, Exports, Background runs, and the routes that open an existing Polymind page)
import { page as accountsPage } from "./polymind/accounts/route.ts"; // POLYMIND: accounts
import { page as localModelsPage } from "./polymind/local/route.ts"; // POLYMIND: local
import { page as skillPacksPage } from "./polymind/skills/route.ts"; // POLYMIND: skills
import { canonicalModelSetupLocation } from "./pages/model-setup/route.ts";
import { page as newSessionPage } from "./pages/new-session/route.ts";
import { canonicalPluginsRouteLocation } from "./pages/plugins/route-data.ts";
import { page as profilePage } from "./pages/profile/route.ts";
import { page as projectsPage } from "./pages/projects/route.tsx";
import { page as secretsPage } from "./pages/secrets/route.ts";
import { page as sessionsPage } from "./pages/sessions/route.ts";
import { canonicalSkillsRouteLocation } from "./pages/skills/route-location.ts";
import { page as systemsPage } from "./pages/systems/route.ts";
import { page as clawsPage } from "./pages/templates/route.ts";
import { page as terminalPage } from "./pages/terminal/route.tsx";
import { page as usagePage } from "./pages/usage/route.tsx";
import { resolveWorkboardRouteLocation } from "./pages/workboard/route-location.ts";
import { page as workboardPage } from "./pages/workboard/route.tsx";
import { page as worktreesPage } from "./pages/worktrees/route.tsx";
import { page as councilPage } from "./polymind/council/route.tsx"; // POLYMIND: council
import { page as setupPage } from "./polymind/setup/route.tsx"; // POLYMIND: setup
import { page as studioPage } from "./polymind/studio/route.tsx"; // POLYMIND: studio
import { page as idePage } from "./polymind/ide/route.tsx"; // POLYMIND: ide
import { page as talkPage } from "./polymind/talk/route.ts"; // POLYMIND: talk
import { automationPage } from "./polymind/automation/route.ts"; // POLYMIND: automation (hub page instead of the empty config section)

type AppRouteModule = {
  renderSolid: (props: SolidRouteProps) => JSX.Element;
  renderSidebar?: (data: unknown, loaderPending: boolean, presented?: boolean) => JSX.Element;
  retainOnNavigate?: boolean;
  renderOwnerKey?: (
    match: Pick<RouteMatch, "data" | "location">,
    settled: Pick<RouteMatch, "data" | "location"> | undefined,
  ) => string | undefined;
};

export type ApplicationRouter = Router<RouteId, ApplicationContext, AppRouteModule, unknown>;
type AppRoute = PageDefinition<RouteId, ApplicationContext, AppRouteModule>;

const APP_ROUTE_TREE = [
  ...chatPages,
  custodianPage,
  newSessionPage,
  terminalPage,
  activityPage,
  accessPage,
  meetingsPage,
  dashboardsPage,
  appsPage,
  portalsPage,
  clawsPage,
  agentsPage,
  approvalsPage,
  rolesPage,
  channelsPage,
  cloudWorkersPage,
  connectionPage,
  labsPage,
  aboutPage,
  lobsterdexPage,
  ...configPages.filter((page) => page.id !== "talk" && page.id !== "memory" && page.id !== "mcp" && page.id !== "updates" && page.id !== "infrastructure" && page.id !== "automation"), // POLYMIND: talk (own page below), memory (own page below), automation (hub page below)
  memoryPage, // POLYMIND: memory
  automationPage, // POLYMIND: automation
  infrastructurePage, // POLYMIND: access
  ...aliasPages, // POLYMIND: access
  talkPage, // POLYMIND: talk
  accountsPage, // POLYMIND: accounts
  localModelsPage, // POLYMIND: local
  skillPacksPage, // POLYMIND: skills
  memoryImportPage,
  profilePage,
  workboardPage,
  worktreesPage,
  councilPage, // POLYMIND: council
  setupPage, // POLYMIND: setup
  studioPage, // POLYMIND: studio
  idePage, // POLYMIND: ide
  projectsPage,
  sessionsPage,
  systemsPage,
  secretsPage,
  searchPage,
  usagePage,
  debugPage,
  logsPage,
  cronPage,
  devicePage,
  devicePermissionsPage,
  devicesPage,
] as const;

const appRoutes: AppRoute[] = [];
for (const route of APP_ROUTE_TREE as readonly AppRoute[]) {
  const loader = route.loader;
  appRoutes.push({
    ...route,
    component: () =>
      retryControlUiImport(async () => {
        const module = await route.component();
        await i18n.prepareLocale();
        return module;
      }),
    loader: loader
      ? (context, options) => retryControlUiImport(() => loader(context, options), options.signal)
      : undefined,
  });
}

export function warmApplicationRouteModule(
  router: ApplicationRouter,
  location: RouteLocation,
  basePath: string,
): void {
  const routeId = routeIdFromPath(location.pathname, basePath);
  const route = routeId ? router.getRoute(routeId) : null;
  if (route) {
    void Promise.resolve(route.component()).catch(() => undefined);
  }
}

function canonicalRouteLocation(
  routeId: RouteId | null,
  location: RouteLocation,
  basePath: string,
): RouteLocation {
  if (isApplicationEntryPath(location.pathname, basePath)) {
    return { ...location, pathname: pathForRoute("chat", basePath) };
  }
  return (
    canonicalSettingsLocation(routeId, location, basePath) ??
    (routeId === "model-setup"
      ? canonicalModelSetupLocation(location, basePath)
      : routeId === "workboard"
        ? (resolveWorkboardRouteLocation(location, basePath).canonicalLocation ?? location)
        : routeId === "plugin"
          ? (retiredAccessPluginLocation(location, basePath) ??
            canonicalPluginTabLocation(location, basePath))
          : routeId === "plugins" || routeId === "plugin-settings"
            ? (canonicalPluginsRouteLocation(location, basePath) ?? location)
            : routeId === "skills"
              ? (canonicalSkillsRouteLocation(location, basePath) ?? location)
              : location)
  );
}

export function createApplicationRouter(): ApplicationRouter {
  const router = createRouter<RouteId, ApplicationContext, AppRouteModule>({
    routes: appRoutes,
  });
  return {
    ...router,
    navigate: (routeId, context, options, location) => {
      const requested = location ?? locationForRoute(routeId, context.basePath);
      if (context.nativeConversation?.interceptNavigation(requested)) {
        return Promise.resolve();
      }
      const canonical = canonicalRouteLocation(routeId, requested, context.basePath);
      const destination =
        canonical.pathname !== requested.pathname
          ? (routeIdFromPath(canonical.pathname, context.basePath) ?? routeId)
          : routeId;
      const go = () =>
        router.navigate(
          destination,
          context,
          routeId === "config"
            ? { ...options, history: options?.history === "push" ? "push" : "replace" }
            : options,
          canonical,
        );
      // POLYMIND: a page with unsaved work (the Code view) may ask before it is left.
      const guard = options?.history === "none" ? undefined : blockingRouteLeaveGuard(canonical);
      return guard ? guard.confirm().then((ok) => (ok ? go() : undefined)) : go();
    },
    routeIdFromPath,
  };
}

function routerHistoryLocation(location: ReturnType<RouterHistory["location"]>, basePath: string) {
  const dynamicRoute = dynamicRouteFromPath(location.pathname, basePath);
  if (!dynamicRoute) {
    return location;
  }
  const [routeId, searchKey, searchValue] = dynamicRoute;
  const search = new URLSearchParams(location.search);
  search.set(searchKey, searchValue);
  return {
    ...location,
    pathname: pathForRoute(routeId, basePath),
    search: `?${search.toString()}`,
  };
}

function isRouteNotFound(error: unknown): error is RouteNotFound {
  return (
    typeof error === "object" && error !== null && "type" in error && error.type === "notFound"
  );
}

async function tolerateRouteNotFound(navigation: Promise<void>): Promise<void> {
  try {
    await navigation;
  } catch (error) {
    if (!isRouteNotFound(error)) {
      throw error;
    }
  }
}

export async function startApplicationRouter(
  router: ApplicationRouter,
  history: RouterHistory,
  basePath: string,
  context: ApplicationContext,
): Promise<void> {
  setPluginTabSlugs(context.gateway.snapshot.hello?.controlUiTabs);
  let location = history.location();
  const canonicalLocation = canonicalRouteLocation(
    routeIdFromPath(location.pathname, basePath),
    location,
    basePath,
  );
  if (!sameRouteLocation(location, canonicalLocation)) {
    history.replace(canonicalLocation);
    location = history.location();
  }
  const initialAgentRoute = agentRouteFromPath(location.pathname, basePath);
  if (initialAgentRoute?.invalidPanel) {
    history.replace({
      ...location,
      pathname: pathForAgentPanel(initialAgentRoute.agentId, null, basePath),
    });
    location = history.location();
  }
  const initialDynamicRoute = dynamicRouteFromPath(location.pathname, basePath);
  const applicationHistory: RouterHistory = {
    location: () => routerHistoryLocation(history.location(), basePath),
    push: (next) => {
      retireBootComposer();
      history.push(next);
    },
    replace: (next) => history.replace(next),
    listen: (listener) => {
      let listening = true;
      let recoveryQueued = false;
      const revalidatedCache = new WeakSet<AbortController>();
      let lastHello = context.gateway.snapshot.hello;
      let interrupted:
        | {
            controller: AbortController;
            scope: ReturnType<typeof gatewayPresentationScope>;
            verifySession: boolean;
          }
        | undefined;
      const currentTarget = () => {
        const state = router.getState();
        return state.pendingMatches[0] ?? state.matches[0];
      };
      const verifyReconnectedSession = async (
        target: NonNullable<ReturnType<typeof currentTarget>>,
        verifySession: boolean,
      ) => {
        const { client, hello } = context.gateway.snapshot;
        const scope = gatewayPresentationScope(context.gateway);
        const current = () =>
          listening &&
          context.gateway.snapshot.phase === "connected" &&
          context.gateway.snapshot.client === client &&
          context.gateway.snapshot.hello === hello &&
          gatewayPresentationScope(context.gateway) === scope &&
          currentTarget()?.abortController === target.abortController &&
          router.getState().pendingMatches.length === 0;
        try {
          const { verifyChatSessionRoute } = await import("./pages/chat/route-loader.ts");
          await verifyChatSessionRoute(context, target, verifySession, current, () =>
            router.revalidate(context, target.routeId),
          );
        } catch {}
      };
      const recoverSessionRoute = () => {
        const target = currentTarget();
        if (!target || !isSessionRouteId(target.routeId)) {
          interrupted = undefined;
          return;
        }
        const scope = gatewayPresentationScope(context.gateway);
        if (interrupted?.controller !== target.abortController) {
          interrupted = undefined;
        }
        if (interrupted && interrupted.scope !== scope) {
          return;
        }
        if (context.gateway.snapshot.phase !== "connected") {
          if (
            target.status === "pending" ||
            target.status === "success" ||
            target.isFetching === "loader"
          ) {
            interrupted = {
              controller: target.abortController,
              scope,
              verifySession:
                interrupted?.verifySession === true ||
                lastHello !== null ||
                target.data !== undefined,
            };
          }
          return;
        }
        if (target.status === "success" && !target.isFetching) {
          const pendingVerification = interrupted;
          interrupted = undefined;
          // SAFETY: This branch accepts only session routes loaded by loadChatRoute.
          const data = target.data as ChatRouteData | undefined;
          if (
            data?.kind === "session" &&
            data.sessionResolutionFromCache &&
            !revalidatedCache.has(target.abortController)
          ) {
            revalidatedCache.add(target.abortController);
            void verifyReconnectedSession(target, false);
          } else if (pendingVerification) {
            void verifyReconnectedSession(target, pendingVerification.verifySession);
          }
        }
        if (!interrupted || recoveryQueued || target.status !== "error") {
          return;
        }
        recoveryQueued = true;
        queueMicrotask(() => {
          recoveryQueued = false;
          const latest = currentTarget();
          if (
            !listening ||
            !interrupted ||
            latest?.abortController !== interrupted.controller ||
            gatewayPresentationScope(context.gateway) !== interrupted.scope ||
            context.gateway.snapshot.phase !== "connected" ||
            latest.status !== "error"
          ) {
            return;
          }
          interrupted = undefined;
          latest.abortController.abort();
          if (currentTarget()?.abortController !== latest.abortController) {
            return;
          }
          void router
            .navigate(
              latest.routeId,
              context,
              { history: "none", revalidate: true },
              latest.location,
            )
            .catch(() => undefined);
        });
      };
      const stopSessionRecovery = router.subscribe(recoverSessionRoute);
      const stopGateway = context.gateway.subscribe((snapshot) => {
        recoverSessionRoute();
        if (lastHello === snapshot.hello) {
          return;
        }
        lastHello = snapshot.hello;
        setPluginTabSlugs(snapshot.hello?.controlUiTabs);
        queueMicrotask(() => {
          if (!listening || context.gateway.snapshot.phase !== "connected") {
            return;
          }
          const current = history.location();
          const canonical = canonicalPluginTabLocation(current, basePath);
          const state = router.getState();
          if (state.pendingMatches.some((match) => !sameRouteLocation(match.location, current))) {
            return;
          }
          const slugRoute =
            current.pathname !== pathForRoute("plugin", basePath) &&
            [...state.matches, ...state.pendingMatches].some((match) => match.routeId === "plugin");
          if (
            !sameRouteLocation(current, canonical) ||
            (slugRoute && pluginTabSlugFromPath(current.pathname, basePath))
          ) {
            void router
              .navigate("plugin", context, { history: "replace" }, canonical)
              .catch((error: unknown) => {
                console.error("[openclaw] Plugin tab navigation failed", error);
              });
          } else if (slugRoute) {
            listener(current);
          }
        });
      });
      const stopHistory = history.listen((next) => {
        // POLYMIND: Back / Forward away from a page with unsaved work: stay until the user agrees to leave.
        const guard = blockingRouteLeaveGuard(next);
        const here = router.getState().location;
        if (guard && here && !sameRouteLocation(here, next)) {
          history.push(here);
          void guard.confirm().then((ok) => {
            if (ok && listening) {
              history.replace(next);
              follow(next);
            }
          });
          return;
        }
        follow(next);
      });
      function follow(next: RouteLocation) {
        if (context.nativeConversation?.interceptNavigation(next)) {
          const current = router.getState().location;
          if (current) {
            history.replace(current);
          }
          return;
        }
        const canonical = canonicalRouteLocation(
          routeIdFromPath(next.pathname, basePath),
          next,
          basePath,
        );
        if (!sameRouteLocation(next, canonical)) {
          history.replace(canonical);
        }
        const dynamicRoute = dynamicRouteFromPath(canonical.pathname, basePath);
        if (dynamicRoute) {
          void router
            .navigate(dynamicRoute[0], context, { history: "none" }, canonical)
            .catch((error: unknown) => {
              console.error("[openclaw] Dynamic route navigation failed", error);
            });
          return;
        }
        listener(canonical);
      }
      return () => {
        listening = false;
        interrupted = undefined;
        stopSessionRecovery();
        stopGateway();
        stopHistory();
      };
    },
  };
  await tolerateRouteNotFound(router.start(applicationHistory, basePath, context));
  if (
    initialDynamicRoute &&
    !context.lifecycleAbortSignal?.aborted &&
    sameRouteLocation(history.location(), location)
  ) {
    await tolerateRouteNotFound(
      router.navigate(initialDynamicRoute[0], context, { history: "none" }, location),
    );
  }
}

export {
  APP_ROUTE_IDS,
  isRouteId,
  locationForRoute,
  routeIdFromPath,
  type RouteId,
} from "./app-route-paths.ts";
