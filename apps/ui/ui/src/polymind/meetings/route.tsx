// POLYMIND: /meetings route (lazy page).
import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";

export const page = definePage({
  ...routePageSpec("meetings"),
  component: () =>
    import("./meetings-page.tsx").then((module) => ({
      renderSolid: () => <module.MeetingsPage />,
    })),
});
