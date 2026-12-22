// POLYMIND: Settings > Automation route. Replaces the upstream config-form section (empty in Polymind) with the hub page.
import { defineSolidPage } from "../../app-route-types.tsx";

export const automationPage = defineSolidPage("automation", () =>
  import("./hub-page.tsx").then((module) => module.AutomationHubPage),
);
