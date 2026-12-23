// qa7-chat-sessions 7: `/stop` typed on the phone stops the running reply instead of queueing behind it.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { DICTIONARIES } from "./i18n.ts";
import { isStopCommand, stopChat } from "./page-logic.ts";

describe("/stop on the phone", () => {
  it("is recognised alone, in any case, and only alone", () => {
    for (const yes of ["/stop", " /STOP\n"]) expect(isStopCommand(yes)).toBe(true);
    for (const no of ["stop", "/stop now", "/stopp", "please /stop"]) expect(isStopCommand(no)).toBe(false);
  });

  it("aborts the chat and says when nothing ran or the call failed", async () => {
    const calls: unknown[] = [];
    const answer = (r: unknown) => async (method: string, params: unknown) => (calls.push([method, params]), r);
    expect(await stopChat(answer({ ok: true, aborted: true }), "agent:main:main")).toBe("stopped");
    expect(await stopChat(answer({ ok: true, aborted: false }), "agent:main:main")).toBe("nothing");
    expect(await stopChat(() => Promise.reject(new Error("x")), "k")).toBe("failed");
    expect(calls).toEqual(Array(2).fill(["chat.abort", { sessionKey: "agent:main:main" }]));
    for (const k of ["chat.stopNothing", "chat.stopFailed"]) {
      expect(DICTIONARIES.en[k]).toBeTruthy();
      expect(DICTIONARIES.tr[k]).toBeTruthy();
    }
  });

  it("the chat page checks for it before it sends a message", () => {
    const src = readFileSync(new URL("../pages/remote/chat.ts", import.meta.url), "utf8");
    expect(src.indexOf("isStopCommand(text)")).toBeGreaterThan(0);
    expect(src.indexOf("isStopCommand(text)")).toBeLessThan(src.indexOf('"chat.send", {'));
  });
});
