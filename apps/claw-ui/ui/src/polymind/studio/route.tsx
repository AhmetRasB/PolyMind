// POLYMIND: /studio route (lazy page).
import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";

export const page = definePage({
  ...routePageSpec("studio"),
  component: () =>
    import("./studio-page.tsx").then((module) => ({
      renderSolid: () => <module.StudioPage />,
    })),
});
