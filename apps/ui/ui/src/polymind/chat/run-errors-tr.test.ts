import { describe, expect, it, vi } from "vitest";

vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => "tr" }));

import { friendlyRunError } from "./run-errors.ts";

describe("Auto opt-in hint in a Turkish window (S1-61)", () => {
  it("reads in Turkish", () => {
    const sub =
      'model not found: no usable model matches tags ["chat"]. Enable a provider and add a key (or start a local runtime) in Settings. Signed-in subscription apps are used by Auto only when you allow them under Routing, or pick one of their models.';
    const text = friendlyRunError(sub);
    expect(text).toMatch(/Yönlendirme bölümünde izin verirseniz/);
    expect(text).toMatch(/abonelik/);
    expect(text).not.toMatch(/Routing|Signed-in/);
    expect(friendlyRunError(sub.replace("Signed-in subscription apps", "Trial providers"))).toMatch(/Deneme sağlayıcılarını/);
  });
});
