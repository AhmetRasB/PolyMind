import { describe, expect, it } from "vitest";
import { emptyMenuEnter, findMentionTarget } from "./chat-composer-mention-menu-state.ts";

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

describe("Enter on an empty mention menu", () => {
  const key = (k: string, mods: Partial<Record<"shiftKey" | "altKey" | "ctrlKey" | "metaKey", boolean>> = {}) => ({
    key: k,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    ...mods,
  });
  it("closes the menu instead of sending a half-typed @part", () => {
    expect(emptyMenuEnter(key("Enter"), true, 0)).toBe(true);
  });
  it("leaves Enter alone while there is something to pick or the search is still running", () => {
    expect(emptyMenuEnter(key("Enter"), true, 2)).toBe(false);
    expect(emptyMenuEnter(key("Enter"), false, 0)).toBe(false);
  });
  it("leaves Shift+Enter (new line) and other keys alone", () => {
    expect(emptyMenuEnter(key("Enter", { shiftKey: true }), true, 0)).toBe(false);
    expect(emptyMenuEnter(key("Tab"), true, 0)).toBe(false);
  });
});
