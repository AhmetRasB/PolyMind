import { describe, expect, it } from "vitest";
import { allowListText, allowsEveryone, isOfflineError, modelPresetKey, parseAllowList, secretFields, stateKey, stateTone, testLine } from "./logic.ts";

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
