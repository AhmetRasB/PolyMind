// S2-37 (schema part): a phone's decision in the approval history may carry the phone's name.
import { Value } from "typebox/value";
import { describe, expect, it } from "vitest";
import {
  validateApprovalGetResult,
  validateApprovalHistoryResult,
} from "../../../packages/gateway-protocol/src/approval-result-validators.js";
import { AllowedApprovalSnapshotSchema } from "../../../packages/gateway-protocol/src/schema/approvals.ts";

const resolver = AllowedApprovalSnapshotSchema.properties.resolver;

describe("approval history resolver", () => {
  it("takes a device with an id and a name, and stays closed", () => {
    expect(Value.Check(resolver, { kind: "device" })).toBe(true);
    expect(Value.Check(resolver, { kind: "device", id: "dev-1", label: "My phone" })).toBe(true);
    expect(Value.Check(resolver, { kind: "device", label: "" })).toBe(false);
    expect(Value.Check(resolver, { kind: "remote", id: "dev-1" })).toBe(false);
    expect(Value.Check(resolver, { kind: "device", name: "x" })).toBe(false);
  });
});

const presentation = {
  kind: "plugin",
  title: "Edit src/config.rs",
  description: "edit_file",
  hasReviewEvidence: true,
  severity: "warning",
  pluginId: "polymind",
  toolName: "edit_file",
  allowedDecisions: ["allow-once", "allow-always", "deny"],
};
const record = { id: "a-1", urlPath: "/approve/a-1", createdAtMs: 1, expiresAtMs: 2, presentation };

describe("the compiled checks the pages use", () => {
  it("accept a phone's name in the history (they are generated: run pnpm gen:validators after a schema edit)", () => {
    const answer = (resolver: object) => ({
      items: [{ ...record, resolvedAtMs: 2, status: "allowed", decision: "allow-once", reason: "user", resolver }],
    });
    expect(validateApprovalHistoryResult(answer({ kind: "device", id: "dev-1" }))).toBe(true);
    expect(validateApprovalHistoryResult(answer({ kind: "device", id: "dev-1", label: "My phone" }))).toBe(true);
    expect(validateApprovalHistoryResult(answer({ kind: "device", id: "dev-1", name: "x" }))).toBe(false);
  });

  it("accept a waiting edit with its whole diff, which the card asks for when the diff was cut", () => {
    const reviewEvidence = `--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+${"b".repeat(40_000)}\n`;
    expect(validateApprovalGetResult({ approval: { ...record, status: "pending" }, reviewEvidence })).toBe(true);
  });
});
