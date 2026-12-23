// A cut diff on an approval card offers "show all"; the marker is the one the server writes (translate.rs clip_detail).
import { describe, expect, it } from "vitest";
import { isTruncatedApprovalDetail } from "./plugin-approval-truncation.ts";

describe("isTruncatedApprovalDetail", () => {
  it("knows the server's marker and the OpenClaw one, only at the end", () => {
    expect(isTruncatedApprovalDetail("+b\n... [diff truncated]")).toBe(true);
    expect(isTruncatedApprovalDetail("+b\n... [diff truncated]\n")).toBe(true);
    expect(isTruncatedApprovalDetail("args …[truncated]")).toBe(true);
    expect(isTruncatedApprovalDetail("+... [diff truncated]\n+more")).toBe(false);
    expect(isTruncatedApprovalDetail("+b\n")).toBe(false);
    expect(isTruncatedApprovalDetail(null)).toBe(false);
  });
});
