// S2-135: the /setup page's title (also shown in the mobile header) follows the UI language.
import { describe, expect, it, vi } from "vitest";

const locale = { value: "tr" };
vi.mock("../../lib/reactive/i18n.ts", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  getLocale: () => locale.value,
}));

const { subtitleForRoute, titleForRoute } = await import("../../app-navigation.ts");

describe("/setup title", () => {
  it("is Turkish in Turkish", () => {
    locale.value = "tr";
    expect(titleForRoute("setup")).toBe("Modellerinizi kurun");
    expect(subtitleForRoute("setup")).toMatch(/^Ücretsiz API anahtarlarını/u);
  });

  it("is English in English", () => {
    locale.value = "en";
    expect(titleForRoute("setup")).toBe("Set up your models");
  });
});
