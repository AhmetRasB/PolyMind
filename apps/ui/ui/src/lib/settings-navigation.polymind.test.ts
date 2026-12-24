// S2-36: every Settings page highlights one item that is really in the Settings menu.
import { describe, expect, it } from "vitest";
import { isSettingsNavigationRoute, visibleSettingsNavigationGroups } from "../app-navigation.ts";
import { APP_ROUTE_IDS } from "../app-route-paths.ts";
import { isRouteHidden } from "../polymind/shell/route-gates.ts";
import { settingsNavigationHighlightRoute } from "./settings-navigation.ts";

const menu = new Set<string>(visibleSettingsNavigationGroups(true).flatMap((group) => group.routes));

describe("settingsNavigationHighlightRoute", () => {
  it("highlights a page that is in the menu as itself", () => {
    for (const routeId of APP_ROUTE_IDS.filter((id) => menu.has(id))) {
      expect(settingsNavigationHighlightRoute(routeId), routeId).toBe(routeId);
    }
  });

  it("highlights the page that a Settings route opens or belongs to", () => {
    expect(settingsNavigationHighlightRoute("plugin-settings")).toBe("skill-packs");
    expect(settingsNavigationHighlightRoute("skill-settings")).toBe("skill-packs");
    expect(settingsNavigationHighlightRoute("model-providers")).toBe("accounts");
    expect(settingsNavigationHighlightRoute("model-setup")).toBe("accounts");
    expect(settingsNavigationHighlightRoute("updates")).toBe("accounts");
    expect(settingsNavigationHighlightRoute("ai-agents")).toBe("agents");
  });

  it("leaves no Settings page without a highlighted item", () => {
    // config only redirects before it opens, mcp opens the Studio, the device pages need the native app
    const elsewhere = new Set<string>(["config", "mcp", "device", "device-permissions"]);
    const lost = APP_ROUTE_IDS.filter(
      (id) =>
        isSettingsNavigationRoute(id) &&
        !isRouteHidden(id) &&
        !elsewhere.has(id) &&
        !menu.has(settingsNavigationHighlightRoute(id)),
    );
    expect(lost).toEqual([]);
  });
});
