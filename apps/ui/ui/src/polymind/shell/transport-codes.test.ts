// S2-133: gateway transport errors are recognised by their code, not by the English "gateway not connected" text.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { GATEWAY_CLOSED, GATEWAY_NOT_CONNECTED, GatewayTransportError } from "@openclaw/gateway-client/browser";
import { describe, expect, it, vi } from "vitest";

const locale = { value: "tr" };
vi.mock("../../lib/reactive/i18n.ts", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  getLocale: () => locale.value,
}));

const { formatUiError } = await import("../../lib/format-error.ts");

const src = join(dirname(fileURLToPath(import.meta.url)), "../..");

describe("transport errors by code", () => {
  it("formats a coded error in the UI language, whatever its message says", () => {
    locale.value = "tr";
    const error = new GatewayTransportError(GATEWAY_NOT_CONNECTED);
    Object.defineProperty(error, "message", { value: "some other wording" });
    expect(formatUiError(error)).toMatch(/^Polymind'e şu an bağlı değil/u);
    expect(formatUiError(new GatewayTransportError(GATEWAY_CLOSED, { code: 4000, reason: "x" }))).toMatch(
      /^Polymind ile bağlantı kesildi/u,
    );
    locale.value = "en";
    expect(formatUiError(error)).toMatch(/^Polymind is not connected right now/u);
  });

  it("no longer compares the English text in the shared session helpers", () => {
    for (const file of ["lib/format-error.ts", "lib/sessions/session-describe.ts", "lib/sessions/session-placement-startup.ts"]) {
      expect(readFileSync(join(src, file), "utf8"), file).not.toMatch(/"gateway not connected"/u);
    }
  });
});
