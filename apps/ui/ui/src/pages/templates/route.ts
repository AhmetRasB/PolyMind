// POLYMIND: the Templates route holds reusable prompt / agent presets (the upstream ClawHub catalog does not exist here).
// `TemplatesRouteData` stays for the upstream catalog view.
import type { RouteLocation } from "@openclaw/uirouter";
import { defineSolidPage } from "../../app-route-types.tsx";

export type TemplatesRouteData = { location: RouteLocation; basePath: string };

export const page = defineSolidPage("templates", () =>
  import("../../polymind/templates/templates-page.tsx").then((module) => module.TemplatesPage),
);
