// POLYMIND: Settings > Local models page.
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("local-models", () => import("./local-page.tsx").then((module) => module.LocalModelsPage));
