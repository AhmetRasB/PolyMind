// S2-170: hello's policy.attachments matches what the Polymind server sends (crates/pm-ui-server conn.rs).
import { Value } from "typebox/value";
import { describe, expect, it } from "vitest";
import { HelloOkSchema } from "../../../packages/gateway-protocol/src/schema/frames.ts";

const policySchema = HelloOkSchema.properties.policy;
const base = { maxPayload: 1, maxBufferedBytes: 1, tickIntervalMs: 1 };

describe("hello policy.attachments", () => {
  it("takes the server's maxCount and maxBytes without an image limit", () => {
    expect(Value.Check(policySchema, { ...base, attachments: { maxCount: 8, maxBytes: 20_971_520 } })).toBe(true);
  });

  it("still takes an upstream image limit and still needs maxBytes", () => {
    expect(Value.Check(policySchema, { ...base, attachments: { maxBytes: 10, maxImageBytes: 5 } })).toBe(true);
    expect(Value.Check(policySchema, { ...base, attachments: { maxCount: 8 } })).toBe(false);
    expect(Value.Check(policySchema, { ...base, attachments: { maxCount: 0, maxBytes: 10 } })).toBe(false);
  });
});
