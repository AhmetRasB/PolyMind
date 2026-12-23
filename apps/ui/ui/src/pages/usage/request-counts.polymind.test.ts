// S2-103 (UI part): the Requests card counts stopped requests on their own.
import { describe, expect, it } from "vitest";
import { registerUsageEnglish } from "../../i18n/locales/en-usage.ts";
import { usageRequestCountsText } from "./request-counts.ts";

registerUsageEnglish();

describe("usageRequestCountsText", () => {
  it("keeps the old line when nothing was stopped", () => {
    expect(usageRequestCountsText({ assistant: 5, errors: 1 })).toBe("5 succeeded · 1 failed");
    expect(usageRequestCountsText({ assistant: 5, errors: 1, stopped: 0 })).toBe("5 succeeded · 1 failed");
  });

  it("shows stopped requests apart from succeeded ones", () => {
    expect(usageRequestCountsText({ assistant: 5, errors: 1, stopped: 2 })).toBe(
      "3 succeeded · 2 stopped · 1 failed",
    );
  });
});
