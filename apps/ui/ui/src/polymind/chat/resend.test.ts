import { describe, expect, it, vi } from "vitest";
import { canResend, registerResendHandler, resendMessage } from "./resend.ts";

describe("resend registry", () => {
  it("routes a message to the handler of its session", () => {
    const handler = vi.fn();
    registerResendHandler("s1", handler);
    expect(resendMessage("s1", "  merhaba  ", "send")).toBe(true);
    expect(handler).toHaveBeenCalledWith("merhaba", "send");
    expect(resendMessage("s1", "x", "edit")).toBe(true);
    expect(handler).toHaveBeenLastCalledWith("x", "edit");
  });
  it("ignores unknown sessions and empty text", () => {
    registerResendHandler("s2", vi.fn());
    expect(resendMessage("nope", "x", "send")).toBe(false);
    expect(resendMessage("s2", "   ", "send")).toBe(false);
    expect(resendMessage(undefined, "x", "send")).toBe(false);
    expect(canResend("s2")).toBe(true);
    expect(canResend("nope")).toBe(false);
  });
});
