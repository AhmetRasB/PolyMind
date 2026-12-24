// S2-78: `#gatewayUrl=` from the page address may only name a loopback gateway; close 1013 explains the window cap.
import { GATEWAY_CLOSED, GatewayTransportError } from "@openclaw/gateway-client/browser";
import { describe, expect, it } from "vitest";
import { isConnectionErrorValue, localizeErrorValue, localizeServerError } from "../common/server-errors.ts";
import { isLoopbackGatewayUrl } from "./gateway-url-policy.ts";

describe("gateway address from the page URL", () => {
  it("accepts loopback gateways", () => {
    for (const url of [
      "ws://127.0.0.1:18999",
      "ws://localhost:4000/",
      "wss://localhost:4000",
      "ws://[::1]:4000",
      "ws://polymind.localhost:4000",
      "ws://127.0.0.2:4000",
    ]) {
      expect(isLoopbackGatewayUrl(url), url).toBe(true);
    }
  });

  it("ignores other machines and other schemes", () => {
    for (const url of [
      "wss://gateway.example.com",
      "ws://192.168.1.20:4000",
      "ws://127.0.0.1.example.com:4000",
      "ws://localhost.example.com",
      "http://127.0.0.1:4000",
      "javascript:alert(1)",
      "not a url",
      "",
    ]) {
      expect(isLoopbackGatewayUrl(url), url).toBe(false);
    }
  });
});

describe("connection cap", () => {
  it("explains close code 1013 in both languages", () => {
    expect(localizeServerError("gateway closed (1013): too many connections", "en")).toMatch(/Too many Polymind windows/u);
    expect(localizeServerError("gateway closed (1013): too many connections", "tr")).toMatch(/Çok fazla Polymind penceresi/u);
    const closed = new GatewayTransportError(GATEWAY_CLOSED, { code: 1013, reason: "too many connections" });
    expect(localizeErrorValue(closed, "en")).toMatch(/Too many Polymind windows/u);
    // a 1013 close for another reason, or without one, says nothing about the number of windows
    for (const close of [{ code: 4000, reason: "x" }, { code: 1013, reason: "slow consumer" }, { code: 1013, reason: "" }]) {
      const other = new GatewayTransportError(GATEWAY_CLOSED, close);
      expect(localizeErrorValue(other, "en")).toMatch(/interrupted/u);
      expect(localizeErrorValue(other, "tr")).toMatch(/kesildi/u);
      expect(localizeServerError(other.message, "en")).toMatch(/interrupted/u);
      expect(isConnectionErrorValue(other)).toBe(true);
    }
  });
});
