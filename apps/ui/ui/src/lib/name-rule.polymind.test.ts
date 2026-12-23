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

  it("counts characters, not UTF-16 units, and refuses blanks", () => {
    expect(nameProblem("😀".repeat(4), 4)).toBeNull();
    expect(nameProblem("ş".repeat(5), 4)).toBe("long");
    expect(nameProblem("   ", 4)).toBe("empty");
  });
});
