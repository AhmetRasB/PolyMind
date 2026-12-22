import { beforeAll, describe, expect, it } from "vitest";
import { canonicalSettingsLocation } from "../../pages/config/route.ts";

beforeAll(() => {
  // a plain browser window (not the native embed host)
  (globalThis as { window?: unknown }).window ??= {};
});

describe("bare /settings and /dashboard", () => {
  it("/settings opens the first settings page, not the chat", () => {
    expect(canonicalSettingsLocation("settings", { pathname: "/settings", search: "", hash: "" }, "")?.pathname).toBe(
      "/settings/profile",
    );
  });

  it("/dashboard opens the Dashboard page", () => {
    expect(
      canonicalSettingsLocation("dashboard", { pathname: "/dashboard", search: "", hash: "" }, "")?.pathname,
    ).toBe("/dashboards");
    expect(
      canonicalSettingsLocation("dashboard", { pathname: "/dashboard/main", search: "", hash: "" }, ""),
    ).toBeUndefined();
  });
});
