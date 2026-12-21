// POLYMIND: Settings > Skills & plugins (import, catalog, installed plugins, MCP review).
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("skill-packs", () => import("./packs-page.tsx").then((module) => module.SkillPacksPage));
