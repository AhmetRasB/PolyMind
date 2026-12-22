import { createMemo, createRoot, flush } from "solid-js";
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
  it("drops a pane's handler on dispose and falls back to another pane of the same session", () => {
    const first = vi.fn();
    const second = vi.fn();
    const disposeFirst = registerResendHandler("s3", first);
    const disposeSecond = registerResendHandler("s3", second);
    expect(resendMessage("s3", "a", "send")).toBe(true);
    expect(second).toHaveBeenCalledWith("a", "send");
    disposeSecond();
    expect(resendMessage("s3", "b", "send")).toBe(true);
    expect(first).toHaveBeenCalledWith("b", "send");
    disposeFirst();
    expect(canResend("s3")).toBe(false);
    expect(resendMessage("s3", "c", "send")).toBe(false);
  });
  it("keeps the session resendable while one pane replaces its registration", () => {
    const disposeOld = registerResendHandler("s4", vi.fn());
    const fresh = vi.fn();
    const disposeNew = registerResendHandler("s4", fresh);
    disposeOld();
    expect(canResend("s4")).toBe(true);
    expect(resendMessage("s4", "x", "edit")).toBe(true);
    expect(fresh).toHaveBeenCalledWith("x", "edit");
    disposeNew();
    disposeNew();
    expect(canResend("s4")).toBe(false);
  });
  it("updates the buttons when a pane starts or stops handling a session", () => {
    createRoot((disposeRoot) => {
      const visible = createMemo(() => canResend("s6"));
      expect(visible()).toBe(false);
      const dispose = registerResendHandler("s6", vi.fn());
      flush();
      expect(visible()).toBe(true);
      dispose();
      flush();
      expect(visible()).toBe(false);
      disposeRoot();
    });
  });
  it("does not let a stale disposer remove a newer registration", () => {
    const handler = vi.fn();
    const dispose = registerResendHandler("s5", handler);
    dispose();
    const again = registerResendHandler("s5", vi.fn());
    dispose();
    expect(canResend("s5")).toBe(true);
    again();
  });
});
