// POLYMIND: /code route (lazy page). The query (`?session=` / `?project=` / `?file=`) is the route data, so a link
// that only changes it (project picker, Back / Forward, a chat file link) updates the open page without a reload.
import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";
import type { SolidRouteProps } from "../../app-route-types.tsx";

export const page = definePage({
  ...routePageSpec("code"),
  loaderDeps: (_context, location) => location.search,
  loader: (_context, { location }) => location.search,
  component: () =>
    import("./ide-page.tsx").then((module) => ({
      renderSolid: (props: SolidRouteProps<string>) => <module.IdePage search={props.data ?? window.location.search} />,
    })),
});
