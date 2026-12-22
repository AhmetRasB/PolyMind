import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { polymindToolOutcome, toolOutcomeText } from "./tool-outcome.ts";

const denied = (reason?: string) => ({
  isError: true,
  details: { polymindOutcome: "denied" },
  outputText: `The user denied permission to run \`write_file\`.${reason ? ` Reason: ${reason}` : ""}`,
});

describe("tool cards closed without an answer (S2-164)", () => {
  it("reads a card closed by Stop or Esc as stopped, never Denied", () => {
    for (const reason of ["cancelled", "run cancelled", "application closing"]) {
      const o = polymindToolOutcome(denied(reason));
      expect(o, reason).toBe("stopped");
      expect(toolOutcomeText(o!)).toBe("Stopped");
    }
  });

  it("reads a timed-out card as timed out", () => {
    for (const reason of ["approval expired", "approval timed out"]) {
      expect(polymindToolOutcome(denied(reason)), reason).toBe("timed-out");
    }
    locale.value = "tr";
    expect(toolOutcomeText("timed-out")).toBe("Onay beklerken süre doldu");
    expect(toolOutcomeText("stopped")).toBe("Durduruldu");
    locale.value = "en";
    expect(toolOutcomeText("timed-out")).toBe("Timed out waiting for approval");
  });

  it("keeps Denied for a real deny, with or without the user's note", () => {
    expect(polymindToolOutcome(denied())).toBe("denied");
    expect(polymindToolOutcome(denied("not now"))).toBe("denied");
    expect(toolOutcomeText("denied")).toBe("Denied");
  });

  it("works on a transcript reloaded from storage (text only) and takes a coded outcome as is", () => {
    const { details: _d, ...reloaded } = denied("approval expired");
    expect(polymindToolOutcome(reloaded)).toBe("timed-out");
    expect(polymindToolOutcome({ details: { polymindOutcome: "stopped" } })).toBe("stopped");
    expect(polymindToolOutcome({ isError: true, outputText: "Plan mode is active: ..." })).toBe("plan-blocked");
    expect(polymindToolOutcome({ isError: true, outputText: "exit 1" })).toBeUndefined();
    expect(polymindToolOutcome({ isError: false, outputText: "The user denied permission x" })).toBeUndefined();
  });
});
