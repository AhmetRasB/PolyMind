// S2-78: `#gatewayUrl=` in the page address is ignored (and removed) unless it names this machine.
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { UiSettings } from "./settings.ts";
import { resolveApplicationStartupSettings } from "./startup-settings.ts";

const settings = { gatewayUrl: "ws://127.0.0.1:4000", token: "" } as UiSettings;
const start = (hash: string) =>
  resolveApplicationStartupSettings(settings, { pathname: "/chat", search: "", hash });

beforeAll(() => {
  vi.stubGlobal("window", globalThis);
});

describe("startup gateway address", () => {
  it("ignores a remote gateway and what came with it", () => {
    const startup = start("#gatewayUrl=wss%3A%2F%2Fgateway.example.com&token=x");
    expect(startup.pendingGatewayUrl).toBeNull();
    expect(startup.pendingGatewayToken).toBeNull();
    expect(startup.settings.gatewayUrl).toBe(settings.gatewayUrl);
    expect(startup.settings.token).toBe("");
    expect(startup.location.hash).toBe("");
  });

  it("still asks about another gateway on this machine", () => {
    expect(start("#gatewayUrl=ws%3A%2F%2F127.0.0.1%3A5000").pendingGatewayUrl).toBe("ws://127.0.0.1:5000");
  });
});
