import { describe, expect, it } from "vitest";
import { visibleText } from "./visible-text.ts";

describe("visibleText", () => {
  it("writes hidden and reordering characters out", () => {
    expect(visibleText("npx \u202Egnp.exe")).toBe("npx \\u{202E}gnp.exe");
    expect(visibleText("a\u200Bb\u2060c\uFEFF")).toBe("a\\u{200B}b\\u{2060}c\\u{FEFF}");
    expect(visibleText("one\ntwo\u0000")).toBe("one\\ntwo\\u{0}");
    expect(visibleText("x\u{E0041}")).toBe("x\\u{E0041}");
  });
  it("keeps ordinary text, Turkish letters and emoji", () => {
    for (const s of ["npx -y @scope/server --root /tmp/İş ığ", "notlar 📒", "日本"]) {
      expect(visibleText(s)).toBe(s);
    }
  });
});
