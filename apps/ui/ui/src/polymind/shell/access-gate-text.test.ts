// S0-11: the access-gate help no longer tells the desktop user to open "the address Polymind printed": the desktop
// app prints none (a debug build prints a QA link only after the user allows it).
import { describe, expect, it, vi } from "vitest";

const locale = { value: "en" };
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { pshell } from "./i18n.ts";

describe("access gate help text (S0-11)", () => {
  it("says the link comes from a server's terminal and that the desktop app prints none", () => {
    for (const lang of ["en", "tr"]) {
      locale.value = lang;
      const step = pshell("link.step.browser");
      expect(step).toContain("#token=");
      expect(step).toMatch(lang === "en" ? /desktop app prints no link/ : /Masaüstü uygulaması bağlantı yazdırmaz/);
      expect(pshell("link.network.step.browser")).toMatch(lang === "en" ? /terminal/ : /terminal/);
    }
  });
  it("no longer promises an address printed when Polymind started", () => {
    locale.value = "en";
    expect(pshell("link.step.browser")).not.toMatch(/printed when it started/);
    expect(pshell("link.network.step.browser")).not.toMatch(/printed when it started/);
  });
});
