import { describe, expect, it } from "vitest";
import { addedKeyLabel, decodeWizard, encodeWizard, isLandingPath, orderPicked, pickedForMore, wizardBack } from "./logic.ts";

describe("setup wizard helpers", () => {
  it("orders picks by the list and drops vanished providers", () => {
    expect(orderPicked(["groq", "gemini", "nvidia"], ["nvidia", "gone", "groq"])).toEqual(["groq", "nvidia"]);
  });
  it("does not walk working providers again", () => {
    expect(pickedForMore(["groq", "gemini", "nvidia"], { groq: { state: "ok" }, gemini: { state: "failed" } })).toEqual(["gemini", "nvidia"]);
  });
  it("finds the one key a save added", () => {
    expect(addedKeyLabel(["a"], ["a", "b"])).toBe("b");
    expect(addedKeyLabel(["a"], ["a"])).toBeNull();
    expect(addedKeyLabel([], ["x", "y"])).toBeNull();
  });
});

describe("isLandingPath", () => {
  it("accepts home, chats and new sessions", () => {
    for (const p of ["", "/", "/chat", "/chat/", "/chat/abc", "/new", "/new/x"]) {
      expect(isLandingPath(p)).toBe(true);
    }
  });
  it("rejects every other page, including look-alikes", () => {
    for (const p of ["/settings", "/local-models", "/chats", "/newsletter", "/setup"]) {
      expect(isLandingPath(p)).toBe(false);
    }
  });
});

describe("wizard state on Back and reload (S2-150)", () => {
  it("a reload gives back the same step, provider and finished outcomes", () => {
    const raw = encodeWizard({
      step: "key",
      picked: ["groq", "gemini", "nvidia"],
      index: 1,
      outcomes: { groq: { state: "ok", latencyMs: 412.6 }, nvidia: { state: "skipped" } },
    });
    expect(decodeWizard(raw)).toEqual({
      step: "key",
      picked: ["groq", "gemini", "nvidia"],
      index: 1,
      outcomes: { groq: { state: "ok", latencyMs: 413 }, nvidia: { state: "skipped" } },
    });
  });

  it("never saves a failed test text (it may carry a provider message)", () => {
    const raw = encodeWizard({ step: "key", picked: ["groq"], index: 0, outcomes: { groq: { state: "failed", error: "upstream said x" } as never } });
    expect(raw).not.toContain("upstream");
    expect(decodeWizard(raw)?.outcomes).toEqual({});
  });

  it("starts fresh on broken or odd saved data", () => {
    expect(decodeWizard(null)).toBeNull();
    expect(decodeWizard("{")).toBeNull();
    expect(decodeWizard('{"step":"elsewhere"}')).toBeNull();
    expect(decodeWizard('{"step":"key","picked":[]}')?.step).toBe("pick");
    const odd = decodeWizard('{"step":"key","picked":["groq","groq",5,"<b>"],"index":9,"outcomes":{"<b>":{"state":"ok"}}}');
    expect(odd).toEqual({ step: "key", picked: ["groq"], index: 0, outcomes: {} });
  });

  it("Back walks to the previous provider, then to the list, then to the welcome card", () => {
    expect(wizardBack("key", 2)).toEqual({ step: "key", index: 1 });
    expect(wizardBack("key", 0)).toEqual({ step: "pick", index: 0 });
    expect(wizardBack("pick", 0)).toEqual({ step: "welcome", index: 0 });
    expect(wizardBack("done", 3)).toEqual({ step: "pick", index: 0 });
  });
});
