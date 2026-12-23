import { describe, expect, it, vi } from "vitest";

const locale = { value: "tr" };
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

const { agentLabel, tc } = await import("./strings.ts");

describe("channel strings (S2-135)", () => {
  it("shows built-in agent names in Turkish", () => {
    locale.value = "tr";
    expect(agentLabel({ id: "builtin:coder", name: "Coder" })).toBe("Kodlayıcı");
    expect(agentLabel({ id: "builtin:docs", name: "Docs writer" })).toBe("Belge yazarı");
  });

  it("keeps a user's own agent name, and English in English", () => {
    locale.value = "tr";
    expect(agentLabel({ id: "a1b2", name: "Coder" })).toBe("Coder");
    locale.value = "en";
    expect(agentLabel({ id: "builtin:coder", name: "Coder" })).toBe("Coder");
  });

  it("uses Vazgeç for Cancel", () => {
    locale.value = "tr";
    expect(tc("cancel")).toBe("Vazgeç");
  });
});

describe("channel warning and code texts (S2-151, S2-172)", () => {
  it("exist in English and Turkish", () => {
    for (const key of ["fSubscriptionPublic", "savedSubscriptionPublic", "errUnknownModel", "errPrivateUrl"] as const) {
      locale.value = "en";
      const en = tc(key);
      locale.value = "tr";
      const tr = tc(key);
      expect(en.length).toBeGreaterThan(10);
      expect(tr).not.toBe(en);
    }
  });
});

describe("discard-changes dialog texts (S2-21)", () => {
  it("exist in English and Turkish", () => {
    for (const key of ["discardTitle", "discardBody", "discardConfirm", "keepEditing"] as const) {
      locale.value = "en";
      const en = tc(key);
      locale.value = "tr";
      expect(tc(key)).not.toBe(en);
    }
  });
});
