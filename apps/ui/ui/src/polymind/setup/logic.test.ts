import { describe, expect, it } from "vitest";
import { addedKeyLabel, orderPicked, pickedForMore } from "./logic.ts";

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
