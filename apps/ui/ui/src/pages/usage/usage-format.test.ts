import { afterEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n/index.ts";
import { formatUsageDecimal, formatUsagePercent } from "./metrics.ts";

describe("usage numbers follow the UI language", () => {
  afterEach(() => vi.restoreAllMocks());

  it("formats percentages for English", () => {
    vi.spyOn(i18n, "getLocale").mockReturnValue("en");
    expect(formatUsagePercent(0, 2)).toBe("0.00%");
    expect(formatUsagePercent(12.345, 1)).toBe("12.3%");
    expect(formatUsagePercent(Number.NaN, 0)).toBe("0%");
  });

  it("puts the sign first and uses a decimal comma in Turkish", () => {
    vi.spyOn(i18n, "getLocale").mockReturnValue("tr");
    expect(formatUsagePercent(0, 2)).toBe("%0,00");
    expect(formatUsagePercent(12.345, 1)).toBe("%12,3");
    expect(formatUsageDecimal(12.5, 1)).toBe("12,5");
  });
});
