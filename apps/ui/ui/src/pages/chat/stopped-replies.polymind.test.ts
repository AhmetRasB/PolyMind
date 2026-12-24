// POLYMIND S1-32, S1-33, S2-26, S2-152: stopping a reply, driven through the real chat view, composer and host.
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { openBrowserModules } from "./browser-modules.test-support.ts";
import { pressKey } from "./mini-dom.test-support.ts";

// a busy machine is slow, not wrong
vi.setConfig({ testTimeout: 60_000 });

type Support = typeof import("./stopped-replies.test-support.ts");
type Pane = ReturnType<Support["openPane"]>;

let modules: Awaited<ReturnType<typeof openBrowserModules>>;
let support: Support;

beforeAll(async () => {
  modules = await openBrowserModules();
  support = await modules.load<Support>("/src/pages/chat/stopped-replies.test-support.ts");
  // Parts the tests load on demand (the approval card, the Turkish texts) are compiled here: on a busy machine that
  // takes longer than a test waits for them.
  await modules.load("/src/components/exec-approval-card-solid.tsx");
  await support.setLocale("tr");
}, 300_000);
afterAll(() => modules.close());
beforeEach(() => support.setLocale("en"), 60_000);

let cleanup: (() => void) | undefined;
afterEach(() => {
  cleanup?.();
  cleanup = undefined;
});

const answer = (text: string, more: object = {}) => ({
  role: "assistant",
  content: [{ type: "text", text }],
  timestamp: 2_000,
  ...more,
});
const delta = (runId: string, text: string) => ({ runId, state: "delta", deltaText: text, message: answer(text) });
const aborts = (pane: Pane) =>
  (pane.host.request as ReturnType<typeof vi.fn>).mock.calls.filter(([method]) => method === "chat.abort");
const one = (pane: Pane, selector: string) => pane.container.querySelector<HTMLElement>(selector);
const marker = (pane: Pane) => one(pane, "[data-polymind-stopped]");
const note = (pane: Pane) => one(pane, "[data-polymind-unanswered]");
const textarea = (pane: Pane) => one(pane, "textarea")!;
/** The page shows `text`, also when a part of it is still being loaded; a frozen thread never does. */
const shows = (pane: Pane, text: string, selector?: string) =>
  vi.waitFor(
    async () => {
      await pane.settle();
      expect((selector ? one(pane, selector) : pane.container)?.textContent).toContain(text);
    },
    { timeout: 30_000 },
  );

async function openWith(options: { handlers?: Record<string, unknown> } = {}) {
  const pane = support.openPane(options.handlers);
  const resend = vi.fn();
  cleanup = pane.onResend(resend);
  await pane.settle();
  return { pane, resend };
}

describe("Esc", () => {
  it("in the message box stops a streaming reply", async () => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "Half an"));
    expect(aborts(pane)).toHaveLength(0);
    pressKey(textarea(pane), "Escape");
    await pane.settle();
    expect(aborts(pane)).toEqual([["chat.abort", expect.objectContaining({ runId })]]);
  });

  it("outside the message box stops a streaming reply", async () => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "Half an"));
    pane.unclaimedKey(pressKey(document.body, "Escape") as KeyboardEvent);
    await pane.settle();
    expect(aborts(pane)).toEqual([["chat.abort", expect.objectContaining({ runId })]]);
  });

  it("stops a run that started by itself right after the last one ended", async () => {
    const { pane } = await openWith();
    const first = await pane.send("question");
    await pane.event({ runId: first, state: "final", message: answer("Done.") });
    await pane.event(delta("queued-run", "Next"));
    pressKey(textarea(pane), "Escape");
    await pane.settle();
    expect(aborts(pane)).toEqual([["chat.abort", expect.objectContaining({ runId: "queued-run" })]]);
  });

  it("with a pending approval leaves the card and the thread goes on", async () => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "First"));
    pane.showApproval({
      id: "a1",
      kind: "exec",
      canDecide: true,
      request: { command: "echo hello", sessionKey: pane.host.sessionKey },
      createdAtMs: Date.now(),
      expiresAtMs: Date.now() + 600_000,
    });
    // the card itself, not the "could not load" panel, which has a button too
    await shows(pane, "echo hello", ".chat-inline-approval");
    await shows(pane, "Deny", ".chat-inline-approval");
    pressKey(textarea(pane), "Escape");
    pane.unclaimedKey(pressKey(document.body, "Escape") as KeyboardEvent);
    await pane.settle();
    expect(aborts(pane)).toHaveLength(0);
    expect(one(pane, ".chat-inline-approval")?.textContent).toContain("Deny");
    expect(pane.decisions).toEqual([]);

    await pane.event(delta(runId, "First and second"));
    await shows(pane, "First and second");
    pane.showApproval(null);
    await pane.event({ runId, state: "final", message: answer("First, second and third") });
    await shows(pane, "First, second and third");
    expect(marker(pane)).toBeNull();
  });

  it("does not freeze the thread: the stop and the next answer show live", async () => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "Half an"));
    pressKey(textarea(pane), "Escape");
    await pane.event({ runId, state: "aborted", stopReason: "aborted", message: answer("Half an", { stopReason: "aborted" }) });
    expect(marker(pane)?.textContent).toContain("Stopped");
    const next = await pane.send("another question");
    await shows(pane, "another question");
    await pane.event(delta(next, "Fresh"));
    await shows(pane, "Fresh");
    await pane.event({ runId: next, state: "final", message: answer("Fresh answer") });
    await shows(pane, "Fresh answer");
  });
});

describe("a stopped reply", () => {
  it("shows Stopped with Continue and Retry", async () => {
    const { pane, resend } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "Half an"));
    await pane.stop();
    await pane.event({ runId, state: "aborted", stopReason: "aborted", message: answer("Half an", { stopReason: "aborted" }) });
    expect(marker(pane)?.textContent).toMatch(/^Stopped/u);
    expect(note(pane)).toBeNull();
    one(pane, "[data-polymind-stopped-continue]")!.click();
    expect(resend).toHaveBeenLastCalledWith("Continue", "send");
    one(pane, "[data-polymind-stopped-retry]")!.click();
    expect(resend).toHaveBeenLastCalledWith("question", "send");
  });

  it.each([
    ["the run ends as stopped without a message", "aborted", false],
    ["the run ends as finished", "final", true],
  ])("shows Stopped when its text was complete and %s", async (_name, state, withMessage) => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "The whole answer."));
    await pane.stop();
    await pane.event({ runId, state, ...(withMessage ? { message: answer("The whole answer.", { stopReason: "stop" }) } : {}) });
    expect(marker(pane)?.textContent).toContain("Stopped");
    expect(one(pane, "[data-polymind-stopped-continue]")).not.toBeNull();
    expect(one(pane, "[data-polymind-stopped-retry]")).not.toBeNull();
    expect(note(pane)).toBeNull();
  });

  it("shows Stopped when the server confirms the stop after the run ended", async () => {
    let confirm: (value: unknown) => void = () => undefined;
    const { pane } = await openWith({
      handlers: { "chat.abort": () => new Promise((resolve) => (confirm = resolve)) },
    });
    const runId = await pane.send("question");
    await pane.event(delta(runId, "The whole answer."));
    const stopping = pane.stop();
    await pane.event({ runId, state: "final", message: answer("The whole answer.", { stopReason: "stop" }) });
    expect(marker(pane)).toBeNull();
    confirm({ aborted: true, runIds: [runId] });
    await stopping;
    expect(marker(pane)?.textContent).toContain("Stopped");
  });

  it("is not called stopped when nothing was stopped", async () => {
    const { pane } = await openWith({ handlers: { "chat.abort": { aborted: false, runIds: [] } } });
    const runId = await pane.send("question");
    await pane.event(delta(runId, "The whole answer."));
    await pane.stop();
    await pane.event({ runId, state: "final", message: answer("The whole answer.", { stopReason: "stop" }) });
    expect(marker(pane)).toBeNull();
  });

  it("shows Stopped, Continue and Retry after a reload, in Turkish too", async () => {
    await support.setLocale("tr");
    const { pane } = await openWith();
    pane.host.chatMessages = [
      { role: "user", content: "soru", timestamp: 1_000, __openclaw: { id: "u1", seq: 1 } },
      answer("Yarım", { stopReason: "aborted", openclawAbort: { aborted: true }, __openclaw: { id: "a1", seq: 2 } }),
    ];
    await pane.settle();
    expect(marker(pane)?.textContent).toMatch(/^Durduruldu/u);
    expect(one(pane, "[data-polymind-stopped-continue]")?.textContent).toBe("Devam et");
    expect(one(pane, "[data-polymind-stopped-retry]")?.textContent).toBe("Yeniden dene");
  });

  it("offers the buttons only while it is the last reply", async () => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "Half an"));
    await pane.stop();
    await pane.event({ runId, state: "aborted", stopReason: "aborted", message: answer("Half an", { stopReason: "aborted" }) });
    expect(one(pane, "[data-polymind-stopped-retry]")).not.toBeNull();
    await pane.send("another question");
    const { lastStoppedReply } = await modules.load<typeof import("./components/chat-stopped-reply.ts")>(
      "/src/pages/chat/components/chat-stopped-reply.ts",
    );
    expect(lastStoppedReply(pane.host.chatMessages)).toBeNull();
    expect(one(pane, "[data-polymind-stopped-retry]")).toBeNull();
    expect(one(pane, "[data-polymind-stopped-continue]")).toBeNull();
    const stopped = pane.host.chatMessages.filter((m) => (m as { stopReason?: string }).stopReason === "aborted");
    expect(stopped).toHaveLength(1);
  });

  it("answers a stored question again in its place", async () => {
    const { pane, resend } = await openWith();
    const request = vi.fn(async () => ({}));
    const view = support.mountStoppedNote(request, pane.host.sessionKey, { text: "question", messageId: "u1" });
    view.container.querySelector<HTMLElement>("[data-polymind-stopped-retry]")!.click();
    await pane.settle();
    expect(request).toHaveBeenCalledWith("chat.send", expect.objectContaining({ retryMessageId: "u1", message: "" }));
    expect(resend).not.toHaveBeenCalled();
    view.unmount();
  });

  it("still reads Interrupted after a timeout", async () => {
    const { pane } = await openWith();
    pane.host.chatMessages = [
      { role: "user", content: "one", timestamp: 1_000 },
      answer("Half", { stopReason: "timeout" }),
    ];
    await pane.settle();
    expect(marker(pane)).toBeNull();
    await shows(pane, "Interrupted");
  });
});

describe("a history load after the stop", () => {
  const user = (id: string, runId?: string) => ({
    role: "user",
    content: [{ type: "text", text: "question" }],
    timestamp: 1_000,
    __openclaw: { id, seq: 1, ...(runId ? { runId, idempotencyKey: `${runId}:user` } : {}) },
  });
  const load = async (pane: Pane, messages: unknown[]) => {
    pane.historyLoaded(messages);
    await pane.settle();
  };

  it("keeps Stopped on a complete reply the server stored as finished", async () => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.event(delta(runId, "The whole answer."));
    await pane.stop();
    await pane.event({ runId, state: "aborted", stopReason: "aborted" });
    const reply = answer("The whole answer.", { stopReason: "stop", __openclaw: { id: "a1", seq: 2 } });
    await load(pane, [user("u1", runId), reply]);
    expect(marker(pane)?.textContent).toContain("Stopped");
    // the next load does not name the run any more
    await load(pane, [user("u1"), { ...reply }]);
    expect(marker(pane)?.textContent).toContain("Stopped");
  });

  it("keeps the note, and takes it back when the question is answered again", async () => {
    const { pane } = await openWith();
    const runId = await pane.send("question");
    await pane.stop();
    await pane.event({ runId, state: "aborted", stopReason: "aborted" });
    await load(pane, [user("u1", runId)]);
    expect(note(pane)).not.toBeNull();
    await pane.event(delta("again", "Now"));
    await load(pane, [user("u1")]);
    expect(note(pane)).toBeNull();
    await pane.event({ runId: "again", state: "final", message: answer("Now answered") });
    expect(note(pane)).toBeNull();
    expect(marker(pane)).toBeNull();
  });
});

describe("a stop before the first token", () => {
  it("shows the note and Retry at once, without a history load", async () => {
    const { pane, resend } = await openWith();
    const runId = await pane.send("question");
    await pane.stop();
    const loads = () =>
      (pane.host.request as ReturnType<typeof vi.fn>).mock.calls.filter(([method]) => method === "chat.history").length;
    const before = loads();
    await pane.event({ runId, state: "aborted", stopReason: "aborted" });
    expect(loads()).toBe(before);
    expect(note(pane)?.textContent).toBe("Stopped before an answer");
    expect(marker(pane)).toBeNull();
    one(pane, "[data-polymind-unanswered-retry]")!.click();
    expect(resend).toHaveBeenLastCalledWith("question", "send");
  });
});
