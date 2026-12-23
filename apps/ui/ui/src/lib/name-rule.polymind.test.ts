// S2-18: the shared name rule.
import { describe, expect, it } from "vitest";
import { nameProblem } from "./name-rule.ts";

describe("nameProblem", () => {
  it("accepts Unicode letters and emoji joiners", () => {
    expect(nameProblem("kişisel", 64)).toBeNull();
    expect(nameProblem("  Çalışma masası  ", 64)).toBeNull();
    expect(nameProblem("👩\u200d💻 laptop", 64)).toBeNull();
  });

  it("refuses bidi, zero-width and control characters", () => {
    expect(nameProblem("\u202Eenohp", 64)).toBe("invalid");
    expect(nameProblem("ph\u200Bone", 64)).toBe("invalid");
    expect(nameProblem("a\u2066b", 64)).toBe("invalid");
    expect(nameProblem("a\nb", 64)).toBe("invalid");
    expect(nameProblem("a\ufeffb", 64)).toBe("invalid");
  });

  it("refuses names that cannot be seen or look like another name", () => {
    const hidden = ["\u2060", "\u200c", "\u200d", "\u3164", "\u2800", "\ufe0f", "\u00ad", "\u{e0041}"];
    for (const char of hidden) {
      expect(nameProblem(char, 64)).toBe("invalid");
    }
    for (const char of ["\u2060", "\u200c", "\u200d", "\u3164", "\u2028", "\ufe0f ", "\u{e0041}"]) {
      expect(nameProblem(`iPhone${char}15`, 64)).toBe("invalid");
    }
    // a joiner next to an emoji but not inside one
    expect(nameProblem("👩\u200d", 64)).toBe("invalid");
    expect(nameProblem("👩\u200dx", 64)).toBe("invalid");
  });

  it("accepts joined emoji, flags, keycaps and Persian spelling", () => {
    expect(nameProblem("👩🏽\u200d💻", 64)).toBeNull();
    expect(nameProblem("👨\u200d👩\u200d👧\u200d👦 ev", 64)).toBeNull();
    expect(nameProblem("❤\ufe0f\u200d🔥", 64)).toBeNull();
    expect(nameProblem("🧔🏽\u200d♂\ufe0f", 64)).toBeNull();
    expect(nameProblem("1\ufe0f\u20e3 iPhone", 64)).toBeNull();
    expect(nameProblem("🇹🇷 iPhone", 64)).toBeNull();
    expect(nameProblem("می\u200cخواهم", 64)).toBeNull();
    expect(nameProblem("1", 64)).toBeNull();
  });

  it("counts characters, not UTF-16 units, and refuses blanks", () => {
    expect(nameProblem("😀".repeat(4), 4)).toBeNull();
    expect(nameProblem("ş".repeat(5), 4)).toBe("long");
    expect(nameProblem("   ", 4)).toBe("empty");
  });
});
