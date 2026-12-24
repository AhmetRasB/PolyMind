import { describe, expect, it } from "vitest";
import { ChatModel, capabilities, linesFromHistory, parseApproval } from "./chat-model.ts";
import { tr } from "./i18n.ts";
import { failureNote } from "./page-logic.ts";

const K = "agent:main:main";
describe("ChatModel", () => {
  it("streams deltas into one line and finalises it with the server id", () => {
    const m = new ChatModel(K);
    m.addOptimistic("i1", "hello");
    expect(m.apply("session.message", { sessionKey: K, message: { role: "user", content: [{ type: "text", text: "hello" }], __openclaw: { id: "u1", idempotencyKey: "i1:user", runId: "i1" } } })).toBe(true);
    expect(m.lines).toEqual([{ key: "u1", role: "user", text: "hello", state: "done", runId: "i1" }]);
    m.apply("chat", { sessionKey: K, runId: "i1", state: "delta", message: { role: "assistant", content: [{ type: "text", text: "Hel" }] } });
    m.apply("chat", { sessionKey: K, runId: "i1", state: "delta", message: { role: "assistant", content: [{ type: "text", text: "Hello wor" }] } });
    expect(m.activeRunId).toBe("i1");
    expect(m.lines.at(-1)).toMatchObject({ text: "Hello wor", state: "streaming" });
    m.apply("chat", { sessionKey: K, runId: "i1", state: "final", message: { role: "assistant", content: [{ type: "text", text: "Hello world" }], __openclaw: { id: "a1" } } });
    expect(m.activeRunId).toBeNull();
    expect(m.lines.at(-1)).toMatchObject({ key: "a1", text: "Hello world", state: "done" });
    expect(m.lines.length).toBe(2);
  });
  it("ignores other sessions and dedupes events replayed after a resync", () => {
    const m = new ChatModel(K);
    expect(m.apply("chat", { sessionKey: "agent:other:main", runId: "x", state: "delta", message: { role: "assistant", content: [{ type: "text", text: "a" }] } })).toBe(false);
    const msg = { role: "assistant", content: [{ type: "text", text: "same" }], __openclaw: { id: "a9" } };
    m.reset(linesFromHistory([msg]));
    m.apply("chat", { sessionKey: K, runId: "r", state: "final", message: msg });
    expect(m.lines.length).toBe(1);
  });
  it("history skips tool calls and empty text", () => {
    const l = linesFromHistory([{ role: "user", content: [{ type: "text", text: "hi" }] }, { role: "assistant", content: [{ type: "toolCall" }] }, { role: "toolResult", content: [{ type: "text", text: "x" }] }, { role: "assistant", content: [{ type: "text", text: "yo" }] }]);
    expect(l.map((x) => x.text)).toEqual(["hi", "yo"]);
  });
});

describe("failed runs", () => {
  it("shows the reason of a run that failed before its first word", () => {
    const m = new ChatModel(K);
    expect(m.apply("chat", { sessionKey: K, runId: "r1", state: "error", errorMessage: "No model answered." })).toBe(true);
    expect(m.lines).toEqual([{ key: "run:r1", role: "assistant", text: "", state: "error", runId: "r1", error: "No model answered." }]);
    expect(failureNote(m.lines[0])).toEqual({ key: "chat.replyFailedWhy", vars: { reason: "No model answered." } });
  });
  it("keeps the partial text of a reply that failed and does not call it unsent", () => {
    const m = new ChatModel(K);
    m.apply("chat", { sessionKey: K, runId: "r1", state: "delta", message: { role: "assistant", content: "Half" } });
    m.apply("chat", { sessionKey: K, runId: "r1", state: "error" });
    expect(m.activeRunId).toBeNull();
    expect(m.lines).toHaveLength(1);
    expect(m.lines[0]).toMatchObject({ text: "Half", state: "error" });
    expect(failureNote(m.lines[0])!.key).toBe("chat.replyFailed");
    expect(tr("chat.replyFailed")).not.toBe("chat.replyFailed");
  });
  it("marks a queued message that was dropped or could not start as not sent", () => {
    for (const state of ["aborted", "error"]) {
      const m = new ChatModel(K);
      m.addOptimistic("q1", "later");
      m.apply("chat", { sessionKey: K, runId: "q1", state });
      expect(m.lines[0]).toMatchObject({ role: "user", text: "later", state: "error" });
      expect(failureNote(m.lines[0])!.key).toBe("chat.failed");
    }
  });
  it("shows why a queued message could not start, as the computer words it for this phone", () => {
    const m = new ChatModel(K);
    m.addOptimistic("q1", "later");
    const reason = "Sırada bekleyen bu mesaj gönderilemedi. Yeniden gönderin.";
    m.apply("chat", { sessionKey: K, runId: "q1", seq: 0, state: "error", errorMessage: reason, errorKind: "unknown", errorCode: "queued_send_failed" });
    expect(m.lines[0]).toMatchObject({ role: "user", state: "error" });
    expect(failureNote(m.lines[1]!)).toEqual({ key: "chat.replyFailedWhy", vars: { reason } });
  });
  it("leaves a message that did run alone when its reply is stopped", () => {
    const m = new ChatModel(K);
    m.addOptimistic("i1", "hello");
    m.apply("session.message", { sessionKey: K, message: { role: "user", content: "hello", __openclaw: { id: "u1", idempotencyKey: "i1:user" } } });
    m.apply("chat", { sessionKey: K, runId: "i1", state: "aborted" });
    expect(m.lines).toEqual([{ key: "u1", role: "user", text: "hello", state: "done", runId: "i1" }]);
  });
});

describe("approvals and scopes", () => {
  it("parses exec and plugin approvals and detects dangerous ones", () => {
    const e = parseApproval("exec", { id: "e1", expiresAtMs: 5, request: { command: "rm -rf x", risk: "dangerous", toolName: "bash", agentId: "main" } })!;
    expect(e).toMatchObject({ id: "e1", dangerous: true, title: "rm -rf x", tool: "bash" });
    const p = parseApproval("plugin", { id: "p1", request: { title: "Edit file", detail: "diff", severity: "critical" } })!;
    expect(p.dangerous).toBe(true);
    expect(parseApproval("exec", { id: "e2", request: { command: "ls", risk: "write" } })!.dangerous).toBe(false);
    expect(parseApproval("exec", { nope: 1 })).toBeNull();
  });
  it("derives capabilities from hello-ok scopes", () => {
    expect(capabilities(["operator.read"])).toEqual({ canRead: true, canWrite: false, canApprove: false });
    expect(capabilities(["operator.read", "operator.write", "operator.approvals"]).canApprove).toBe(true);
  });
});

describe("notices of a run (S2-204)", () => {
  const notice = (seq: number, data: unknown, extra: object = {}) => ({ sessionKey: K, runId: "r1", seq, stream: "notice", data, ...extra });
  const delta = (text: string) => ({ sessionKey: K, runId: "r1", state: "delta", message: { role: "assistant", content: text } });
  it("shows a warning once, above the answer being written, and keeps it when the answer is done", () => {
    const m = new ChatModel(K);
    m.apply("chat", delta("Hel"));
    const warning = notice(3, { phase: "warning", message: "Model değişti." });
    expect(m.apply("agent", warning)).toBe(true);
    expect(m.apply("agent", warning)).toBe(false);
    m.apply("chat", { ...delta("Hello"), state: "final" });
    expect(m.lines.map((l) => [l.role, l.text, l.level])).toEqual([["notice", "Model değişti.", "warning"], ["assistant", "Hello", undefined]]);
  });
  it("does not start or end a run, and takes information too", () => {
    const m = new ChatModel(K);
    expect(m.apply("agent", notice(0, { phase: "info", message: "Note" }))).toBe(true);
    expect(m.activeRunId).toBeNull();
    expect(m.lines[0]).toMatchObject({ role: "notice", level: "info", state: "done" });
  });
  it("ignores other chats, other streams, other phases and empty texts", () => {
    const m = new ChatModel(K);
    const ok = { phase: "warning", message: "x" };
    for (const p of [notice(1, ok, { sessionKey: "agent:other:main" }), notice(1, ok, { stream: "tool" }), notice(1, { phase: "chat_error", message: "x" }), notice(1, { phase: "warning", message: " " }), notice(1, null)]) {
      expect(m.apply("agent", p)).toBe(false);
    }
    expect(m.lines).toEqual([]);
  });
});
