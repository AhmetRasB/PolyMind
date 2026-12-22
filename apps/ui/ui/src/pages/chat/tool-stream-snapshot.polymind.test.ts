import { describe, expect, it } from "vitest";
import type { ExecApprovalRequest } from "../../app/exec-approval.ts";
import { reconcileWaitingApprovalsFromSnapshot } from "./tool-stream-snapshot.ts";

const KEY = "agent:main:dashboard:abc";

const approval = (over: Partial<ExecApprovalRequest>): ExecApprovalRequest =>
  ({
    id: "ap-1",
    kind: "plugin",
    pluginId: "polymind",
    request: { sessionKey: KEY, agentId: "main", runId: "run-1", command: "Edit config.rs" },
    createdAtMs: 1,
    expiresAtMs: 2,
    ...over,
  }) as unknown as ExecApprovalRequest;

const host = () => ({
  sessionKey: KEY,
  assistantAgentId: "main",
  agentsList: null,
  hello: null,
  knownAgentRunIds: new Set<string>(),
  waitingApprovalStatuses: new Map(),
  waitingApprovalResolvedIds: new Set<string>(),
});

describe("waiting-for-approval after a reload (Polymind)", () => {
  it("rebuilds the waiting state from a pending Polymind edit approval with no known run", () => {
    const h = host();
    expect(reconcileWaitingApprovalsFromSnapshot(h as never, [approval({})])).toBe(true);
    expect([...h.waitingApprovalStatuses.keys()]).toEqual(["ap-1"]);
  });

  it("also covers exec approvals, and ignores other chats and resolved ones", () => {
    const h = host();
    reconcileWaitingApprovalsFromSnapshot(h as never, [approval({ kind: "exec", pluginId: null })]);
    expect(h.waitingApprovalStatuses.size).toBe(1);

    const other = host();
    reconcileWaitingApprovalsFromSnapshot(other as never, [
      approval({ request: { sessionKey: "agent:main:dashboard:zzz", agentId: "main", runId: "r" } as never }),
    ]);
    expect(other.waitingApprovalStatuses.size).toBe(0);

    const resolved = host();
    resolved.waitingApprovalResolvedIds.add("ap-1");
    reconcileWaitingApprovalsFromSnapshot(resolved as never, [approval({})]);
    expect(resolved.waitingApprovalStatuses.size).toBe(0);
  });
});
