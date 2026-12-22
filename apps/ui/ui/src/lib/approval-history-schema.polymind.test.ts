// S2-37 (schema part): a phone's decision in the approval history may carry the phone's name.
import { Value } from "typebox/value";
import { describe, expect, it } from "vitest";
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
