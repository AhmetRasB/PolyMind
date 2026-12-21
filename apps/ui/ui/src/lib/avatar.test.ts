import { describe, expect, it } from "vitest";
import { resolveAssistantTextAvatar } from "./avatar.ts";

describe("resolveAssistantTextAvatar", () => {
  it("keeps real emoji and short monograms", () => {
    expect(resolveAssistantTextAvatar("\u{1F680}")).toBe("\u{1F680}");
    expect(resolveAssistantTextAvatar("AB")).toBe("AB");
    expect(resolveAssistantTextAvatar("P")).toBe("P");
  });

  it("has no text avatar for an icon name (the avatar then uses the initial of the agent name)", () => {
    expect(resolveAssistantTextAvatar("code")).toBeNull();
    expect(resolveAssistantTextAvatar("map")).toBeNull();
    expect(resolveAssistantTextAvatar("globe")).toBeNull();
  });

  it("still rejects urls, blobs and blanks", () => {
    expect(resolveAssistantTextAvatar("/avatars/x.png")).toBeNull();
    expect(resolveAssistantTextAvatar("blob:abc")).toBeNull();
    expect(resolveAssistantTextAvatar("  ")).toBeNull();
    expect(resolveAssistantTextAvatar(null)).toBeNull();
  });
});
