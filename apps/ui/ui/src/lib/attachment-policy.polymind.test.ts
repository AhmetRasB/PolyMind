// S2-170: the UI reads maxCount through the hello policy type, not through casts.
import { Value } from "typebox/value";
import { describe, expect, it } from "vitest";
import { HelloOkSchema } from "../../../packages/gateway-protocol/src/schema/frames.ts";
import { helloAttachmentMaxCount, type HelloAttachmentPolicy } from "./attachment-policy.ts";

const base = { maxPayload: 1, maxBufferedBytes: 1, tickIntervalMs: 1 };

describe("helloAttachmentMaxCount", () => {
  it("reads maxCount from a policy the schema accepts", () => {
    const policy = { ...base, attachments: { maxCount: 8, maxBytes: 20_971_520 } };
    expect(Value.Check(HelloOkSchema.properties.policy, policy)).toBe(true);
    expect(helloAttachmentMaxCount(policy)).toBe(8);
  });

  it("is null when the server names no file count", () => {
    const noCount: HelloAttachmentPolicy = { attachments: { maxBytes: 10 } };
    expect(helloAttachmentMaxCount(noCount)).toBeNull();
    expect(helloAttachmentMaxCount({})).toBeNull();
    expect(helloAttachmentMaxCount(undefined)).toBeNull();
  });
});
