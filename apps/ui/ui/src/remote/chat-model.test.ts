import { describe, expect, it } from "vitest";
import { ChatModel, capabilities, linesFromHistory, parseApproval } from "./chat-model.ts";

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
