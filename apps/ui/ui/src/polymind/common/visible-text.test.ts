import { describe, expect, it } from "vitest";
import { visibleText } from "./visible-text.ts";

describe("visibleText", () => {
  it("writes hidden and reordering characters out", () => {
    expect(visibleText("npx \u202Egnp.exe")).toBe("npx \\u{202E}gnp.exe");
    expect(visibleText("a\u200Bb\u2060c\uFEFF")).toBe("a\\u{200B}b\\u{2060}c\\u{FEFF}");
    expect(visibleText("one\ntwo\u0000")).toBe("one\\ntwo\\u{0}");
    expect(visibleText("x\u{E0041}")).toBe("x\\u{E0041}");
  });
  it("writes out every character the name rule refuses", () => {
    for (const code of [0xad, 0x34f, 0x115f, 0x200c, 0x2028, 0x206a, 0x2800, 0x3164, 0xfe00, 0xfe0f, 0xffa0, 0xe0020, 0xe0100]) {
      expect(visibleText(`a${String.fromCodePoint(code)}b`), code.toString(16)).toBe(`a\\u{${code.toString(16).toUpperCase()}}b`);
    }
  });
  it("keeps ordinary text, Turkish letters and emoji", () => {
    for (const s of ["npx -y @scope/server --root /tmp/İş ığ", "notlar 📒", "\u2764\uFE0F ok", "1\uFE0F\u20E3", "日本"]) {
      expect(visibleText(s)).toBe(s);
    }
  });
});
