import { beforeAll, describe, expect, it, vi } from "vitest";
import { ChatModel } from "../../remote/chat-model.ts";
import { installMiniDom } from "../chat/mini-dom.test-support.ts";
import { applyEvent, applyHistory, transcriptReplaced } from "./chat-sync.ts";

const K = "agent:main:main";
const user = (id: string, text: string, idem?: string) => ({ role: "user", content: text, __openclaw: { id, ...(idem ? { idempotencyKey: `${idem}:user` } : {}) } });
const reply = (id: string, text: string) => ({ role: "assistant", content: text, __openclaw: { id } });
const chat = (runId: string, state: string, message?: unknown, extra: Record<string, unknown> = {}) => ["chat", { sessionKey: K, runId, state, message, ...extra }] as const;
const texts = (m: ChatModel) => m.lines.map((l) => l.text);
const none = new Set<string>();

describe("a replaced transcript", () => {
  const changed = (extra: Record<string, unknown>) => ({ sessionKey: K, ...extra });
  it("is known by its new session id, whatever the reason is called", () => {
    for (const reason of ["rewind", "reset", "new"]) {
      expect(transcriptReplaced(K, "s", "sessions.changed", changed({ sessionId: "s-1", reason }))).toBe(true);
    }
    for (const reason of ["patch", "run-end", "rewind"]) {
      expect(transcriptReplaced(K, "s-1", "sessions.changed", changed({ sessionId: "s-1", reason }))).toBe(false);
    }
  });
  it("is known by the reason while no history is loaded, and only for this chat", () => {
    expect(transcriptReplaced(K, null, "sessions.changed", changed({ sessionId: "s-1", reason: "rewind" }))).toBe(true);
    expect(transcriptReplaced(K, null, "sessions.changed", changed({ sessionId: "s-1", reason: "patch" }))).toBe(false);
    expect(transcriptReplaced(K, "s", "sessions.changed", { sessionKey: "agent:main:other", sessionId: "x-1", reason: "rewind" })).toBe(false);
    expect(transcriptReplaced(K, "s", "sessions.changed", changed({ reason: "checkpoint" }))).toBe(false);
    expect(transcriptReplaced(K, "s", "chat", changed({ sessionId: "s-1" }))).toBe(false);
    expect(transcriptReplaced(K, "s", "sessions.changed", null)).toBe(false);
  });
});

describe("loading the history of an open chat", () => {
  it("shows the reply being written and can stop it", () => {
    const m = new ChatModel(K);
    applyHistory(m, { messages: [user("u1", "hi")], inFlightRun: { runId: "r1", text: "Hel", textThroughEventSeq: 3 } }, [], none);
    expect(texts(m)).toEqual(["hi", "Hel"]);
    expect(m.activeRunId).toBe("r1");
    m.apply(...chat("r1", "final", reply("a1", "Hello")));
    expect(texts(m)).toEqual(["hi", "Hello"]);
    expect(m.activeRunId).toBeNull();
  });

  it("keeps what came while it was loading, without doubling an answer the history already has", () => {
    const missed = [chat("r1", "delta", reply("", "Hel"), { seq: 0 }), chat("r1", "final", reply("a1", "Hello"))];
    const late = new ChatModel(K);
    applyHistory(late, { messages: [user("u1", "hi")] }, missed, none);
    expect(texts(late)).toEqual(["hi", "Hello"]);
    const has = new ChatModel(K);
    applyHistory(has, { messages: [user("u1", "hi"), reply("a1", "Hello")] }, missed, none);
    expect(texts(has)).toEqual(["hi", "Hello"]);
    expect(has.activeRunId).toBeNull();
    // the final event comes after the load
    const live = new ChatModel(K);
    applyHistory(live, { messages: [user("u1", "hi"), reply("a1", "Hello")] }, missed.slice(0, 1), none);
    applyEvent(live, ...missed[1]!);
    expect(texts(live)).toEqual(["hi", "Hello"]);
  });

  it("does not go back to an older part of the running reply", () => {
    const m = new ChatModel(K);
    applyHistory(m, { messages: [], inFlightRun: { runId: "r1", text: "one two", textThroughEventSeq: 4 } }, [chat("r1", "delta", reply("", "one"), { seq: 3 })], none);
    expect(texts(m)).toEqual(["one two"]);
  });

  it("keeps own messages that still wait, once", () => {
    const m = new ChatModel(K);
    for (const id of ["sent", "queued", "open", "gone"]) m.addOptimistic(id, id);
    applyHistory(m, { messages: [user("u1", "sent", "sent")], pendingInputs: { items: [{ runId: "queued" }] } }, [], new Set(["open", "sent"]));
    expect(texts(m)).toEqual(["sent", "queued", "open"]);
    expect(m.lines[1]?.state).toBe("sending");
  });

  it("keeps the notices of the running reply, above it and once", () => {
    const notice = (runId: string, seq: number, message: string) => ["agent", { sessionKey: K, runId, seq, stream: "notice", data: { phase: "warning", message } }] as const;
    const m = new ChatModel(K);
    m.apply(...notice("r0", 1, "old run"));
    m.apply(...notice("r1", 2, "switched"));
    m.apply(...chat("r1", "delta", reply("", "Hel")));
    const loaded = { messages: [user("u1", "hi")], inFlightRun: { runId: "r1", text: "Hello", textThroughEventSeq: 5 } };
    // the second notice came while the history was loading, and a part of the reply too
    applyHistory(m, loaded, [notice("r1", 2, "switched"), notice("r1", 4, "slow")], none);
    expect(texts(m)).toEqual(["hi", "switched", "slow", "Hello"]);
    // a second reload, before the reply has any text, changes nothing
    applyHistory(m, { ...loaded, inFlightRun: { runId: "r1" } }, [], none);
    expect(texts(m)).toEqual(["hi", "switched", "slow"]);
    // the reply is over: its notices are not part of the transcript
    applyHistory(m, { messages: [user("u1", "hi"), reply("a1", "Hello")] }, [], none);
    expect(texts(m)).toEqual(["hi", "Hello"]);
  });
});

describe("the open chat page", () => {
  beforeAll(() => installMiniDom());

  async function mount() {
    const { renderChat } = await import("./chat.ts");
    let onEvent: (event: string, payload: unknown) => void = () => undefined;
    const answers: Array<(value: unknown) => void> = [];
    const hello = { mainSessionKey: K, scopes: ["operator.write"] };
    const app = {
      state: { hello, gateway: "ready", gatewayDetail: {}, activeComputer: "c1", computers: [] },
      gateway: {
        hello,
        request: (method: string) => (method === "chat.history" ? new Promise((resolve) => answers.push(resolve)) : Promise.resolve([])),
      },
      drafts: new Map(),
      computerName: () => "Computer",
      onGatewayEvent: (fn: typeof onEvent) => ((onEvent = fn), () => undefined),
      onGatewayReady: (fn: () => void) => (fn(), () => undefined),
      onChange: () => () => undefined,
      openComputer: () => Promise.resolve(),
    };
    const page = renderChat(app as never, { go: () => undefined, replace: () => undefined } as never, "c1");
    const shown = () => [...page.el.querySelectorAll("[data-role]")].map((el) => el.textContent);
    return { page, shown, answers, emit: (event: string, payload: unknown) => onEvent(event, payload) };
  }

  it("drops the removed messages when another window retries an older one", async () => {
    const t = await mount();
    await vi.waitFor(() => expect(t.answers).toHaveLength(1));
    t.answers[0]!({ sessionId: "s", messages: [user("u1", "first"), reply("a1", "old"), user("u2", "second"), reply("a2", "older")] });
    await vi.waitFor(() => expect(t.shown()).toEqual(["first", "old", "second", "older"]));

    t.emit("sessions.changed", { sessionKey: K, sessionId: "s-1", reason: "rewind" });
    // the new answer starts, and a second change comes, before the history is there
    t.emit(...chat("r9", "delta", reply("", "ne"), { seq: 0 }));
    t.emit("sessions.changed", { sessionKey: K, sessionId: "s-1", reason: "run-start" });
    await vi.waitFor(() => expect(t.answers).toHaveLength(2));
    t.answers[1]!({ sessionId: "s-1", messages: [user("u1", "first")] });
    await vi.waitFor(() => expect(t.answers).toHaveLength(3));
    t.answers[2]!({ sessionId: "s-1", messages: [user("u1", "first")], inFlightRun: { runId: "r9", text: "ne", textThroughEventSeq: 0 } });
    await vi.waitFor(() => expect(t.shown()).toEqual(["first", "ne"]));
    t.emit(...chat("r9", "final", reply("a9", "new")));
    expect(t.shown()).toEqual(["first", "new"]);

    // the same transcript: nothing to load
    t.emit("sessions.changed", { sessionKey: K, sessionId: "s-1", reason: "run-end" });
    await new Promise((resolve) => setImmediate(resolve));
    expect(t.answers).toHaveLength(3);
    t.page.dispose();
  });

  it("shows the notices of a run as the computer words them", async () => {
    const t = await mount();
    await vi.waitFor(() => expect(t.answers).toHaveLength(1));
    const notice = (seq: number, phase: string, message: string) => ["agent", { sessionKey: K, runId: "r1", seq, stream: "notice", data: { phase, message } }] as const;
    // one comes while the history loads, one after it
    t.emit(...notice(1, "warning", "Model yanıt vermedi, başka modele geçildi."));
    t.answers[0]!({ sessionId: "s", messages: [user("u1", "hi")] });
    await vi.waitFor(() => expect(t.shown()).toEqual(["hi", "Model yanıt vermedi, başka modele geçildi."]));
    t.emit(...notice(2, "info", "<b>Bilgi</b>"));
    const lines = [...t.page.el.querySelectorAll('[data-testid="run-notice"]')];
    expect(lines.map((el) => [el.className, el.textContent])).toEqual([
      ["r-banner warn", "Model yanıt vermedi, başka modele geçildi."],
      ["r-muted", "<b>Bilgi</b>"],
    ]);
    t.page.dispose();
  });
});
