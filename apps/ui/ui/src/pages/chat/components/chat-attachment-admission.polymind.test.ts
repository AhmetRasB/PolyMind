// POLYMIND: a server that names no separate image limit must not make every image "too large".
import { describe, expect, it } from "vitest";
import { resolveChatAttachmentLimits } from "./chat-attachment-admission.ts";

describe("attachment limits from the hello policy", () => {
  it("uses the file limit for images when the server names no image limit", () => {
    const policy = { attachments: { maxCount: 8, maxBytes: 20_971_520 }, maxPayload: 26_214_400 };
    const limits = resolveChatAttachmentLimits(policy as never);
    expect(limits?.maxImageBytes).toBe(20_971_520);
  });

  it("keeps the server's own image limit when there is one", () => {
    const policy = { attachments: { maxCount: 8, maxBytes: 20_971_520, maxImageBytes: 5_000_000 } };
    expect(resolveChatAttachmentLimits(policy as never)?.maxImageBytes).toBe(5_000_000);
  });
});
