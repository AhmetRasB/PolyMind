// S1-59: the gateway model schema knows the Polymind server's unavailable reasons and cliProblem, and the picker has
// EN and TR text for them.
import { Value } from "typebox/value";
import { describe, expect, it, vi } from "vitest";
import { ModelChoiceSchema } from "../../../../packages/gateway-protocol/src/schema/model-catalog.ts";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../i18n/index.ts", async (importOriginal) => {
  const real = await importOriginal<typeof import("../../i18n/index.ts")>();
  return { ...real, i18n: Object.assign(Object.create(real.i18n), { getLocale: () => locale.value }) };
});

const { chatModelUnavailableMessage } = await import("./model-select-state.ts");

const model = (extra: Record<string, unknown>) => ({ id: "m", name: "M", provider: "cli", ...extra });

describe("Polymind model reasons in the gateway schema", () => {
  it("accepts model-gone, not-eligible and cliProblem", () => {
    expect(Value.Check(ModelChoiceSchema, model({ available: false, unavailableReason: "model-gone" }))).toBe(true);
    expect(
      Value.Check(
        ModelChoiceSchema,
        model({ available: false, unavailableReason: "not-eligible", cliProblem: "not_eligible" }),
      ),
    ).toBe(true);
    expect(Value.Check(ModelChoiceSchema, model({ unavailableReason: "something-else" }))).toBe(false);
  });

  it("words not-eligible and model-gone in English and Turkish", () => {
    locale.value = "en";
    expect(chatModelUnavailableMessage("not-eligible")).toMatch(/^This account may not use this model/u);
    expect(chatModelUnavailableMessage("model-gone")).toMatch(/^The provider no longer offers/u);
    locale.value = "tr";
    expect(chatModelUnavailableMessage("not-eligible")).toMatch(/^Bu hesap bu modeli CLI/u);
    expect(chatModelUnavailableMessage("model-gone")).toMatch(/^Sağlayıcı bu modeli artık sunmuyor/u);
    locale.value = "en";
  });
});
