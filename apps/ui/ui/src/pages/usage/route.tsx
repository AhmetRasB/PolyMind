import { definePage, type RouteLoaderOptions } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";
import type { SolidRouteProps } from "../../app-route-types.tsx";
import type { ApplicationContext } from "../../app/context.ts";
import { importWhenReachable, loadRouteOrOffline } from "../../app/offline-route.tsx"; // POLYMIND: offline state (S2-102)
import { ShellLayoutBoundary } from "../../app/shell-layout-traits-solid.tsx";
import type { UsageRouteData } from "./types.ts";

export const page = definePage({
  ...routePageSpec("usage"),
  loader: (
    context: Pick<ApplicationContext, "gateway" | "agentSelection">,
    options: RouteLoaderOptions,
  ) => {
    const gateway = context.gateway;
    const snapshot = {
      gateway,
      gatewaySnapshot: gateway.snapshot,
      agentId: context.agentSelection.state.scopeId,
      date: new Date(),
    };
    // POLYMIND: offline, the loader's own code cannot load either. It waits, so the page has its data afterwards (S2-102).
    return importWhenReachable(() => import("./route-loader.ts"), options.signal).then(
      ({ loadUsageRouteData }) => loadUsageRouteData(context, options, snapshot),
    );
  },
  component: () =>
    loadRouteOrOffline<UsageRouteData>(() =>
      import("./usage-page.tsx").then((module) => ({
        renderSolid: (props: SolidRouteProps<UsageRouteData>) => (
          <ShellLayoutBoundary
            traits={{
              settingsPage: true,
              settingsWide: true,
              settingsWorkspace: true,
            }}
          >
            <module.UsagePage routeData={props.data} />
          </ShellLayoutBoundary>
        ),
      })),
    ),
});
