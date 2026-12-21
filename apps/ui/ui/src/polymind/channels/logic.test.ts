import { describe, expect, it } from "vitest";
import { allowListText, parseAllowList, secretFields, stateKey, stateTone } from "./logic.ts";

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
