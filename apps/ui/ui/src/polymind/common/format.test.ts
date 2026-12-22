import { describe, expect, it } from "vitest";
import { formatBytes, formatCount } from "./format.ts";

describe("formatCount", () => {
  it("never shows a rounded value at the next unit's size", () => {
    expect(formatCount(999)).toBe("999");
    expect(formatCount(999.6)).toBe("1.0k");
    expect(formatCount(1500)).toBe("1.5k");
    expect(formatCount(9_960)).toBe("10k");
    expect(formatCount(999_999)).toBe("1.0M");
    expect(formatCount(1_500_000)).toBe("1.5M");
    expect(formatCount(9_960_000)).toBe("10M");
    expect(formatCount(null)).toBe("-");
  });
});

describe("formatBytes", () => {
  it("moves up a unit instead of showing 1024", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(1024 * 1024 - 100)).toBe("1.0 MB");
    expect(formatBytes(Number.NaN)).toBe("-");
  });
});
