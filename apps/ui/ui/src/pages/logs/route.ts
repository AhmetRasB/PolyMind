import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";
import { loadRouteOrOffline } from "../../app/offline-route.tsx"; // POLYMIND: offline state (S2-102)

export const page = definePage({
  ...routePageSpec("logs"),
  component: () =>
    loadRouteOrOffline(() =>
      import("./logs-page.tsx").then((module) => ({
        renderSolid: module.renderSolid,
      })),
    ),
});
