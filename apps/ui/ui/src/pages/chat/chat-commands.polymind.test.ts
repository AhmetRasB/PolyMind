import { beforeEach, describe, expect, it, vi } from "vitest";

const abort = vi.hoisted(() => ({
  run: vi.fn<(host: Record<string, unknown>, opts?: unknown) => Promise<void>>(async () => {}),
}));
const note = vi.hoisted(() => vi.fn());

vi.mock("./run-lifecycle.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./run-lifecycle.ts")>()),
  handleAbortChat: (host: Record<string, unknown>, opts?: unknown) => abort.run(host, opts),
}));
// micromark picks a DOM-only entity decoder under the UI's Vite config; these tests run without a browser.
vi.hoisted(() => {
  const g = globalThis as { document?: unknown };
  g.document ??= { documentElement: {}, createElement: () => ({ innerHTML: "", textContent: "" }) };
});
vi.mock("./chat-command-dispatch.runtime.ts", () => ({ injectPolymindCommandNote: note }));

import { stopChatRunWithNotice, type ChatCommandHost } from "./chat-commands.ts";

const host = (over: Record<string, unknown> = {}) =>
  ({ sessionKey: "agent:main:s1", connected: true, chatRunId: null, sessionsResult: null, chatQueue: [], ...over }) as unknown as ChatCommandHost;

describe("/stop notice (Polymind)", () => {
  beforeEach(() => {
    note.mockReset();
    abort.run.mockReset();
    abort.run.mockImplementation(async () => {});
  });

  it("says nothing was running when the chat is idle", async () => {
    const h = host();
    await stopChatRunWithNotice(h);
    expect(abort.run).toHaveBeenCalledWith(h, { scope: "session" });
    expect(note).toHaveBeenCalledWith(h, "stop.nothing");
  });

  it("stays quiet when a run was stopped", async () => {
    await stopChatRunWithNotice(host({ chatRunId: "run-1" }));
    expect(note).not.toHaveBeenCalled();
  });

  it("counts a run the server still reports as running", async () => {
    const h = host({
      sessionsResult: { sessions: [{ key: "agent:main:s1", status: "running", runActive: true, activeRunIds: ["r"] }] },
    });
    await stopChatRunWithNotice(h);
    expect(note).not.toHaveBeenCalled();
  });

  it("counts a message being sent as running", async () => {
    await stopChatRunWithNotice(host({ chatQueue: [{ id: "q", sendState: "sending" }] }));
    expect(note).not.toHaveBeenCalled();
  });

  it("does not post into another chat the user moved to", async () => {
    const h = host();
    abort.run.mockImplementation(async (target) => {
      target.sessionKey = "agent:main:s2";
    });
    await stopChatRunWithNotice(h);
    expect(note).not.toHaveBeenCalled();
  });

  it("does not claim 'nothing running' when offline", async () => {
    await stopChatRunWithNotice(host({ connected: false }));
    expect(note).not.toHaveBeenCalled();
  });

  it("keeps the draft when asked", async () => {
    const h = host();
    await stopChatRunWithNotice(h, { preserveDraft: true });
    expect(abort.run).toHaveBeenCalledWith(h, { scope: "session", preserveDraft: true });
  });
});
