import { describe, expect, it } from "vitest";
import { cleanFreeTierNote, coolingUntil, modelPickable, movedKeyOrder, needsKey, providerStatus, sameRouting, sanitizeDescription, testFailureText } from "./logic.ts";

const base = { enabled: true, health: "unknown", auth: "api_key" as const, keys: [] };

describe("sanitizeDescription", () => {
  it("drops sentences that talk about money and keeps the rest", () => {
    expect(sanitizeDescription("Very fast inference. $5 credit for 30 days, verified payment method required.")).toBe("Very fast inference.");
    expect(sanitizeDescription("Models via Grok. Plus from $8.")).toBe("Models via Grok.");
    expect(sanitizeDescription("Needs >= $5 balance")).toBeNull();
    expect(sanitizeDescription("Free hosted models. Paid models need credits.")).toBe("Free hosted models.");
    expect(sanitizeDescription("OBSERVED: a fresh key got HTTP 402 until a card was added")).toBeNull();
  });
  it("leaves clean text alone and handles empty input", () => {
    expect(sanitizeDescription("Fast open models, no signup.")).toBe("Fast open models, no signup.");
    expect(sanitizeDescription(null)).toBeNull();
    expect(sanitizeDescription("")).toBeNull();
  });
});

describe("cleanFreeTierNote", () => {
  it("removes a duplicated prefix", () => {
    expect(cleanFreeTierNote("Free tier: Free tier: 30 requests per minute.")).toBe("30 requests per minute.");
    expect(cleanFreeTierNote(null)).toBeNull();
  });
});

describe("providerStatus", () => {
  it("takes the CLI status from the detection, not from the health field", () => {
    const cli = { ...base, auth: "cli_login" as const, health: "ok" };
    expect(providerStatus(cli, { installed: true, loggedIn: false })).toBe("needs_sign_in");
    expect(providerStatus(cli, { installed: true, loggedIn: true })).toBe("signed_in");
    expect(providerStatus(cli, { installed: false, loggedIn: null })).toBe("not_installed");
    expect(providerStatus(cli, undefined)).toBe("sign_in_unknown");
    expect(providerStatus(cli, { installed: true, loggedIn: null })).toBe("sign_in_unknown");
  });
  it("maps API key providers", () => {
    expect(providerStatus({ ...base, health: "ok" }, undefined)).toBe("working");
    expect(providerStatus({ ...base, health: "auth_error" }, undefined)).toBe("rejected");
    expect(providerStatus(base, undefined)).toBe("no_key");
    expect(providerStatus({ ...base, enabled: false, health: "ok" }, undefined)).toBe("off");
    expect(providerStatus({ ...base, auth: "none" }, undefined)).toBe("ready");
    const k = { cooldownUntil: 2000, enabled: true };
    expect(providerStatus({ ...base, keys: [k] }, undefined, 1000)).toBe("cooling");
  });
});

describe("misc", () => {
  it("never shows a bare question mark as a test failure", () => {
    expect(testFailureText("?", "fallback")).toBe("fallback");
    expect(testFailureText(null, "fallback")).toBe("fallback");
    expect(testFailureText("HTTP 401", "fallback")).toBe("HTTP 401");
  });
  it("detects unsaved routing changes", () => {
    const a = { sort: "free_first", order: [], only: [], ignore: [], allowFallbacks: true, requireCapabilities: true, maxPriceInput: null, maxPriceOutput: null, freeOnly: false };
    expect(sameRouting(a, { ...a })).toBe(true);
    expect(sameRouting(a, { ...a, only: ["groq"] })).toBe(false);
    expect(sameRouting(a, { ...a, maxPriceInput: 1 })).toBe(false);
  });
  it("knows which providers need a key", () => {
    expect(needsKey({ auth: "api_key" })).toBe(true);
    expect(needsKey({ auth: "none" })).toBe(false);
    expect(needsKey({ auth: "cli_login" })).toBe(false);
  });
});

describe("modelPickable and wording", () => {
  const clis = [
    { provider: "claude-cli", installed: true, loggedIn: false },
    { provider: "codex-cli", installed: false, loggedIn: null },
    { provider: "gemini-cli", installed: true, loggedIn: true },
  ];
  it("hides models of CLIs that are missing or signed out", () => {
    const m = (provider: string) => ({ usable: true, provider, kind: "subscription" });
    expect(modelPickable(m("claude-cli"), clis)).toBe(false);
    expect(modelPickable(m("codex-cli"), clis)).toBe(false);
    expect(modelPickable(m("gemini-cli"), clis)).toBe(true);
    expect(modelPickable({ usable: true, provider: "groq", kind: "free" }, clis)).toBe(true);
    expect(modelPickable({ usable: false, provider: "groq", kind: "free" }, clis)).toBe(false);
  });
  it("rewords paid notes and fixes sentence ends", () => {
    expect(sanitizeDescription("xAI Grok models. Paid API key; free credits may be offered.")).toBe("xAI Grok models. API key.");
    expect(sanitizeDescription("Decentralised GPU inference. Prepaid balance; there is no free tier.")).toBe("Decentralised GPU inference. There is no free tier.");
    expect(sanitizeDescription("Open-model inference. Pay per use.")).toBe("Open-model inference.");
  });
});

describe("key pool", () => {
  it("ignores disabled keys when deciding that a provider is cooling down", () => {
    const keys = [
      { cooldownUntil: 5000, enabled: false },
      { cooldownUntil: null, enabled: true },
    ];
    expect(coolingUntil({ ...base, keys }, 1000)).toBeNull();
    expect(providerStatus({ ...base, keys, health: "ok" }, undefined, 1000)).toBe("working");
    const all = [
      { cooldownUntil: 5000, enabled: true },
      { cooldownUntil: 3000, enabled: true },
      { cooldownUntil: 9000, enabled: false },
    ];
    expect(coolingUntil({ ...base, keys: all }, 1000)).toBe(3000);
    expect(coolingUntil({ ...base, keys: all }, 6000)).toBeNull();
    expect(coolingUntil({ ...base, keys: [{ cooldownUntil: 5000, enabled: false }] }, 1000)).toBeNull();
  });
  it("moves stored keys around an environment key that sorts first", () => {
    const keys = [
      { label: "env", fromEnv: true },
      { label: "a", fromEnv: false },
      { label: "b", fromEnv: false },
    ];
    expect(movedKeyOrder(keys, "b", -1)).toEqual(["b", "a"]);
    expect(movedKeyOrder(keys, "a", 1)).toEqual(["b", "a"]);
    expect(movedKeyOrder(keys, "a", -1)).toBeNull();
    expect(movedKeyOrder(keys, "b", 1)).toBeNull();
    expect(movedKeyOrder(keys, "env", 1)).toBeNull();
    expect(movedKeyOrder(keys, "missing", 1)).toBeNull();
  });
});
