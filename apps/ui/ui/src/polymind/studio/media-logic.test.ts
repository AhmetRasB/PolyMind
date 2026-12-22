import { describe, expect, it } from "vitest";
import { clampDuration, effectiveOption, runnablePicks } from "./media-logic.ts";

const models = [
  { id: "pollinations/sana", kind: "image", needsKey: false },
  { id: "fal/flux", kind: "image", needsKey: true },
  { id: "edge/tts", kind: "speech", needsKey: false },
];

describe("runnablePicks", () => {
  it("drops models that need a key, are gone or belong to another kind", () => {
    expect(runnablePicks(["pollinations/sana", "fal/flux", "gone/model", "edge/tts"], models, "image")).toEqual([
      "pollinations/sana",
    ]);
    expect(runnablePicks(["fal/flux"], models, "image")).toEqual([]);
    expect(runnablePicks(["edge/tts", "edge/tts"], models, "speech")).toEqual(["edge/tts"]);
  });
});

describe("effectiveOption", () => {
  it("keeps a choice the list still offers and falls back to the first option otherwise", () => {
    expect(effectiveOption("512x512", ["1024x1024", "512x512"])).toBe("512x512");
    expect(effectiveOption("768x768", ["1024x1024", "512x512"])).toBe("1024x1024");
    expect(effectiveOption(undefined, ["1024x1024"])).toBe("1024x1024");
    expect(effectiveOption("x", [])).toBeUndefined();
  });
});

describe("clampDuration", () => {
  it("sends whole seconds between 1 and 600", () => {
    expect(clampDuration(Number(""))).toBe(5);
    expect(clampDuration(Number.NaN)).toBe(5);
    expect(clampDuration(-3)).toBe(5);
    expect(clampDuration(0.4)).toBe(1);
    expect(clampDuration(12.6)).toBe(13);
    expect(clampDuration(100000)).toBe(600);
  });
});
