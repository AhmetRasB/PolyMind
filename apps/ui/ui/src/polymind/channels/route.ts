// POLYMIND: channels. Replaces the upstream Channels page (OpenClaw plugin/config-schema driven) with a Polymind page
// for the channel types pm-gateway really supports (Telegram, Discord, Slack, webhook).
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("channels", () => import("./channels-page.tsx").then((module) => module.ChannelsPage));
