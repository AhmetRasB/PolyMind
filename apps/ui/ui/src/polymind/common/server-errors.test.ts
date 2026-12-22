import { describe, expect, it } from "vitest";
import {
  GATEWAY_CLIENT_STOPPED,
  GATEWAY_CLOSED,
  GATEWAY_NOT_CONNECTED,
  GatewayTransportError,
  gatewayTransportErrorCode,
} from "@openclaw/gateway-client/browser";
import { errText } from "./rpc.ts";
import {
  isConnectionError,
  isConnectionErrorValue,
  localizeErrorValue,
  localizeServerError,
} from "./server-errors.ts";

describe("localizeServerError", () => {
  it("turns transport errors into plain words in both languages", () => {
    expect(localizeServerError("gateway not connected", "en")).toMatch(/^Polymind is not connected/);
    expect(localizeServerError("gateway not connected", "tr")).toMatch(/^Polymind'e şu an bağlı değil/);
    expect(localizeServerError("Not connected", "tr")).toMatch(/bağlı değil/);
    const closed = "gateway closed (4000): inbound silence probe timeout";
    expect(localizeServerError(closed, "en")).toMatch(/^The connection to Polymind was interrupted/);
    expect(localizeServerError(closed, "tr")).toMatch(/^Polymind ile bağlantı kesildi/);
    expect(localizeServerError(closed, "tr")).not.toContain("gateway");
    expect(isConnectionError(closed)).toBe(true);
    expect(isConnectionError("unknown agent: x")).toBe(false);
  });

  it("translates common server errors for the Turkish UI", () => {
    expect(localizeServerError("unknown agent: does-not-exist", "tr")).toBe("Böyle bir ajan yok: does-not-exist");
    expect(localizeServerError("path is not allowed", "tr")).toBe("Bu yola izin verilmiyor.");
    expect(localizeServerError("key required", "tr")).toBe("Eksik bilgi: key.");
    expect(localizeServerError("`sessionId` is required", "tr")).toBe("Eksik bilgi: sessionId.");
    expect(localizeServerError("unknown method: nope.method", "tr")).toMatch(/desteklemiyor: nope\.method$/);
    expect(localizeServerError("port must be between 1024 and 65535", "tr")).toBe("Port 1024 ile 65535 arasında olmalı.");
    expect(localizeServerError("invalid: path is not allowed", "tr")).toBe("Geçersiz istek: Bu yola izin verilmiyor.");
  });

  it("keeps English server text in English and unknown texts as they are", () => {
    expect(localizeServerError("path is not allowed", "en")).toBe("path is not allowed");
    expect(localizeServerError("Provider said: quota for model x", "tr")).toBe("Provider said: quota for model x");
    expect(localizeServerError("", "tr")).toBe("");
  });

  it("clips echoed input", () => {
    const key = "k".repeat(60_000);
    const tr = localizeServerError(`session not found: ${key}`, "tr");
    const en = localizeServerError(`session not found: ${key}`, "en");
    expect(tr.length).toBeLessThan(120);
    expect(en.length).toBeLessThan(120);
    expect(en.endsWith("…")).toBe(true);
    expect(localizeServerError("x".repeat(5000), "en").length).toBeLessThanOrEqual(500);
  });
});

describe("coded gateway transport errors", () => {
  it("are recognised by code, not by their English text", () => {
    const notConnected = new GatewayTransportError(GATEWAY_NOT_CONNECTED);
    expect(notConnected.message).toBe("gateway not connected");
    expect(gatewayTransportErrorCode(notConnected)).toBe(GATEWAY_NOT_CONNECTED);
    expect(localizeErrorValue(notConnected, "tr")).toMatch(/^Polymind'e şu an bağlı değil/);
    const closed = new GatewayTransportError(GATEWAY_CLOSED, { code: 4000, reason: "probe" });
    expect(closed.closeCode).toBe(4000);
    expect(localizeErrorValue(closed, "en")).toMatch(/^The connection to Polymind was interrupted/);
    // A copy that lost its class (structured clone) still carries the code.
    expect(localizeErrorValue({ code: "GATEWAY_CLIENT_STOPPED", message: "x" }, "en")).toMatch(/not connected/);
    expect(isConnectionErrorValue(new GatewayTransportError(GATEWAY_CLIENT_STOPPED))).toBe(true);
    expect(isConnectionErrorValue(new Error("unknown agent: x"))).toBe(false);
    expect(localizeErrorValue(new Error("path is not allowed"), "tr")).toBe("Bu yola izin verilmiyor.");
    expect(errText(notConnected)).not.toContain("gateway");
  });
});
