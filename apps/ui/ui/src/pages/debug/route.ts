import { defineSolidPage } from "../../app-route-types.tsx";
import { loadRouteOrOffline } from "../../app/offline-route.tsx"; // POLYMIND: offline state (S2-102)

const debugPage = defineSolidPage("debug", () =>
  import("./debug-page.tsx").then((module) => module.DebugPage),
);

export const page = {
  ...debugPage,
  component: () => loadRouteOrOffline(async () => debugPage.component()),
};
