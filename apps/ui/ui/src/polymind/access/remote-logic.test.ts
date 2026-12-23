import { describe, expect, it } from "vitest";
import {
  type AuditEntry,
  type Confirmation,
  AUDIT_FILTERS,
  accountLabel,
  auditHead,
  CONFIRMATION_TIMEOUT_MS,
  auditGroup,
  codeDigits,
  confirmationText,
  countdownText,
  dangerousFlagApplies,
  deviceNameProblem,
  dialogConfirmation,
  distinctDeviceNames,
  exportFileName,
  filterAudit,
  isTerminalPairState,
  linkTone,
  liveConfirmations,
  looksLikeEmail,
  mergeAudit,
  msLeft,
  nextPollDelayMs,
  pairApproveName,
  pairOfferDead,
  remainingShare,
  remoteErrorCode,
  remoteRelayCode,
  removeConfirmation,
  scopePatch,
  upsertConfirmation,
} from "./remote-logic.ts";
import { applyConfirmationEvent } from "./remote-store.ts";
import { REMOTE_STRINGS, auditEventText, linkErrorText, methodLabel, remoteErrorText } from "./remote-strings.ts";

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
    expect(auditGroup("approval_confirm_closed")).toBe("approvals");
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

  it("a fresh newest page drops rows the desktop no longer has", () => {
    const loaded = [row(9, "connected"), row(8, "connected"), row(3, "paired")];
    // short page = the whole log (for example after the account was deleted): it replaces the list
    expect(auditHead(loaded, [], 100)).toEqual([]);
    expect(auditHead(loaded, [row(10, "revoked")], 100).map((r) => r.id)).toEqual([10]);
    // full page: rows it covers are replaced, older pages that were loaded stay
    const full = auditHead(loaded, [row(10, "revoked"), row(8, "disconnected")], 2);
    expect(full.map((r) => r.id)).toEqual([10, 8, 3]);
    expect(full.find((r) => r.id === 8)?.event).toBe("disconnected");
  });

  it("a full page keeps nothing newer than it that it did not return", () => {
    // row 9 vanished on the desktop; the page (ids 10 and 7) covers it, so it goes
    expect(auditHead([row(9, "connected"), row(5, "paired")], [row(10, "x"), row(7, "y")], 2).map((r) => r.id)).toEqual([10, 7, 5]);
  });

  it("words every audit event in both languages without raw keys", () => {
    for (const ev of ["connected", "disconnected", "method_denied", "rate_limited", "approval_resolved_remote", "approval_needs_confirm", "approval_confirmed", "approval_declined", "approval_confirm_expired", "approval_confirm_closed", "scope_changed", "paired", "revoked"]) {
      expect(auditEventText(ev, "polymind.x")).not.toMatch(/^ev_/);
    }
    expect(auditEventText("approval_confirm_closed", null)).toBe("dangerous action: the request ended without an answer here");
    // a readable group in the sentence; the raw method name is only in the row's tooltip
    expect(auditEventText("method_denied", "polymind.ide.file.write")).not.toContain("polymind.ide.file.write");
    expect(auditEventText("method_denied", "polymind.ide.file.write")).toContain(methodLabel("polymind.ide.file.write"));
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

describe("remote confirmation text (server sends detail: null for some tools)", () => {
  it("never throws and falls back from detail to summary to tool name", () => {
    const base = conf("a", 0);
    expect(confirmationText({ ...base, detail: null })).toBe(base.summary);
    expect(confirmationText({ ...base, detail: "   " })).toBe(base.summary);
    expect(confirmationText({ ...base, detail: null, summary: "" })).toBe(base.toolName);
    expect(confirmationText({ ...base, detail: "rm -rf build" })).toBe("rm -rf build");
    expect(() => confirmationText({ ...base, detail: undefined as unknown as null })).not.toThrow();
  });
});

describe("remote error text: codes never reach the user", () => {
  it("maps relay and REMOTE_* codes to sentences", () => {
    const relay = { code: "INVALID_REQUEST", message: "CODE_INVALID: wrong code", details: { code: "REMOTE_BAD_REQUEST", relayCode: "CODE_INVALID" } };
    expect(remoteRelayCode(relay)).toBe("CODE_INVALID");
    expect(remoteErrorText(relay)).toBe(REMOTE_STRINGS.siCodeWrong[0]);
    const unavailable = remoteErrorText({ details: { code: "REMOTE_UNAVAILABLE" }, message: "REMOTE_UNAVAILABLE" });
    expect(unavailable).not.toContain("REMOTE_");
    expect(remoteErrorText(new Error("socket hang up"))).toBe(REMOTE_STRINGS.errGeneric[0]);
    expect(remoteErrorText({ details: { code: "REMOTE_BAD_REQUEST" } }, { REMOTE_BAD_REQUEST: "renameInvalid" })).toBe(REMOTE_STRINGS.renameInvalid[0]);
    for (const code of ["LIMIT_REACHED", "DEVICE_REVOKED", "UNAUTHORIZED", "REPLACED", "SOMETHING_NEW"]) {
      expect(linkErrorText(code), code).not.toMatch(/[A-Z]{2,}_[A-Z]/);
    }
  });
});

describe("phone names", () => {
  it("rejects empty, too long and control characters", () => {
    expect(deviceNameProblem("  ")).toBe("empty");
    expect(deviceNameProblem("x".repeat(65))).toBe("long");
    expect(deviceNameProblem("x".repeat(64))).toBeNull();
    expect(deviceNameProblem("a\u0007b")).toBe("invalid");
    expect(deviceNameProblem("Ahmet'in iPhone'u")).toBeNull();
  });
  it("tells phones with the same name apart by pairing day, then by id", () => {
    const day = (ms: number | null | undefined) => (ms ? `d${Math.floor(ms / 86_400_000)}` : "");
    const dev = (id: string, name: string, createdMs: number) => ({ id, name, createdMs }) as never;
    const m = distinctDeviceNames([dev("aaaa1", "iPhone", 1), dev("bbbb2", "iPhone", 86_400_000 * 3), dev("cccc3", "Pixel", 0)], day);
    expect(m.get("cccc3")).toBe("Pixel");
    expect(m.get("aaaa1")).toBe("iPhone (d0)");
    expect(m.get("bbbb2")).toBe("iPhone (d3)");
    const same = distinctDeviceNames([dev("aaaa1", "iPhone", 10), dev("bbbb2", "iPhone", 20)], day);
    expect(same.get("aaaa1")).not.toBe(same.get("bbbb2"));
  });

  it("shows a pairing offer the desktop forgot as expired even though polling already stopped", () => {
    const base = { hasOffer: true, terminal: false, gone: false, deadlineMs: 10_000, leftMs: 5_000, state: "waiting" as const };
    expect(pairOfferDead(base)).toBe(false);
    expect(pairOfferDead({ ...base, terminal: true, gone: true })).toBe(true);
    expect(pairOfferDead({ ...base, leftMs: 0 })).toBe(true);
    expect(pairOfferDead({ ...base, leftMs: 0, state: "needs_approval" })).toBe(false);
    expect(pairOfferDead({ ...base, leftMs: 0, terminal: true })).toBe(false);
    expect(pairOfferDead({ ...base, hasOffer: false, gone: true })).toBe(false);
  });
});

describe("remote account and pairing name", () => {
  it("shows the account email but never the server's English placeholder", () => {
    expect(accountLabel({ label: "me@example.com", provider: "email" })).toBe("me@example.com");
    expect(accountLabel({ label: " dev@example.com ", provider: "github" })).toBe("dev@example.com");
    expect(accountLabel({ label: "GitHub account", provider: "github" })).toBeNull();
    expect(accountLabel({ label: "github ACCOUNT", provider: "github" })).toBeNull();
    expect(accountLabel({ label: "", provider: "github" })).toBeNull();
    expect(accountLabel({ label: "   ", provider: "email" })).toBeNull();
    expect(accountLabel(null)).toBeNull();
    expect(accountLabel({ provider: "github" })).toBeNull();
  });

  it("approves with the typed name, or the phone's own one", () => {
    expect(pairApproveName(null, "iPhone (Safari)")).toBe("iPhone (Safari)");
    expect(pairApproveName("  Work phone ", "iPhone")).toBe("Work phone");
    expect(pairApproveName("   ", "iPhone")).toBe("");
    expect(pairApproveName(null, null)).toBe("");
    expect(pairApproveName("Telefonum 📱", undefined)).toBe("Telefonum 📱");
  });
});
