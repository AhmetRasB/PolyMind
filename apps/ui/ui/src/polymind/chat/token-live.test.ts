import { describe, expect, it } from "vitest";
import { shownTokens, tokensFromSessionEvent } from "./token-live.ts";

const changed = (sessionKey: string, totalTokens: unknown, sessionId = "sid-1") => ({
  event: "sessions.changed",
  payload: { sessionKey, sessionId, reason: "run-end", session: { key: sessionKey, sessionId, totalTokens } },
});

describe("live token count", () => {
  it("reads totalTokens of a run-end row for this chat, not only Main", () => {
    expect(tokensFromSessionEvent(changed("agent:main:dashboard:abc", 1524), { key: "agent:main:dashboard:abc" })).toBe(1524);
    expect(tokensFromSessionEvent(changed("agent:main:x", 900, "sid-9"), { sessionId: "sid-9" })).toBe(900);
  });

  it("ignores other chats, other events and bad values", () => {
    expect(tokensFromSessionEvent(changed("agent:main:main", 25_000), { key: "agent:main:dashboard:abc" })).toBeNull();
    expect(tokensFromSessionEvent({ event: "chat", payload: {} }, { key: "k" })).toBeNull();
    expect(tokensFromSessionEvent(changed("k", "12"), { key: "k" })).toBeNull();
    expect(tokensFromSessionEvent({ event: "sessions.changed", payload: { sessionKey: "k" } }, { key: "k" })).toBeNull();
  });

  it("shows the live count until a newer row arrives", () => {
    const live = { key: "k", count: 1524, base: 508 };
    expect(shownTokens(live, "k", 508)).toBe(1524);
    expect(shownTokens(live, "k", 2000)).toBe(2000);
    expect(shownTokens(live, "other", 508)).toBe(508);
    expect(shownTokens(null, "k", 0)).toBeNull();
  });
});
