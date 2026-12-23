import { describe, expect, it } from "vitest";
import {
  aliasProblem,
  aliasesUsing,
  presetUsers,
  providerUsers,
  cleanFreeTierNote,
  coolingUntil,
  customEndpointProblem,
  foldSearch,
  isModelRef,
  keyUnreadable,
  keyFormProblem,
  modelLabels,
  modelPickable,
  movedKeyOrder,
  needsKey,
  nextCooldownEnd,
  notReadyReason,
  parseDecimal,
  presetProblem,
  delistedSummary,
  providerAllowance,
  providerExperimental,
  providerMediaOnly,
  providerStatus,
  sameRouting,
  sanitizeDescription,
  searchMatches,
  testFailureText,
  verifiedDate, AUTO_ANY_REF, AUTO_FREE_REF, defaultMenuValue, providerIdList, splitList, unknownProviderIds,
} from "./logic.ts";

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
  it("tells an expired login and an ineligible account from a plain sign-out", () => {
    const cli = { ...base, auth: "cli_login" as const, health: "auth_error" };
    expect(providerStatus(cli, { installed: true, loggedIn: false, problem: "sign_in_again" })).toBe("sign_in_again");
    expect(providerStatus(cli, { installed: true, loggedIn: false, problem: "not_eligible" })).toBe("not_eligible");
    expect(providerStatus(cli, { installed: true, loggedIn: false, problem: null })).toBe("needs_sign_in");
    // a check that did not finish: "couldn't check", whether or not the tool was found on PATH
    expect(providerStatus(cli, { installed: true, loggedIn: null, checkTimedOut: true })).toBe("check_timed_out");
    expect(providerStatus(cli, { installed: false, loggedIn: null, checkTimedOut: true })).toBe("check_timed_out");
    // a missing binary wins: it cannot be signed in to at all
    expect(providerStatus(cli, { installed: false, loggedIn: null, problem: "sign_in_again" })).toBe("not_installed");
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

describe("search folding", () => {
  it("matches across Turkish dotted / dotless i and accents", () => {
    expect(foldSearch("  İstanbul  Işık ")).toBe("istanbul isik");
    expect(searchMatches("Ücretsiz katmanlar", "ucretsiz")).toBe(true);
    expect(searchMatches("OpenAI GPT", "İ")).toBe(true);
    expect(searchMatches("Groq", "ollama")).toBe(false);
    expect(searchMatches("anything", "   ")).toBe(true);
  });
});

describe("nextCooldownEnd", () => {
  it("returns the earliest future cooldown of any key", () => {
    const now = 1_000;
    expect(nextCooldownEnd([], now)).toBeNull();
    expect(nextCooldownEnd([{ cooldownUntil: null }, { cooldownUntil: 500 }], now)).toBeNull();
    expect(nextCooldownEnd([{ cooldownUntil: 5_000 }, { cooldownUntil: 2_000 }, { cooldownUntil: 900 }], now)).toBe(2_000);
  });
  it("lets the status leave 'cooling' once the moment has passed", () => {
    const p = { ...base, health: "ok", keys: [{ cooldownUntil: 2_000, enabled: true }] };
    expect(providerStatus(p, undefined, 1_000)).toBe("cooling");
    expect(providerStatus(p, undefined, 2_001)).toBe("working");
  });
});

describe("keyFormProblem", () => {
  const ok = { value: "sk-abc", label: "", existingLabels: ["key-1", "work"] };
  it("accepts a plain key with or without a free name", () => {
    expect(keyFormProblem(ok)).toBeNull();
    expect(keyFormProblem({ ...ok, label: "my key_2.b-c" })).toBeNull();
    expect(keyFormProblem({ ...ok, label: "kişisel" })).toBeNull();
    expect(keyFormProblem({ ...ok, label: "ş".repeat(40) })).toBeNull();
    expect(keyFormProblem({ ...ok, value: "x".repeat(4096) })).toBeNull();
  });
  it("refuses what the server refuses, in the reader's language", () => {
    expect(keyFormProblem({ ...ok, value: "sk abc" })).toBe("keyValueBad");
    expect(keyFormProblem({ ...ok, value: "sk-\nabc" })).toBe("keyValueBad");
    expect(keyFormProblem({ ...ok, value: "x".repeat(4097) })).toBe("keyValueBad");
    expect(keyFormProblem({ ...ok, label: "env" })).toBe("keyLabelBad");
    expect(keyFormProblem({ ...ok, label: "ENV" })).toBe("keyLabelBad");
    expect(keyFormProblem({ ...ok, label: "wo\u200brk" })).toBe("keyLabelBad");
    expect(keyFormProblem({ ...ok, label: "\u202ekrow" })).toBe("keyLabelBad");
    expect(keyFormProblem({ ...ok, label: "x".repeat(41) })).toBe("keyLabelBad");
  });
  it("never silently replaces a key with the same name", () => {
    expect(keyFormProblem({ ...ok, label: " work " })).toBe("keyLabelTaken");
  });
});

describe("customEndpointProblem", () => {
  const ok = { id: "my-server", baseUrl: "http://localhost:8000/v1", existingIds: ["groq", "Office"] };
  it("accepts a fresh id and an http(s) URL", () => {
    expect(customEndpointProblem(ok)).toBeNull();
    expect(customEndpointProblem({ ...ok, baseUrl: "https://gw.example.com/v1/" })).toBeNull();
  });
  it("refuses bad ids, taken ids (case-insensitive) and bad URLs", () => {
    expect(customEndpointProblem({ ...ok, id: "" })).toBe("customIdBad");
    expect(customEndpointProblem({ ...ok, id: "sunucu-ş" })).toBe("customIdBad");
    expect(customEndpointProblem({ ...ok, id: "a/b" })).toBe("customIdBad");
    expect(customEndpointProblem({ ...ok, id: "GROQ" })).toBe("customIdTaken");
    expect(customEndpointProblem({ ...ok, id: "office" })).toBe("customIdTaken");
    expect(customEndpointProblem({ ...ok, baseUrl: "localhost:8000" })).toBe("customUrlBad");
    expect(customEndpointProblem({ ...ok, baseUrl: "ftp://host/v1" })).toBe("customUrlBad");
    expect(customEndpointProblem({ ...ok, baseUrl: "" })).toBe("customUrlBad");
  });
});

describe("aliasProblem", () => {
  const m = (handle: string, target = "groq/llama", fallbacks: string[] = []) => ({ handle, kind: "model" as const, target, fallbacks });
  it("accepts a valid list", () => {
    expect(isModelRef("openrouter/meta/llama:free")).toBe(true);
    expect(aliasProblem([m("fast"), { handle: "@smart", kind: "auto", target: "", fallbacks: [] }, { handle: "team", kind: "preset", target: "preset/team", fallbacks: [] }])).toBeNull();
  });
  it("finds empty, bad and duplicate handles the way the server compares them", () => {
    expect(aliasProblem([m("  ")])).toEqual({ key: "aliasHandleEmpty" });
    expect(aliasProblem([m("hızlı")])).toEqual({ key: "aliasHandleBad", handle: "hızlı" });
    expect(aliasProblem([m("Fast"), m("@fast")])).toEqual({ key: "aliasHandleTaken", handle: "fast" });
  });
  it("finds a bad target, a bad fallback (the server would drop it silently) and a missing preset", () => {
    expect(aliasProblem([m("a", "llama")])).toEqual({ key: "aliasTargetBad", handle: "a", ref: "llama" });
    expect(aliasProblem([m("a", "groq/x", ["groq/y", "oops"])])).toEqual({ key: "aliasFallbackBad", handle: "a", ref: "oops" });
    expect(aliasProblem([{ handle: "p", kind: "preset", target: "preset/", fallbacks: [] }])).toEqual({ key: "aliasPresetMissing", handle: "p" });
  });
});

describe("presetProblem", () => {
  const ok = { isNew: true, slug: "team", models: ["groq/llama"], temperature: "", maxTokens: "", existingSlugs: ["daily"] };
  it("accepts a valid preset and decimal commas", () => {
    expect(presetProblem(ok)).toBeNull();
    expect(presetProblem({ ...ok, temperature: "0,7", maxTokens: "2048" })).toBeNull();
    expect(parseDecimal("0,7")).toBe(0.7);
    expect(parseDecimal(" ")).toBeNull();
    expect(Number.isNaN(parseDecimal("1e3") as number)).toBe(true);
  });
  it("refuses a new preset that would replace a saved one, but not an edit of it", () => {
    expect(presetProblem({ ...ok, slug: "daily" })).toEqual({ key: "presetSlugTaken" });
    expect(presetProblem({ ...ok, isNew: false, slug: "daily" })).toBeNull();
  });
  it("names the problem instead of dropping the value", () => {
    expect(presetProblem({ ...ok, slug: "takım" })).toEqual({ key: "presetSlugBad" });
    expect(presetProblem({ ...ok, models: [] })).toEqual({ key: "presetModelsMissing" });
    expect(presetProblem({ ...ok, models: ["groq/llama", "llama"] })).toEqual({ key: "presetModelBad", ref: "llama" });
    expect(presetProblem({ ...ok, temperature: "warm" })).toEqual({ key: "presetTemperatureBad" });
    expect(presetProblem({ ...ok, temperature: "-1" })).toEqual({ key: "presetTemperatureBad" });
    expect(presetProblem({ ...ok, temperature: "2.5" })).toEqual({ key: "presetTemperatureBad" });
    expect(presetProblem({ ...ok, maxTokens: "1.5" })).toEqual({ key: "presetMaxTokensBad" });
    expect(presetProblem({ ...ok, maxTokens: "0" })).toEqual({ key: "presetMaxTokensBad" });
  });
});

describe("notReadyReason", () => {
  const clis = [
    { provider: "claude-cli", installed: true, loggedIn: false },
    { provider: "gemini-cli", installed: true, loggedIn: true },
  ];
  it("explains why a model cannot be picked", () => {
    const base = { usable: true, provider: "groq", kind: "free", providerEnabled: true };
    expect(notReadyReason(base, clis)).toBeNull();
    // retired by the provider (404 / 410): never offered, whatever the provider state
    expect(modelPickable({ ...base, unavailable: true }, clis)).toBe(false);
    expect(notReadyReason({ ...base, unavailable: true }, clis)).toBe("modelGone");
    // switched off, key still saved: not "not set up"
    expect(notReadyReason({ ...base, usable: false, providerEnabled: false }, clis)).toBe("providerOff");
    expect(notReadyReason({ ...base, usable: false }, clis)).toBe("needsSetup");
    // a signed-out CLI
    expect(notReadyReason({ usable: true, provider: "claude-cli", kind: "subscription", providerEnabled: true }, clis)).toBe("cliNotReady");
    expect(notReadyReason({ usable: true, provider: "gemini-cli", kind: "subscription", providerEnabled: true }, clis)).toBeNull();
  });
});

describe("catalog honesty labels (S1-03, S1-08, S1-12, S1-26)", () => {
  const models = [
    { provider: "cerebras", tags: ["fast", "trial"] },
    { provider: "copilot-cli", tags: ["subscription", "experimental"] },
    { provider: "groq", tags: ["unverified"] },
  ];
  it("tells free, trial and paid providers apart, from the server or from the model labels", () => {
    expect(providerAllowance({ id: "groq", tier: "free" }, models)).toBe("free");
    expect(providerAllowance({ id: "cerebras", tier: "free" }, models)).toBe("trial");
    expect(providerAllowance({ id: "x", tier: "paid", allowance: "trial" }, null)).toBe("trial");
    expect(providerAllowance({ id: "x", tier: "trial" }, [])).toBe("trial");
    expect(providerAllowance({ id: "openai", tier: "paid" }, models)).toBe("paid");
    expect(providerAllowance({ id: "ollama", tier: "local" }, models)).toBeNull();
  });
  it("marks experimental bridges", () => {
    expect(providerExperimental({ id: "copilot-cli" }, models)).toBe(true);
    expect(providerExperimental({ id: "claude-cli" }, models)).toBe(false);
    expect(providerExperimental({ id: "x", experimental: true }, null)).toBe(true);
  });
  it("reads the model labels and the verified date", () => {
    expect(modelLabels({ tags: ["unverified", "fast", "best-effort", "trial", "experimental"] })).toEqual(["trial", "experimental", "best-effort", "unverified"]);
    expect(modelLabels({})).toEqual([]);
    expect(verifiedDate({ tags: ["verified:2026-12-20"] })).toBe("2026-12-20");
    expect(verifiedDate({ tags: ["verified:soon", "unverified"] })).toBeNull();
  });
  it("counts the Auto opt-ins as routing changes; a missing one is off", () => {
    const a = { sort: "free_first", order: [], only: [], ignore: [], allowFallbacks: true, requireCapabilities: true, maxPriceInput: null, maxPriceOutput: null, freeOnly: false };
    expect(sameRouting(a, { ...a, autoSubscriptions: false, autoTrial: false })).toBe(true);
    expect(sameRouting(a, { ...a, autoSubscriptions: true })).toBe(false);
    expect(sameRouting(a, { ...a, autoTrial: true })).toBe(false);
  });
});

describe("presetUsers (S2-95)", () => {
  it("finds the aliases and default models that still use a preset", () => {
    const aliases = [
      { handle: "fast", target: "preset/speedy", fallbacks: [] },
      { handle: "backup", target: "groq/llama", fallbacks: ["preset/speedy"] },
      { handle: "other", target: "preset/speedy-2", fallbacks: [] },
    ];
    const defaults = { model: { ref: "preset/speedy" }, planModel: null };
    expect(presetUsers("speedy", aliases, defaults)).toEqual({ aliases: ["@fast", "@backup"], defaultModel: true, planModel: false });
    expect(presetUsers("unused", aliases, defaults)).toEqual({ aliases: [], defaultModel: false, planModel: false });
    expect(presetUsers("speedy", null, null)).toEqual({ aliases: [], defaultModel: false, planModel: false });
  });
  it("finds what still uses a custom provider", () => {
    const aliases = [
      { handle: "mine", target: "qa-srv/m1", fallbacks: [] },
      { handle: "backup", target: "groq/llama", fallbacks: ["qa-srv/m2"] },
      { handle: "other", target: "qa-srv-2/m1", fallbacks: [] },
    ];
    const defaults = { model: { ref: "groq/llama" }, planModel: { ref: "qa-srv/m1" } };
    expect(providerUsers("qa-srv", aliases, defaults)).toEqual({ aliases: ["@mine", "@backup"], defaultModel: false, planModel: true });
    expect(providerUsers("qa-srv", null, null)).toEqual({ aliases: [], defaultModel: false, planModel: false });
  });
  it("names the alias rows that use a refused model or preset", () => {
    const list = [
      { handle: "dead", kind: "preset", target: "gone", fallbacks: [] },
      { handle: "dead2", kind: "preset", target: "preset/gone", fallbacks: [] },
      { handle: "yeni", kind: "model", target: "groq/llama", fallbacks: [] },
      { handle: "old", kind: "model", target: "groq/llama", fallbacks: ["x/y"] },
    ];
    expect(aliasesUsing(["preset/gone", "x/y"], list)).toEqual(["@dead", "@dead2", "@old"]);
    expect(aliasesUsing(undefined, list)).toEqual([]);
  });
});

describe("S1-60 provider facts with no listed models", () => {
  it("keeps the trial and experimental badges when the provider lists no models", () => {
    expect(providerAllowance({ id: "trial-only", tier: "free", allowance: "trial" }, [])).toBe("trial");
    expect(providerExperimental({ id: "bridge", experimental: true }, [])).toBe(true);
  });
  it("summarises delisted models newest first, with a hidden count", () => {
    expect(delistedSummary({})).toBeNull();
    expect(delistedSummary({ delisted: [] })).toBeNull();
    expect(delistedSummary({ delisted: [{ id: "old", since: 1 }, { id: "new", since: 9 }] })).toEqual({ names: ["new", "old"], more: 0 });
    const many = Array.from({ length: 7 }, (_, i) => ({ id: `m${i}`, since: i }));
    expect(delistedSummary({ delisted: many })).toEqual({ names: ["m6", "m5", "m4", "m3", "m2"], more: 2 });
  });
  it("reads the list under the name the server sends it (delistedModels with id, ref, since)", () => {
    const fromServer = { delistedModels: [{ id: "old-a", ref: "groq/old-a", since: 20 }, { id: "old-b", ref: "groq/old-b", since: 10 }] };
    expect(delistedSummary(fromServer)).toEqual({ names: ["old-a", "old-b"], more: 0 });
    expect(delistedSummary({ delistedModels: [] })).toBeNull();
  });
});

describe("S1-30 a saved key the keychain cannot read", () => {
  const base = { enabled: true, auth: "api_key" as const, keys: [{ cooldownUntil: null, enabled: true }] };
  // pm-router KEY_UNREADABLE
  const detail = "key_unreadable: the saved key could not be read from the system keychain";
  it("says the key could not be read, not that a key is missing", () => {
    expect(providerStatus({ ...base, health: "no_key", lastError: detail }, undefined)).toBe("key_unreadable");
    expect(keyUnreadable({ ...base, health: "no_key", lastError: detail })).toBe(true);
  });
  it("keeps 'needs a key' when no key is saved or the error is something else", () => {
    expect(providerStatus({ ...base, keys: [], health: "no_key", lastError: detail }, undefined)).toBe("no_key");
    expect(providerStatus({ ...base, health: "no_key", lastError: "stored secret is missing" }, undefined)).toBe("no_key");
    expect(providerStatus({ ...base, health: "no_key", lastError: null }, undefined)).toBe("no_key");
    expect(keyUnreadable({ ...base, health: "auth_error", lastError: detail })).toBe(false);
  });
});

describe("S2-127 media-only providers", () => {
  it("marks the built-in Studio-only providers, from the server flag or the catalog ids", () => {
    for (const id of ["fal", "replicate", "runway", "elevenlabs"]) {
      expect(providerMediaOnly({ id, builtin: true })).toBe(true);
    }
    expect(providerMediaOnly({ id: "groq", builtin: true })).toBe(false);
    // a custom endpoint that happens to use the same id is not the catalog entry
    expect(providerMediaOnly({ id: "fal", builtin: false })).toBe(false);
    expect(providerMediaOnly({ id: "x", builtin: false, mediaOnly: true })).toBe(true);
    expect(providerMediaOnly({ id: "fal", builtin: true, mediaOnly: false })).toBe(false);
  });
});

describe("routing lists, default model and custom endpoints", () => {
  it("reads provider ids typed on a Turkish keyboard", () => {
    expect(providerIdList("GEMİNİ, Groq; gıthub groq")).toEqual(["gemini", "groq", "github"]);
  });
  it("keeps the case of model refs", () => {
    expect(splitList("together/Qwen/Qwen3-Coder, groq/x\ngroq/x")).toEqual(["together/Qwen/Qwen3-Coder", "groq/x"]);
  });
  it("names ids that are no provider, but not before the providers are loaded", () => {
    expect(unknownProviderIds(["groq", "nope"], [{ id: "Groq" }])).toEqual(["nope"]);
    expect(unknownProviderIds(["nope"], null)).toEqual([]);
  });
  it("saves and shows Auto as the free-only Auto", () => {
    expect(AUTO_FREE_REF).toBe("polymind/free");
    expect(defaultMenuValue(null)).toBe(AUTO_FREE_REF);
    expect(defaultMenuValue({ ref: "polymind/auto", target: { kind: "auto", tags: ["free"] } })).toBe(AUTO_FREE_REF);
    expect(defaultMenuValue({ ref: "polymind/auto", target: { kind: "auto", tags: [] } })).toBe(AUTO_ANY_REF);
    expect(defaultMenuValue({ ref: "groq/x" })).toBe("groq/x");
  });
  it("refuses reserved ids and an address with a login in it", () => {
    const form = (id: string, baseUrl = "https://example.com/v1") => customEndpointProblem({ id, baseUrl, existingIds: [] });
    for (const id of ["polymind", "Preset", "auto", ".", ".."]) {
      expect(form(id)).toBe("customIdReserved");
    }
    expect(form("mine", "https://user:pw@example.com/v1")).toBe("customUrlLogin");
    expect(form("mine")).toBeNull();
  });
});
