// S2-200: a phone request that the system closed says that the phone lost its access, in English and Turkish.
import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";

let locale = "en";
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale, t: (key: string) => key }));

import { approvalReasonLabel } from "./approval-reason-label.ts";

afterEach(() => {
  locale = "en";
});

describe("approvalReasonLabel", () => {
  it("says that the phone lost its access when the system closed its request", () => {
    const row = { reason: "no-route", resolver: { kind: "system" } } as const;
    expect(approvalReasonLabel(row)).toBe("The phone that asked lost its access");
    locale = "tr";
    expect(approvalReasonLabel(row)).toBe("İsteği gönderen telefonun erişimi kalktı");
  });

  it("keeps the shared texts for every other row", () => {
    expect(approvalReasonLabel({ reason: "no-route" })).toBe("approvalHistory.reasons.noRoute");
    expect(approvalReasonLabel({ reason: "no-route", resolver: { kind: "device" } })).toBe(
      "approvalHistory.reasons.noRoute",
    );
    expect(approvalReasonLabel({ reason: "timeout", resolver: { kind: "system" } })).toBe(
      "approvalHistory.reasons.timeout",
    );
  });

  it("is what the history row shows", () => {
    const row = readFileSync(new URL("./approval-history-row.tsx", import.meta.url), "utf8");
    expect(row).toContain("value={approvalReasonLabel(props.item)}");
  });
});
