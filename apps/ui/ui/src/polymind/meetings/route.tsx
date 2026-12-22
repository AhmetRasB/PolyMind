// POLYMIND: /meetings route (lazy page). The query (`?id=`) is the route data, so a link that only changes it (the
// recording banner's "Open meeting", a detected-meeting toast) opens that meeting on an already open page.
import { definePage } from "@openclaw/uirouter";
import { routePageSpec } from "../../app-route-paths.ts";
import type { SolidRouteProps } from "../../app-route-types.tsx";

export const page = definePage({
  ...routePageSpec("meetings"),
  loaderDeps: (_context, location) => location.search,
  loader: (_context, { location }) => location.search,
  component: () =>
    import("./meetings-page.tsx").then((module) => ({
      renderSolid: (props: SolidRouteProps<string>) => <module.MeetingsPage search={props.data ?? window.location.search} />,
    })),
});
