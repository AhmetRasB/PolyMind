// S2-36: "Back to app" never returns to a Settings page or to a route that only redirects into Settings.
import { describe, expect, it } from "vitest";
import { isWorkspaceLocation } from "./workspace-location.ts";

describe("isWorkspaceLocation", () => {
  it("keeps app pages", () => {
    expect(isWorkspaceLocation("chat")).toBe(true);
    expect(isWorkspaceLocation("usage")).toBe(true);
    expect(isWorkspaceLocation("council")).toBe(true);
  });

  it("skips Settings pages and alias routes that open them", () => {
    expect(isWorkspaceLocation("accounts")).toBe(false);
    expect(isWorkspaceLocation("skill-packs")).toBe(false);
    expect(isWorkspaceLocation("plugins")).toBe(false);
    expect(isWorkspaceLocation("model-providers")).toBe(false);
    expect(isWorkspaceLocation(undefined)).toBe(false);
  });

  it("skips pages that Settings opens for an errand, so Back leaves Settings for the last chat", () => {
    expect(isWorkspaceLocation("memory-import")).toBe(false);
    expect(isWorkspaceLocation("setup")).toBe(false);
  });
});
