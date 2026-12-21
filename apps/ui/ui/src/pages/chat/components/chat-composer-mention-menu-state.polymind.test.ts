import { describe, expect, it } from "vitest";
import { findMentionTarget } from "./chat-composer-mention-menu-state.ts";

describe("findMentionTarget (Polymind handles have no spaces)", () => {
  it("opens while typing a handle", () => {
    expect(findMentionTarget("@gro", 4)?.query).toBe("gro");
    expect(findMentionTarget("merhaba @gr", 11)?.query).toBe("gr");
  });
  it("closes once a space follows the handle", () => {
    expect(findMentionTarget("@groq ", 6)).toBeNull();
    expect(findMentionTarget("@groq merhaba", 13)).toBeNull();
  });
});
