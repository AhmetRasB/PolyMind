import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../../lib/reactive/i18n.ts", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  getLocale: () => locale.value,
}));

import {
  pickerLabel,
  polymindBlockReason,
  polymindModelBadges,
  polymindOptionFields,
  polymindVerifiedDate,
} from "./chat-model-picker-labels.ts";
import { isModelGoneOption } from "./chat-model-picker-options.ts";

describe("picker labels from the router's tags (S1-02, S1-03, S1-08, S1-12, S1-26)", () => {
  it("shows subscription, trial, experimental, best effort and unverified, in a fixed order", () => {
    expect(
      polymindModelBadges(["unverified", "coding", "best-effort", "experimental", "trial", "subscription", "free"]),
    ).toEqual(["subscription", "trial", "experimental", "best-effort", "unverified"]);
    expect(polymindModelBadges(undefined)).toEqual([]);
    expect(polymindModelBadges(null)).toEqual([]);
  });
  it("reads the verified date of a free model", () => {
    expect(polymindVerifiedDate(["free", "verified:2026-12-20"])).toBe("2026-12-20");
    expect(polymindVerifiedDate(["verified:later"])).toBeUndefined();
  });
  it("has English and Turkish text for every label, with a neutral trial note", () => {
    for (const key of ["subscription", "trial", "experimental", "best-effort", "unverified"] as const) {
      locale.value = "en";
      const en = [pickerLabel(key), pickerLabel(`${key}.help`)];
      locale.value = "tr";
      const tr = [pickerLabel(key), pickerLabel(`${key}.help`)];
      expect(en.every(Boolean) && tr.every(Boolean)).toBe(true);
      expect(tr).not.toEqual(en);
    }
    locale.value = "en";
    expect(pickerLabel("trial.help")).toBe(
      "Trial: a one-time or time-limited allowance. It may need a payment method at the provider.",
    );
    expect(pickerLabel("best-effort")).toBe("best effort");
  });
});

describe("models that cannot be picked (S1-18 and S1-56, UI half)", () => {
  it("reads a model the provider no longer offers from either field", () => {
    expect(polymindBlockReason({ available: false, unavailableReason: "model-gone" })).toBe("model-gone");
    expect(polymindBlockReason({ unavailable: true })).toBe("model-gone");
    expect(polymindBlockReason({ available: true, unavailableReason: "model-gone" })).toBeUndefined();
  });
  it("reads a CLI sign-in problem in either spelling", () => {
    expect(polymindBlockReason({ cliProblem: "sign_in_again" })).toBe("sign_in_again");
    expect(polymindBlockReason({ cliProblem: "not-eligible" })).toBe("not_eligible");
    expect(polymindBlockReason({ available: false, unavailableReason: "sign-in-again" })).toBe("sign_in_again");
    expect(polymindBlockReason({ cliProblem: null, available: false, unavailableReason: "auth-failed" })).toBeUndefined();
  });
  it("tolerates a server that sends none of these fields", () => {
    expect(polymindBlockReason({ id: "x", available: true })).toBeUndefined();
    expect(polymindBlockReason(undefined)).toBeUndefined();
    expect(polymindOptionFields({ id: "x" })).toEqual({});
    expect(polymindOptionFields(undefined)).toEqual({});
  });
  it("builds the option fields; a blocked one is marked gone only for a model-gone reason", () => {
    const gone = polymindOptionFields({ tags: ["free", "unverified"], unavailable: true });
    expect(gone).toEqual({ badges: ["unverified"], blockReason: "model-gone" });
    expect(isModelGoneOption({ disabled: true, ...gone })).toBe(true);
    const cli = polymindOptionFields({ tags: ["subscription"], cliProblem: "not_eligible" });
    expect(cli).toEqual({ badges: ["subscription"], blockReason: "not_eligible" });
    expect(isModelGoneOption({ disabled: true, ...cli })).toBe(false);
  });
  it("says why in English and Turkish", () => {
    locale.value = "en";
    expect(pickerLabel("sign_in_again")).toBe("Sign in to this app again");
    expect(pickerLabel("not_eligible")).toBe("Not available for this account");
    locale.value = "tr";
    expect(pickerLabel("sign_in_again")).toBe("Bu uygulamada yeniden oturum açın");
    expect(pickerLabel("not_eligible")).toBe("Bu hesap için kullanılamıyor");
    locale.value = "en";
  });
});
