// S2-18: the shared name rule, with the cases the Rust side runs too.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { isHiddenChar, nameProblem } from "./name-rule.ts";

const vectors = JSON.parse(
  readFileSync(
    new URL("../../../../../crates/pm-remote-proto/test-vectors/names.json", import.meta.url),
    "utf8",
  ),
) as { accepted: string[]; refused: string[]; hidden: string[]; everyCharacterHash: number };

/** A name as escapes, so that a failure shows which character it was. */
const shown = (name: string) =>
  JSON.stringify(name).replace(/[^ -~]/gu, (c) => `<${c.codePointAt(0)?.toString(16)}>`);

describe("nameProblem", () => {
  it("accepts and refuses the shared cases", () => {
    expect(vectors.accepted.filter((n) => nameProblem(n, 64) !== null).map(shown)).toEqual([]);
    expect(vectors.refused.filter((n) => nameProblem(n, 64) === null).map(shown)).toEqual([]);
    expect(vectors.hidden.filter((c) => !isHiddenChar(c)).map(shown)).toEqual([]);
    const passes = vectors.hidden.filter(
      (c) => nameProblem(c, 64) === null || nameProblem(`iPhone${c}15`, 64) !== "invalid",
    );
    expect(passes.map(shown)).toEqual([]);
  });

  it("gives every character the answer the server gives", () => {
    let hash = 0x811c9dc5;
    for (let code = 0; code <= 0x10ffff; code++) {
      if (code >= 0xd800 && code <= 0xdfff) {
        continue; // Rust text cannot hold half surrogate pairs
      }
      const c = String.fromCodePoint(code);
      let answers = 0;
      for (const name of [c, `a${c}b`, `👩${c}👩`]) {
        answers = answers * 2 + (nameProblem(name, 64) === null ? 1 : 0);
      }
      hash = Math.imul(hash ^ answers, 0x01000193) >>> 0;
    }
    expect(hash).toBe(vectors.everyCharacterHash);
  }, 60_000);

  it("refuses half of a surrogate pair", () => {
    expect(nameProblem("\ud83d", 64)).toBe("invalid");
    expect(nameProblem("a\udc00b", 64)).toBe("invalid");
  });

  it("counts characters, not UTF-16 units, and refuses blanks", () => {
    expect(nameProblem("  Çalışma masası  ", 14)).toBeNull();
    expect(nameProblem("😀".repeat(4), 4)).toBeNull();
    expect(nameProblem("ş".repeat(5), 4)).toBe("long");
    expect(nameProblem("   ", 4)).toBe("empty");
  });
});
