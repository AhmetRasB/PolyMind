// S2-298: what the phone says when the computer refuses a call. Raising the permission helps only when that is the reason.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { GatewayRequestError } from "./gateway-lite.ts";

const denied = (reason?: string) =>
  new GatewayRequestError("REMOTE_METHOD_DENIED", "x", { code: "REMOTE_METHOD_DENIED", ...(reason ? { reason } : {}) });

describe("a refused call", () => {
  it("is for the computer only when no permission allows it", () => {
    for (const reason of ["param_retry", "param_cwd", "param_permission_mode", "never_remote", "unclassified"]) {
      expect(denied(reason).computerOnly).toBe(true);
    }
    expect(denied("scope").computerOnly).toBe(false);
    // an older computer gives no reason
    expect(denied().computerOnly).toBe(false);
    expect(new GatewayRequestError("OTHER", "x", { reason: "param_cwd" }).computerOnly).toBe(false);
  });

  it("has its own text in the chat, in both languages", () => {
    const chat = readFileSync(new URL("../pages/remote/chat.ts", import.meta.url), "utf8");
    expect(chat).toContain('e.computerOnly ? "chat.err.computerOnly" : "chat.err.denied"');
    const texts = readFileSync(new URL("./i18n.ts", import.meta.url), "utf8").match(/"chat\.err\.computerOnly": "([^"]+)"/gu);
    expect(texts).toHaveLength(2);
    expect(texts![0]).toContain("computer itself");
    expect(texts![1]).toContain("bilgisayarın kendisinde");
  });
});
