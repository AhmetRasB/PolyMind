// S2-37 (UI part): the approval history shows the name of the phone that decided.
import { describe, expect, it } from "vitest";
import { approvalResolverLabel } from "./approval-resolver-label.ts";

describe("approvalResolverLabel", () => {
  it("shows the phone's name when the server sends one", () => {
    expect(approvalResolverLabel({ kind: "device", id: "dev-1", label: "Kişisel telefon" })).toBe(
      "Kişisel telefon",
    );
  });

  it("falls back to the id and kind, then the kind alone", () => {
    expect(approvalResolverLabel({ kind: "device", id: "dev-1" })).toBe("dev-1 (device)");
    expect(approvalResolverLabel({ kind: "device" })).toBe("device");
    expect(approvalResolverLabel(undefined)).toBeUndefined();
  });
});
