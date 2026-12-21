import { describe, expect, it } from "vitest";
import {
  type AuditEntry,
  type Confirmation,
  AUDIT_FILTERS,
  CONFIRMATION_TIMEOUT_MS,
  auditGroup,
  codeDigits,
  countdownText,
  dangerousFlagApplies,
  dialogConfirmation,
  exportFileName,
  filterAudit,
  isTerminalPairState,
  linkTone,
  liveConfirmations,
  looksLikeEmail,
  mergeAudit,
  msLeft,
  nextPollDelayMs,
  remainingShare,
  remoteErrorCode,
  removeConfirmation,
  scopePatch,
  upsertConfirmation,
} from "./remote-logic.ts";
import { applyConfirmationEvent } from "./remote-store.ts";
import { REMOTE_STRINGS, auditEventText } from "./remote-strings.ts";

const conf = (id: string, requestedAtMs: number, expiresAtMs = requestedAtMs + CONFIRMATION_TIMEOUT_MS): Confirmation => ({
  approvalId: id,
  kind: "exec",
  deviceId: "d1",
  deviceName: "Pixel 8",
  decision: "allow-once",
  summary: "rm -rf build",
  detail: "rm -rf build",
  cwd: "/tmp/x",
  toolName: "bash",
  agentId: null,
  sessionKey: null,
  risk: "dangerous",
  requestedAtMs,
  expiresAtMs,
});

const row = (id: number, event: string, deviceId: string | null = "d1"): AuditEntry => ({ id, tsMs: id * 1000, deviceId, deviceName: deviceId ? "Pixel 8" : null, event, method: null, approvalId: null });

describe("remote countdowns", () => {
  it("never goes negative and rounds up to whole seconds", () => {
    expect(msLeft(1000, 5000)).toBe(0);
    expect(msLeft(5000, 1000)).toBe(4000);
    expect(countdownText(120_000)).toBe("2:00");
    expect(countdownText(119_001)).toBe("2:00");
    expect(countdownText(59_999)).toBe("1:00");
    expect(countdownText(61_000)).toBe("1:01");
    expect(countdownText(0)).toBe("0:00");
    expect(countdownText(-5)).toBe("0:00");
  });

  it("gives the share of the total still left", () => {
    expect(remainingShare(120_000, 0, 120_000)).toBe(1);
    expect(remainingShare(60_000, 0, 120_000)).toBe(0.5);
    expect(remainingShare(0, 10, 120_000)).toBe(0);
    expect(remainingShare(10, 0, 0)).toBe(0);
  });
});

describe("remote scopes", () => {
  it("only approve and full can use the dangerous flag", () => {
    expect(dangerousFlagApplies("read")).toBe(false);
    expect(dangerousFlagApplies("chat")).toBe(false);
    expect(dangerousFlagApplies("approve")).toBe(true);
    expect(dangerousFlagApplies("full")).toBe(true);
  });

  it("drops the flag when the new scope cannot approve, and leaves it unchanged otherwise", () => {
    expect(scopePatch("a", "chat", { approveDangerous: true })).toEqual({ id: "a", scope: "chat", approveDangerous: false });
    expect(scopePatch("a", "read", { approveDangerous: false })).toEqual({ id: "a", scope: "read" });
    expect(scopePatch("a", "full", { approveDangerous: true })).toEqual({ id: "a", scope: "full" });
    expect(scopePatch("a", "approve", { approveDangerous: false })).toEqual({ id: "a", scope: "approve" });
  });
});

describe("remote errors and inputs", () => {
  it("reads the stable code from error details", () => {
    expect(remoteErrorCode({ details: { code: "REMOTE_LIMIT_REACHED" }, code: "INVALID_REQUEST" })).toBe("REMOTE_LIMIT_REACHED");
    expect(remoteErrorCode({ code: "UNAVAILABLE" })).toBe("UNAVAILABLE");
    expect(remoteErrorCode(new Error("x"))).toBe("");
    expect(remoteErrorCode(null)).toBe("");
  });

  it("checks emails and one-time codes", () => {
    expect(looksLikeEmail("a@b.co")).toBe(true);
    expect(looksLikeEmail(" a@b.co ")).toBe(true);
    expect(looksLikeEmail("a@b")).toBe(false);
    expect(looksLikeEmail("a b@c.de")).toBe(false);
    expect(codeDigits("1234 5678")).toBe("12345678");
    expect(codeDigits("12-34-56-78")).toBe("12345678");
  });

  it("slows the poll after slow_down and never polls faster than once a second", () => {
    expect(nextPollDelayMs(5, false)).toBe(5000);
    expect(nextPollDelayMs(0, false)).toBe(1000);
    expect(nextPollDelayMs(null, false)).toBe(3000);
    expect(nextPollDelayMs(5, true)).toBe(10_000);
  });

  it("knows the pairing end states and the link tone", () => {
    expect(isTerminalPairState("waiting")).toBe(false);
    expect(isTerminalPairState("needs_approval")).toBe(false);
    expect(isTerminalPairState("approved")).toBe(true);
    expect(isTerminalPairState("expired")).toBe(true);
    expect(linkTone({ enabled: false, link: "connected" })).toBe("muted");
    expect(linkTone({ enabled: true, link: "connected" })).toBe("ok");
    expect(linkTone({ enabled: true, link: "connecting" })).toBe("warn");
    expect(linkTone({ enabled: true, link: "error" })).toBe("danger");
  });

  it("names the export file by local date", () => {
    expect(exportFileName(new Date(2026, 11, 22, 10).getTime())).toBe("polymind-account-export-20261222.json");
  });
});

describe("remote audit list", () => {
  it("groups events into the filters", () => {
    expect(auditGroup("connected")).toBe("connections");
    expect(auditGroup("approval_confirmed")).toBe("approvals");
    expect(auditGroup("method_denied")).toBe("denied");
    expect(auditGroup("rate_limited")).toBe("denied");
    expect(auditGroup("revoked")).toBe("changes");
    expect(auditGroup("something_new")).toBeNull();
    expect(AUDIT_FILTERS[0]).toBe("all");
  });

  it("filters by group and phone, and keeps unknown events under All only", () => {
    const rows = [row(1, "connected"), row(2, "method_denied", "d2"), row(3, "something_new"), row(4, "approval_resolved_remote", "d2")];
    expect(filterAudit(rows, "all", null).map((r) => r.id)).toEqual([1, 2, 3, 4]);
    expect(filterAudit(rows, "denied", null).map((r) => r.id)).toEqual([2]);
    expect(filterAudit(rows, "all", "d2").map((r) => r.id)).toEqual([2, 4]);
    expect(filterAudit(rows, "approvals", "d1")).toEqual([]);
  });

  it("merges pages newest first without duplicates", () => {
    const merged = mergeAudit([row(5, "connected"), row(4, "connected")], [row(4, "disconnected"), row(2, "paired"), row(6, "revoked")]);
    expect(merged.map((r) => r.id)).toEqual([6, 5, 4, 2]);
    expect(merged.find((r) => r.id === 4)?.event).toBe("disconnected");
  });

  it("words every audit event in both languages without raw keys", () => {
    for (const ev of ["connected", "disconnected", "method_denied", "rate_limited", "approval_resolved_remote", "approval_needs_confirm", "approval_confirmed", "approval_declined", "approval_confirm_expired", "scope_changed", "paired", "revoked"]) {
      expect(auditEventText(ev, "polymind.x")).not.toMatch(/^ev_/);
    }
    expect(auditEventText("method_denied", "polymind.ide.file.write")).toContain("polymind.ide.file.write");
  });
});

describe("desktop confirmations", () => {
  it("keeps the queue oldest first and replaces a repeated id", () => {
    let list: Confirmation[] = [];
    list = upsertConfirmation(list, conf("b", 200));
    list = upsertConfirmation(list, conf("a", 100));
    list = upsertConfirmation(list, conf("b", 200, 999_999));
    expect(list.map((c) => c.approvalId)).toEqual(["a", "b"]);
    expect(list[1]?.expiresAtMs).toBe(999_999);
    expect(removeConfirmation(list, "a").map((c) => c.approvalId)).toEqual(["b"]);
  });

  it("drops confirmations whose 2 minutes ran out", () => {
    const list = [conf("a", 0), conf("b", 60_000)];
    expect(liveConfirmations(list, 119_999).map((c) => c.approvalId)).toEqual(["a", "b"]);
    expect(liveConfirmations(list, 120_000).map((c) => c.approvalId)).toEqual(["b"]);
    expect(liveConfirmations(list, 200_000)).toEqual([]);
  });

  it("opens the oldest request that was not hidden", () => {
    const list = [conf("a", 0), conf("b", 10)];
    expect(dialogConfirmation(list, new Set())?.approvalId).toBe("a");
    expect(dialogConfirmation(list, new Set(["a"]))?.approvalId).toBe("b");
    expect(dialogConfirmation(list, new Set(["a", "b"]))).toBeNull();
  });

  it("applies the confirmation events: pending adds, every other state closes", () => {
    let list: Confirmation[] = [];
    list = applyConfirmationEvent(list, { approvalId: "a", state: "pending", confirmation: conf("a", 1) });
    expect(list).toHaveLength(1);
    list = applyConfirmationEvent(list, { approvalId: "a", state: "pending" });
    expect(list).toHaveLength(1);
    for (const state of ["confirmed", "declined", "expired", "closed"] as const) {
      expect(applyConfirmationEvent(list, { approvalId: "a", state })).toEqual([]);
    }
    expect(applyConfirmationEvent(list, { approvalId: "zzz", state: "closed" })).toHaveLength(1);
  });
});

describe("remote strings", () => {
  it("has both languages for every key, with the same {placeholders}", () => {
    const placeholders = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).toSorted();
    for (const [key, [en, tr]] of Object.entries(REMOTE_STRINGS)) {
      expect(en.trim(), key).not.toBe("");
      expect(tr.trim(), key).not.toBe("");
      expect(placeholders(tr), key).toEqual(placeholders(en));
    }
  });

  it("never names the company or shows billing words", () => {
    const text = JSON.stringify(REMOTE_STRINGS).toLowerCase();
    expect(text).not.toContain("tekl" + "as");
    for (const word of ["price", "billing", "credit card", "invoice", "subscription", "ücret", "fatura", "abonelik"]) {
      expect(text, word).not.toContain(word);
    }
  });
});
