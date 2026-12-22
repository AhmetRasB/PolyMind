import { describe, expect, it } from "vitest";
import {
  approvalDecisionOrder,
  approvalShortcutAllowed,
  approvalStillOpen,
  execRequestTitle,
} from "./exec-approval-gate.ts";

const open = {
  defaultPrevented: false,
  repeat: false,
  busy: false,
  deciding: false,
  connected: true,
  canDecide: true,
};

describe("expired approvals take no decision (S2-40)", () => {
  it("blocks the keyboard shortcut once the deadline has passed", () => {
    const approval = { expiresAtMs: 10_000 };
    expect(approvalShortcutAllowed({ ...open, approval }, 9_999)).toBe(true);
    expect(approvalShortcutAllowed({ ...open, approval }, 10_000)).toBe(false);
    expect(approvalShortcutAllowed({ ...open, approval }, 60_000)).toBe(false);
  });

  it("keeps the other guards", () => {
    const approval = { expiresAtMs: 10_000 };
    for (const key of ["defaultPrevented", "repeat", "busy", "deciding"] as const) {
      expect(approvalShortcutAllowed({ ...open, approval, [key]: true }, 1), key).toBe(false);
    }
    expect(approvalShortcutAllowed({ ...open, approval, connected: false }, 1)).toBe(false);
    expect(approvalShortcutAllowed({ ...open, approval, canDecide: false }, 1)).toBe(false);
    expect(approvalShortcutAllowed({ ...open, approval: null }, 1)).toBe(false);
  });

  it("treats a request with no deadline as open (the server closes it)", () => {
    expect(approvalStillOpen({ expiresAtMs: 0 }, 5)).toBe(true);
    expect(approvalStillOpen({}, 5)).toBe(true);
    expect(approvalStillOpen(undefined, 5)).toBe(false);
  });
});

describe("exec card title (S2-132)", () => {
  it("uses the server's title of a local install", () => {
    expect(execRequestTitle({ kind: "exec", request: { command: "brew install ollama", title: " Install Ollama " } })).toBe(
      "Install Ollama",
    );
    expect(execRequestTitle({ kind: "exec", request: { command: "ls" } })).toBeUndefined();
    expect(execRequestTitle({ kind: "exec", request: { command: "ls", title: "  " } })).toBeUndefined();
    expect(execRequestTitle({ kind: "plugin", request: { title: "Edit a.rs" } })).toBeUndefined();
  });
});

describe("approval button order (S2-39)", () => {
  it("is the same for every source order and leaves out what the request does not allow", () => {
    const want = ["deny", "allow-always", "allow-once"];
    expect(approvalDecisionOrder(["allow-once", "allow-always", "deny"])).toEqual(want);
    expect(approvalDecisionOrder(["deny", "allow-once", "allow-always"])).toEqual(want);
    // a dangerous card: no "Always allow"
    expect(approvalDecisionOrder(["allow-once", "deny"])).toEqual(["deny", "allow-once"]);
  });
});
