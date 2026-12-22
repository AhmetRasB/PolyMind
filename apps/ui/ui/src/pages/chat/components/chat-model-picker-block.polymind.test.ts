import { describe, expect, it } from "vitest";
import { polymindBlockText, type PolymindBlockReason } from "./chat-model-picker-labels.ts";

const option = (o: { disabled?: boolean; blockReason?: PolymindBlockReason; unavailableReason?: string }) => o;

describe("a picker row that cannot be picked says why (S1-18, S1-56)", () => {
  it("names a CLI sign-in problem and a model that is gone", () => {
    expect(polymindBlockText(option({ disabled: true, blockReason: "sign_in_again" }))).toBe("Sign in to this app again");
    expect(polymindBlockText(option({ disabled: true, blockReason: "not_eligible" }))).toBe("Not available for this account");
    expect(polymindBlockText(option({ disabled: true, blockReason: "model-gone" }))).toBe("No longer offered by the provider");
    expect(polymindBlockText(option({ disabled: true, unavailableReason: "model-gone" }))).toBe("No longer offered by the provider");
  });
  it("adds nothing for other reasons or an enabled row", () => {
    expect(polymindBlockText(option({ disabled: true, unavailableReason: "cooldown" }))).toBe("");
    expect(polymindBlockText(option({ disabled: false, blockReason: "sign_in_again" }))).toBe("");
    expect(polymindBlockText(option({}))).toBe("");
  });
});
