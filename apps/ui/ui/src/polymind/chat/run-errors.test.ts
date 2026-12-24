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
  it("explains a model whose provider is off or whose app is missing", () => {
    const text = friendlyRunError(
      "Model error: model not found: all 0 attempt(s) failed. Skipped 1 model(s) (the provider is switched off: 1). That provider is switched off or its app is not installed; turn it on in Settings or pick another model.",
    );
    expect(text).toMatch(/^The provider of this model is switched off/);
    expect(text).not.toContain("attempt");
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
  it("names the routing filter that blocks every model", () => {
    const text = friendlyRunError(
      "Model error: model not found: none of the requested models passed the routing filters (only/ignore/free-only/capabilities). Blocking routing filter: only, free-only.",
    );
    expect(text).toMatch(/Routing/);
    expect(text).toContain("only these providers, free models only");
    expect(text).not.toMatch(/images/);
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
  it("says a 402 model is not free on the account, not rate limited", () => {
    const raw = "Model error: quota exhausted: all 1 attempt(s) failed: a/x: quota exhausted: HTTP 402: Payment Required";
    const text = friendlyRunError(raw);
    expect(text).toBe("This model is not free on your account. Pick another model, or switch back to Auto (free first).");
    expect(text).not.toMatch(/rate limit/i);
    expect(friendlyRunError(raw, "x")).toMatch(/^x is not free on your account/);
    expect(friendlyRunError("anything", undefined, "payment_required")).toMatch(/not free on your account/);
  });
  it("says how long a rate-limited model is busy when the router knows", () => {
    expect(
      friendlyRunError(
        "Model error: rate limited: all 0 attempt(s) failed. Skipped 2 model(s) (cooling down: 2). Keys are cooling down after earlier rate limits; the first one is usable again in about 45 seconds.",
      ),
    ).toBe("Busy: the provider is rate limiting this model. Usable again in about 45 s, or pick another model.");
    expect(
      friendlyRunError("Model error: rate limited: all 0 attempt(s) failed. Skipped 1 model(s) (cooling down: 1). Keys are cooling down after earlier rate limits; the first one is usable again in about 12 minutes."),
    ).toMatch(/about 12 min,/);
    expect(friendlyRunError("Model error: all 1 attempt(s) failed: 429 rate limit exceeded")).toMatch(/Try again in a moment/);
  });
  it("keeps the server's own busy sentence, which names the provider and the wait", () => {
    const en = "Busy: Groq limit reached. Usable again in about 11 s, or pick another model.";
    const tr = "Meşgul: Groq sınırına ulaşıldı. Yaklaşık 11 sn sonra yeniden kullanılabilir ya da başka bir model seçin.";
    for (const text of [en, tr]) {
      expect(friendlyRunError(text, undefined, "rate_limit")).toBe(text);
      expect(friendlyRunError(text)).toBe(text);
    }
  });
  it("reads the wait a provider names in its own text", () => {
    expect(friendlyRunError("Model error: rate limited: HTTP 429: Please try again in 10.86s.")).toMatch(/again in about 11 s,/);
    expect(friendlyRunError("Please try again in 20 seconds", undefined, "rate_limit")).toMatch(/again in about 20 s,/);
  });
  it("says busy when the last model was rate limited after a 402 of another", () => {
    const raw = "rate limited: all 2 attempt(s) failed: a/x: quota exhausted: HTTP 402: x; b/y: rate limited: HTTP 429: x";
    for (const text of [friendlyRunError(raw, undefined, "rate_limit"), friendlyRunError(`Model error: ${raw}`)]) {
      expect(text).toMatch(/rate limiting this model/);
      expect(text).not.toMatch(/not free/);
    }
  });
  it("uses the server's rate_limit kind for a bare quota text", () => {
    expect(friendlyRunError("quota exhausted: daily limit", undefined, "rate_limit")).toMatch(/rate limiting this model/);
    expect(friendlyRunError("quota exhausted: daily limit")).toBe("quota exhausted: daily limit");
  });
  it("leaves unknown errors untouched", () => {
    expect(friendlyRunError("disk full")).toBe("disk full");
  });
});

describe("Auto opt-in hint (S1-61)", () => {
  const sub =
    'model not found: no usable model matches tags ["chat"]. Enable a provider and add a key (or start a local runtime) in Settings. Signed-in subscription apps are used by Auto only when you allow them under Routing, or pick one of their models.';
  const trial =
    'model not found: no usable model matches tags ["chat"]. Enable a provider and add a key (or start a local runtime) in Settings. Trial providers are used by Auto only when you allow them under Routing, or pick one of their models.';
  it("keeps the hint after the friendly sentence", () => {
    expect(friendlyRunError(sub)).toMatch(/allow them under Routing/);
    expect(friendlyRunError(trial)).toMatch(/Trial providers/);
    expect(friendlyRunError('model not found: no usable model matches tags ["chat"].')).not.toMatch(/Routing/);
  });
});

describe("a target that is gone", () => {
  it("names a deleted preset", () => {
    expect(friendlyRunError("Model error: model not found: preset 'fast-ones' not found")).toMatch(/fast-ones.*no longer exists/);
  });
  it("does not ask for a key when the provider itself is unknown", () => {
    const old = "Model error: auth: all 0 attempt(s) failed. Skipped 1 model(s) (unknown provider: 1). Add an API key for one of these providers in Settings.";
    const now = "model not found: all 0 attempt(s) failed. Skipped 1 model(s) (unknown provider: 1). That provider is not set up in Polymind; pick another model.";
    for (const raw of [old, now]) {
      expect(friendlyRunError(raw)).toMatch(/not set up in Polymind/);
      expect(friendlyRunError(raw)).not.toMatch(/No key/);
    }
  });
});
