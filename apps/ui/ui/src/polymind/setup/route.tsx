// POLYMIND: /setup route (lazy page).
import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";

export const page = definePage({
  ...routePageSpec("setup"),
  component: () =>
    import("./setup-page.tsx").then((module) => ({
      renderSolid: () => <module.SetupPage />,
    })),
});
