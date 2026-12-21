// POLYMIND: /code route (lazy page).
import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";

export const page = definePage({
  ...routePageSpec("code"),
  component: () =>
    import("./ide-page.tsx").then((module) => ({
      renderSolid: () => <module.IdePage />,
    })),
});
