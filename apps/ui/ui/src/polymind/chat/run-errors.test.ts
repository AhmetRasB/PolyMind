import { describe, expect, it } from "vitest";
import { friendlyRunError } from "./run-errors.ts";

describe("friendlyRunError", () => {
  const raw =
    "Model error: rate limited: all 0 attempt(s) failed. Skipped 2 model(s) (no usable key (missing, disabled or cooling down): 2). Keys are cooling down.";
  it("explains a missing key instead of 'rate limited'", () => {
    const text = friendlyRunError(raw);
    expect(text).not.toMatch(/rate limited/i);
    expect(text).toContain("Accounts & models");
  });
  it("names the model when known", () => {
    expect(friendlyRunError(raw, "grok")).toContain("grok");
  });
  it("maps real rate limits", () => {
    expect(friendlyRunError("Model error: all 2 attempt(s) failed: 429 rate limit exceeded")).toMatch(/rate limiting/);
  });
  it("leaves unknown errors untouched", () => {
    expect(friendlyRunError("disk full")).toBe("disk full");
  });
});
