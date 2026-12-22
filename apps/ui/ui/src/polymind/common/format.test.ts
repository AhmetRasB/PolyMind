import { describe, expect, it } from "vitest";
import { formatBytes, formatCount, formatDuration } from "./format.ts";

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

describe("formatDuration", () => {
  it("uses the unit words of the language", () => {
    expect(formatDuration(12_000)).toBe("12s");
    expect(formatDuration(65_000)).toBe("1m");
    expect(formatDuration(3_720_000)).toBe("1h 2m");
    expect(formatDuration(2 * 86_400_000 + 3 * 3_600_000)).toBe("2d 3h");
    expect(formatDuration(12_000, "tr")).toBe("12 sn");
    expect(formatDuration(3_720_000, "tr")).toBe("1 sa 2 dk");
    expect(formatDuration(2 * 86_400_000 + 3 * 3_600_000, "tr")).toBe("2 gün 3 sa");
  });

  it("shows a dash for values that are not a duration", () => {
    expect(formatDuration(Number.NaN)).toBe("-");
    expect(formatDuration(-5)).toBe("-");
    expect(formatDuration(Number.POSITIVE_INFINITY, "tr")).toBe("-");
  });
});

describe("Turkish numbers", () => {
  it("uses a decimal comma and Turkish short units", () => {
    expect(formatCount(3_000, "tr")).toBe("3,0 B");
    expect(formatCount(25_000, "tr")).toBe("25 B");
    expect(formatCount(1_500_000, "tr")).toBe("1,5 Mn");
    expect(formatCount(999, "tr")).toBe("999");
    expect(formatBytes(1.9 * 1024 * 1024, "tr")).toBe("1,9 MB");
    expect(formatBytes(1536)).toBe("1.5 KB");
  });
});
