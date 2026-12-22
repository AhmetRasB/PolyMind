import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../i18n/index.ts", () => ({
  i18n: { getLocale: () => locale.value },
  t: (key: string) => key,
}));
vi.mock("./reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { formatTimeAgo, formatUnit } from "./format.ts";

const MIN = 60_000;

describe("Turkish relative time", () => {
  it("never prints an ambiguous narrow unit", () => {
    locale.value = "tr";
    expect(formatUnit({ value: 17, unit: "minute" })).toBe("17 dk");
    expect(formatUnit({ value: 3, unit: "hour" })).toBe("3 sa");
    expect(formatUnit({ value: 2, unit: "day" })).toBe("2 gün");
    expect(formatUnit({ value: 2, unit: "week" })).toBe("2 hf");
    expect(formatTimeAgo(17 * MIN, { suffix: false })).toBe("17 dk");
    expect(formatTimeAgo(17 * MIN)).toBe("17 dk önce");
    expect(formatTimeAgo(17 * MIN)).not.toContain("17d");
  });

  it("covers regional Turkish and leaves English as before", () => {
    locale.value = "tr-TR";
    expect(formatUnit({ value: 17, unit: "minute" })).toBe("17 dk");
    locale.value = "en";
    expect(formatUnit({ value: 17, unit: "minute" })).toBe("17m");
    expect(formatTimeAgo(17 * MIN, { suffix: false })).toBe("17m");
  });
});
