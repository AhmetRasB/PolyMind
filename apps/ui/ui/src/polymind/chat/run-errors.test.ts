import { describe, expect, it } from "vitest";
import { friendlyRunError } from "./run-errors.ts";

describe("friendlyRunError", () => {
  const raw =
    "Model error: auth: all 0 attempt(s) failed. Skipped 2 model(s) (no usable key (missing or disabled): 2). Add an API key for one of these providers in Settings.";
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
  it("does not blame a missing key when real calls failed", () => {
    const text = friendlyRunError(
      "Model error: provider error: all 2 attempt(s) failed: openai/gpt: 500 internal error; groq/llama: 503 unavailable. Skipped 3 model(s) (no usable key (missing or disabled): 3)",
    );
    expect(text).not.toContain("Accounts & models");
    expect(text).toContain("500 internal error");
  });
  it("reports an auth failure of a real call even when other models had no key", () => {
    expect(
      friendlyRunError("Model error: auth: all 1 attempt(s) failed: openai/gpt: 401 Unauthorized. Skipped 1 model(s) (no usable key (missing or disabled): 1)"),
    ).toMatch(/rejected the key/);
  });
  it("does not read 401 or 429 inside longer numbers", () => {
    const raw = "Model error: context length exceeded: 140123 tokens > 4290000";
    expect(friendlyRunError(raw)).toBe(raw);
  });
  it("maps an all-skipped cooldown to a rate limit", () => {
    expect(friendlyRunError("Model error: rate limited: all 0 attempt(s) failed. Skipped 2 model(s) (cooling down: 2)")).toMatch(
      /rate limiting/,
    );
  });
  it("says 'wait' when some keys are cooling down and other models have no key", () => {
    const text = friendlyRunError(
      "Model error: rate limited: all 0 attempt(s) failed. Skipped 3 model(s) (no usable key (missing or disabled): 1, cooling down: 2). Keys are cooling down after earlier rate limits; retry in 30s.",
    );
    expect(text).toMatch(/rate limiting/);
    expect(text).not.toContain("No key");
  });
  it("explains a route where no provider had credentials", () => {
    expect(friendlyRunError("Model error: auth: no model could be tried (no provider had usable credentials)")).toContain(
      "Accounts & models",
    );
  });
  it("leaves unknown errors untouched", () => {
    expect(friendlyRunError("disk full")).toBe("disk full");
  });
});
