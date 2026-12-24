// POLYMIND: the state the app shell reads from its host, and the offline stand-in of a page mounted for a test (both
// loaded through pages/chat/browser-modules.test-support.ts). No gateway client exists.
import { createComponent, flush } from "solid-js";
import { i18n } from "../i18n/index.ts";
import { createApplicationGatewaySnapshot } from "../test-helpers/application-context-fixtures.ts";
import { mountSolid } from "../test-helpers/mount-solid.ts";
import { readShellView } from "./app-shell-view-state.ts";
import type { ApplicationGatewaySnapshot } from "./gateway.ts";
import { NAVIGATION_AUTO_COLLAPSE_IDLE } from "./navigation-auto-collapse.ts";
import { loadRouteOrOffline } from "./offline-route.tsx";

/** What the shell shows over a chat that was opened from saved content, for a gateway in the state `patch`. */
export function readSavedChatShell(patch: Partial<ApplicationGatewaySnapshot>) {
  const snapshot = createApplicationGatewaySnapshot(patch);
  const context = {
    basePath: "",
    gateway: { snapshot, connectionRevision: 0 },
    config: { current: {} },
    navigation: { snapshot: { navWidth: 260, navCollapsed: false, sidebarEntries: [], pinnedAgentIds: [] } },
    overlays: { snapshot: { controlUiRefreshRequired: false, updateStatusBanner: null, updateRun: null } },
    plugins: { registrations: () => [] },
    agents: { state: { agentsList: null } },
    agentSelection: { state: { selectedId: null } },
    theme: { settings: {}, mode: "dark" },
  };
  const state = readShellView({
    context,
    runtime: { context, router: {}, warmBoot: true, readOnlyConfig: undefined },
    // the window started with saved content, so it does not wait for the first connection
    initialConnectionPending: false,
    routeState: { routeId: "chat", location: { pathname: "/chat", search: "", hash: "" } },
    routeOutlet: undefined,
    activeSessionKey: "agent:main:main",
    navigationAutoCollapse: NAVIGATION_AUTO_COLLAPSE_IDLE,
    navigationRevision: () => 0,
    navDrawerOpen: false,
    onboardingMode: false,
    desktopNavigationExpanded: false,
    workspaceChromeVisible: true,
    browserRestoreWidth: 0,
    shellLayout: { footerControlsOverlap: false },
    shellNavigation: { newSessionRouteAgentId: () => null, communityInviteAllowed: false },
    viewCallbacks: {},
  } as never);
  return {
    initialGatewayConnection: state.initialGatewayConnection,
    tooManyConnections: state.tooManyConnections,
    pageTitle: state.pageTitle,
  };
}

type Page = { renderSolid: () => Node };

export async function openRoute(locale: string, load: () => Promise<Page>) {
  await i18n.setLocale(locale as never);
  const module = await loadRouteOrOffline(load as never);
  const view = mountSolid(() => createComponent(module.renderSolid as never, {}));
  flush();
  return { ...view, flush };
}
