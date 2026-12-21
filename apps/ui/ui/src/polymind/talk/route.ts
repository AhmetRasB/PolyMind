// POLYMIND: Settings > Talk page (voice conversation). Replaces the upstream realtime-provider settings page.
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("talk", () => import("./talk-page.tsx").then((module) => module.TalkPage));
