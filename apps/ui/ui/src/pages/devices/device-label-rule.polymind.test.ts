// S2-18: the device rename dialog uses the shared name rule.
import { describe, expect, it } from "vitest";
import { deviceLabelProblemText } from "./device-label-rule.ts";

describe("deviceLabelProblemText", () => {
  it("accepts Unicode names and refuses hidden characters and long names", () => {
    expect(deviceLabelProblemText("Kişisel telefon")).toBeNull();
    expect(deviceLabelProblemText("\u202Eenohp")).toBe("Remove hidden or text-direction characters from the name.");
    expect(deviceLabelProblemText("a".repeat(81))).toBe("Use at most 80 characters.");
    expect(deviceLabelProblemText("ş".repeat(80))).toBeNull();
  });
});
