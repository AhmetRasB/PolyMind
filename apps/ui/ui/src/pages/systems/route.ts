// POLYMIND: the Systems route shows this computer and the Polymind server (the upstream fleet of paired machines does not exist here).
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("systems", () =>
  import("../../polymind/systems/systems-page.tsx").then((module) => module.SystemsPage),
);
