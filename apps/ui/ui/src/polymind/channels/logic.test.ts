import { describe, expect, it } from "vitest";
import { allowListText, allowsEveryone, channelErrorKey, channelFormChanged, isOfflineError, modelPresetKey, parseAllowList, revealSecretPanel, saveWarnings, secretFields, stateKey, stateTone, subscriptionModelPublic, testLine } from "./logic.ts";

describe("parseAllowList", () => {
  it("splits lines, commas and semicolons, trims, and drops duplicates ignoring case and a leading @", () => {
    expect(parseAllowList("@Alice\nalice, 42 ;  \n\n bob")).toEqual(["@Alice", "42", "bob"]);
  });
  it("keeps the wildcard", () => {
    expect(parseAllowList("*")).toEqual(["*"]);
  });
  it("round-trips through allowListText", () => {
    expect(parseAllowList(allowListText(["a", "b"]))).toEqual(["a", "b"]);
  });
});

describe("state helpers", () => {
  it("shows a running webhook as ready", () => {
    expect(stateKey({ kind: "webhook", state: "running" })).toBe("webhookReady");
    expect(stateKey({ kind: "telegram", state: "running" })).toBe("running");
    expect(stateKey({ kind: "webhook", state: "disabled" })).toBe("disabled");
  });
  it("maps states to tones", () => {
    expect(stateTone("running")).toBe("ok");
    expect(stateTone("error")).toBe("danger");
    expect(stateTone("detached")).toBe("muted");
  });
});

describe("secretFields", () => {
  it("asks for the right secrets per kind", () => {
    expect(secretFields("slack")).toEqual({ token: true, appToken: true, tokenIsHookSecret: false });
    expect(secretFields("webhook")).toEqual({ token: false, appToken: false, tokenIsHookSecret: true });
    expect(secretFields("telegram").appToken).toBe(false);
  });
});

describe("testLine", () => {
  const base = { ok: true, detail: "", identity: null, simulated: false };
  it("shows the reason when a simulated check fails", () => {
    expect(testLine({ ...base, ok: false, simulated: true, detail: "No token is stored for this channel." })).toEqual({
      key: "testFail",
      params: { detail: "No token is stored for this channel." },
    });
  });
  it("keeps the simulated note for a passing simulation", () => {
    expect(testLine({ ...base, simulated: true, detail: "Simulated check" })).toEqual({ key: "testSimulated" });
  });
  it("names the bot identity of a real passing test", () => {
    expect(testLine({ ...base, identity: "@my_bot" })).toEqual({ key: "testOkAs", params: { who: "@my_bot" } });
    expect(testLine(base)).toEqual({ key: "testOk" });
  });
  it("never ends a failure with an empty colon", () => {
    expect(testLine({ ...base, ok: false, detail: "  " })).toEqual({ key: "testFailBare" });
  });
});

describe("modelPresetKey", () => {
  it("names the presets and leaves real models alone", () => {
    expect(modelPresetKey("polymind/free")).toBe("fModelFree");
    expect(modelPresetKey("polymind/auto")).toBe("fModelAny");
    expect(modelPresetKey("openai/gpt-x")).toBeNull();
    expect(modelPresetKey(null)).toBeNull();
  });
});

describe("allowsEveryone", () => {
  it("spots the wildcard alone or among ids", () => {
    expect(allowsEveryone(["*"])).toBe(true);
    expect(allowsEveryone(["42", " * "])).toBe(true);
    expect(allowsEveryone(["42", "a*b"])).toBe(false);
    expect(allowsEveryone([])).toBe(false);
  });
});

describe("isOfflineError", () => {
  it("recognises the client's English offline errors only", () => {
    expect(isOfflineError("gateway not connected")).toBe(true);
    expect(isOfflineError("not connected")).toBe(true);
    expect(isOfflineError("Slack is not connected to the workspace")).toBe(false);
  });
});

describe("channel save warnings and codes (S2-151, S2-172)", () => {
  const models = [
    { ref: "claude-cli/sonnet", kind: "subscription" },
    { ref: "groq/llama", kind: "free" },
  ];
  it("warns before saving a subscription model on a bot anyone can reach", () => {
    expect(subscriptionModelPublic("claude-cli/sonnet", [], models)).toBe(true);
    expect(subscriptionModelPublic("claude-cli/sonnet", ["*"], models)).toBe(true);
    expect(subscriptionModelPublic("claude-cli/sonnet", ["alice"], models)).toBe(false);
    expect(subscriptionModelPublic("groq/llama", [], models)).toBe(false);
    expect(subscriptionModelPublic("", [], models)).toBe(false);
    expect(subscriptionModelPublic("unknown/x", [], models)).toBe(false);
  });
  it("reads the server's warnings", () => {
    expect(saveWarnings({ warnings: ["subscription_model_public", 3] })).toEqual(["subscription_model_public"]);
    expect(saveWarnings({})).toEqual([]);
    expect(saveWarnings(null)).toEqual([]);
  });
  it("maps the refusal codes of channels.save", () => {
    expect(channelErrorKey("unknown_model")).toBe("errUnknownModel");
    expect(channelErrorKey("private_network_url")).toBe("errPrivateUrl");
    expect(channelErrorKey("other")).toBeNull();
    expect(channelErrorKey(null)).toBeNull();
  });
});

describe("revealSecretPanel (S2-119)", () => {
  const spy = () => {
    const calls: string[] = [];
    return { calls, el: { focus: () => calls.push("focus"), scrollIntoView: () => calls.push("scroll") } };
  };
  it("scrolls the panel into view and focuses Copy", () => {
    const panel = spy();
    const copy = spy();
    expect(revealSecretPanel(panel.el, copy.el)).toBe(copy.el);
    expect(panel.calls).toEqual(["scroll"]);
    expect(copy.calls).toEqual(["focus"]);
  });
  it("focuses the panel when there is no Copy button", () => {
    const panel = spy();
    expect(revealSecretPanel(panel.el, undefined)).toBe(panel.el);
    expect(panel.calls).toEqual(["scroll", "focus"]);
  });
});

describe("channelFormChanged (S2-21)", () => {
  const base = { name: "Team", token: "", appToken: "", agent: "", model: "", allow: "a", mention: true, enabled: true, defaultTo: "", url: "", rotate: false };
  it("is false for an untouched form and for whitespace-only edits", () => {
    expect(channelFormChanged(base, { ...base })).toBe(false);
    expect(channelFormChanged(base, { ...base, name: " Team " })).toBe(false);
  });
  it("is true when a text, choice or switch changed, or a secret was typed", () => {
    expect(channelFormChanged(base, { ...base, name: "Other" })).toBe(true);
    expect(channelFormChanged(base, { ...base, token: "x" })).toBe(true);
    expect(channelFormChanged(base, { ...base, mention: false })).toBe(true);
    expect(channelFormChanged(base, { ...base, rotate: true })).toBe(true);
  });
});
