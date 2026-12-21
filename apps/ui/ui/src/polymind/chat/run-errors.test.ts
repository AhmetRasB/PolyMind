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
  it("explains a routing failure without jargon", () => {
    const text = friendlyRunError(
      "Model error: model not found: none of the requested models passed the routing filters (only/ignore/free-only/capabilities)",
    );
    expect(text).not.toMatch(/routing filters|only\/ignore/);
    expect(text).toMatch(/images/);
  });
  it("explains a missing local model", () => {
    const text = friendlyRunError(
      'model not found: no usable model matches tags ["local"] + tool support. Enable a provider and add a key (or start a local runtime) in Settings.',
    );
    expect(text).not.toContain('["local"]');
    expect(text).toMatch(/local/i);
  });
  it("leaves unknown errors untouched", () => {
    expect(friendlyRunError("disk full")).toBe("disk full");
  });
});
