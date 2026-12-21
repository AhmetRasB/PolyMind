// POLYMIND: /council route (lazy page).
import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";

export const page = definePage({
  ...routePageSpec("council"),
  component: () =>
    import("./council-page.tsx").then((module) => ({
      renderSolid: () => <module.CouncilPage />,
    })),
});
