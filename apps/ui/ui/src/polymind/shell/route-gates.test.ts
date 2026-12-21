import { describe, expect, it } from "vitest";
import { APP_ROUTE_IDS } from "../../app-route-paths.ts";
import {
  HIDDEN_ROUTE_REPLACEMENTS,
  HIDDEN_ROUTES,
  isRouteAlias,
  isRouteHidden,
  ROUTE_ALIASES,
  redirectHiddenRoute,
  upstreamRouteSupported,
  visibleRouteIds,
} from "./route-gates.ts";

describe("route gates", () => {
  it("only lists real route ids", () => {
    const known = new Set<string>(APP_ROUTE_IDS);
    expect([...HIDDEN_ROUTES].filter((id) => !known.has(id))).toEqual([]);
  });

  it("hides pages Polymind does not have", () => {
    for (const id of ["lobsterdex", "custodian"]) {
      expect(isRouteHidden(id)).toBe(true);
      expect(upstreamRouteSupported({}, id)).toBe(false);
    }
  });

  it("keeps the pages Polymind ships", () => {
    for (const id of [
      "chat", "new-session", "sessions", "activity", "projects", "council", "studio", "setup", "accounts",
      "local-models", "skill-packs", "access", "roles", "apps", "labs", "infrastructure", "portals", "cloud-workers", "plugins", "skills", "plugin", "plugin-settings", "skill-settings", "skill-workshop", "model-providers", "model-setup", "updates", "mcp", "config", "appearance", "notifications", "profile", "about", "agents", "meetings", "usage", "cron", "workboard", "automation",
    ]) {
      expect(isRouteHidden(id)).toBe(false);
    }
  });

  it("keeps duplicate upstream routes openable and points each at a real page", () => {
    const known = new Set<string>(APP_ROUTE_IDS);
    for (const [from, [target]] of Object.entries(ROUTE_ALIASES)) {
      expect(known.has(from), from).toBe(true);
      expect(isRouteHidden(from), from).toBe(false);
      expect(isRouteAlias(from), from).toBe(true);
      expect(known.has(target) && !isRouteHidden(target) && !isRouteAlias(target), target).toBe(true);
    }
    expect(isRouteAlias("accounts")).toBe(false);
    expect(isRouteAlias(undefined)).toBe(false);
  });

  it("filters route lists", () => {
    expect(visibleRouteIds(["chat", "lobsterdex", "studio", "usage", "cron"])).toEqual(["chat", "studio", "usage", "cron"]);
    expect(isRouteHidden(undefined)).toBe(false);
  });

  it("sends in-app links to a hidden page to its Polymind replacement", () => {
    expect(redirectHiddenRoute("communications")).toBe("channels");
    expect(redirectHiddenRoute("chat")).toBe("chat");
    expect(redirectHiddenRoute("lobsterdex")).toBe("lobsterdex"); // no replacement: the friendly page shows
    const known = new Set<string>(APP_ROUTE_IDS);
    for (const [from, target] of Object.entries(HIDDEN_ROUTE_REPLACEMENTS)) {
      expect(isRouteHidden(from)).toBe(true);
      expect(known.has(target) && !isRouteHidden(target)).toBe(true);
    }
  });
});
