import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { ct } from "../../../polymind/chat/i18n.ts";
import { isModelGoneOption } from "./chat-model-picker-options.ts";

describe("a model the provider no longer offers (S1-18)", () => {
  it("is marked from the server's unavailableReason and cannot be picked", () => {
    expect(isModelGoneOption({ disabled: true, unavailableReason: "model-gone" })).toBe(true);
    expect(isModelGoneOption({ disabled: false, unavailableReason: "model-gone" })).toBe(false);
    expect(isModelGoneOption({ disabled: true, unavailableReason: "cooldown" })).toBe(false);
  });
  it("is labelled in English and Turkish", () => {
    expect(ct("model.gone")).toBe("No longer offered by the provider");
    locale.value = "tr";
    expect(ct("model.gone")).toBe("Sağlayıcı artık sunmuyor");
    locale.value = "en";
  });
});
