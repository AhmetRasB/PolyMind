import {
  GATEWAY_CLIENT_STOPPED,
  GATEWAY_CLOSED,
  GATEWAY_NOT_CONNECTED,
  GatewayTransportError,
} from "@openclaw/gateway-client/browser";
import { describe, expect, it } from "vitest";
import { sendFailedBeforeTransport, sendLostConnection } from "./send-transport.ts";

describe("queued send transport failures by code (S2-133)", () => {
  it("knows a send that never left the device by its code", () => {
    expect(sendFailedBeforeTransport(new GatewayTransportError(GATEWAY_NOT_CONNECTED))).toBe(true);
    expect(sendFailedBeforeTransport({ code: GATEWAY_NOT_CONNECTED, message: "Polymind bağlı değil" })).toBe(true);
    expect(sendFailedBeforeTransport(new GatewayTransportError(GATEWAY_CLOSED, { code: 4000, reason: "x" }))).toBe(false);
    // the English text alone no longer counts
    expect(sendFailedBeforeTransport(new Error("gateway not connected"))).toBe(false);
  });

  it("waits for the reconnect after a closed or missing connection", () => {
    expect(sendLostConnection(new GatewayTransportError(GATEWAY_NOT_CONNECTED))).toBe(true);
    expect(sendLostConnection(new GatewayTransportError(GATEWAY_CLOSED, { code: 1006, reason: "" }))).toBe(true);
    expect(sendLostConnection(new GatewayTransportError(GATEWAY_CLIENT_STOPPED))).toBe(false);
    expect(sendLostConnection(new Error("WebSocket error"))).toBe(true);
    expect(sendLostConnection(new Error("boom"))).toBe(false);
  });
});
