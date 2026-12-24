// POLYMIND: what the question before a preset is deleted says about its users (S2-195).
import { beforeEach, describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", async (original) => ({ ...(await original<object>()), getLocale: () => locale.value }));

import { ta } from "./strings.ts";

describe("preset delete question", () => {
  beforeEach(() => {
    locale.value = "en";
  });

  it("says that the default and the plan model go back by themselves", () => {
    expect(ta("presetDeleteDefault")).toContain("goes back to Auto");
    expect(ta("presetDeletePlan")).toContain("goes back to the default model");
    locale.value = "tr";
    expect(ta("presetDeleteDefault")).toContain("yeniden Otomatik");
    expect(ta("presetDeletePlan")).toContain("yeniden varsayılan modeli kullanır");
  });

  it("asks for another model only for the aliases", () => {
    expect(ta("presetDeleteInUse", { users: "fast" })).toBe("Aliases that use it stop working until you pick another model for them: fast.");
    locale.value = "tr";
    expect(ta("presetDeleteInUse", { users: "fast" })).toMatch(/^Onu kullanan takma adlar.*: fast\.$/);
  });
});
