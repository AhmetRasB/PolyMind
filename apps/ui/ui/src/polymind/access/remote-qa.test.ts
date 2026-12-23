// QA pass re6: names that pose as others, a lost local connection, timeouts, the activity rows for the dangerous flag,
// and the Turkish wording of the card.
import { afterEach, describe, expect, it, vi } from "vitest";

let locale = "en";
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale }));

import { auditGroup, deviceNameProblem, distinctDeviceNames, isDisconnectedError } from "./remote-logic.ts";
import { RemoteTimeoutError, withTimeout } from "./remote-store.ts";
import { auditEventText, remoteErrorText, rs, sinceText } from "./remote-strings.ts";

afterEach(() => {
  vi.useRealTimers();
  locale = "en";
});

describe("phone names that pose as other names", () => {
  it("refuses bidi overrides, isolates and invisible spaces, and keeps emoji joiners", () => {
    for (const spoof of ["\u202Eenohp tseT", "Pix\u200Bel 8", "a\u2066b\u2069", "M\uFEFFac", "a\u200Fb"]) {
      expect(deviceNameProblem(spoof), JSON.stringify(spoof)).toBe("invalid");
    }
    expect(deviceNameProblem("a\tb")).toBe("invalid");
    expect(deviceNameProblem("👩\u200D💻 laptop")).toBeNull();
    expect(deviceNameProblem("📱".repeat(64)), "64 emoji are 64 characters").toBeNull();
  });

  it("tells same-day twins apart by the end of the id (ids that count up share their start)", () => {
    const day = () => "d";
    const m = distinctDeviceNames(
      [
        { id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1", name: "iPhone 15", createdMs: 1 },
        { id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2", name: "iPhone 15", createdMs: 2 },
      ],
      day,
    );
    expect(m.get("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1")).not.toBe(m.get("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"));
  });
});

describe("a lost local connection is not a remote-access problem", () => {
  it("recognises the gateway client's messages", () => {
    for (const m of ["not connected", "gateway not connected", "gateway closed (1006): ", "gateway client stopped", "gateway request aborted for x"]) {
      expect(isDisconnectedError(new Error(m)), m).toBe(true);
    }
    expect(isDisconnectedError(new Error("REMOTE_UNAVAILABLE: relay down"))).toBe(false);
    expect(remoteErrorText(new Error("gateway not connected"))).toBe(rs("errNotConnected"));
  });

  it("a call without an answer fails with a timeout the user can read", async () => {
    vi.useFakeTimers();
    const never = new Promise<never>(() => undefined);
    const p = withTimeout(never, 20_000, "polymind.remote.settings.set");
    const caught = p.catch((e: unknown) => e);
    await vi.advanceTimersByTimeAsync(20_000);
    const e = await caught;
    expect(e).toBeInstanceOf(RemoteTimeoutError);
    expect(remoteErrorText(e)).toBe(rs("errTimeout"));
    await expect(withTimeout(Promise.resolve(7), 1000, "x")).resolves.toBe(7);
  });
});

describe("activity rows and wording", () => {
  it("the dangerous flag has its own rows, under Changes", () => {
    expect(auditGroup("dangerous_allowed")).toBe("changes");
    expect(auditGroup("dangerous_blocked")).toBe("changes");
    expect(auditEventText("dangerous_allowed", null)).toBe(rs("ev_dangerous_allowed"));
    expect(auditEventText("dangerous_blocked", null)).not.toBe("dangerous_blocked");
  });

  it("a dangerous action a phone allowed by itself is not worded as a plain answer (S2-186)", () => {
    expect(auditGroup("approval_dangerous_remote")).toBe("approvals");
    expect(auditEventText("approval_dangerous_remote", null)).toBe("allowed a dangerous action without asking here");
    locale = "tr";
    expect(auditEventText("approval_dangerous_remote", null)).toBe("tehlikeli bir işleme burada sormadan izin verdi");
  });

  it("Turkish: no 'tarih' after a clock time, the pairing day is a label", () => {
    locale = "tr";
    const now = new Date(2026, 11, 22, 16, 54).getTime();
    expect(rs("linkSince", { t: sinceText(now - 60_000, now) })).toBe("16:53 itibarıyla bağlı.");
    expect(rs("phonePairedAt", { t: "13 Ara" })).toBe("eşleşme: 13 Ara");
    expect(rs("phonesCount", { online: 1, total: 2 }).endsWith(".")).toBe(true);
  });

  it("English: a clock time without a leading zero", () => {
    const now = new Date(2026, 11, 22, 16, 4).getTime();
    expect(sinceText(new Date(2026, 11, 22, 9, 5).getTime(), now)).not.toMatch(/^0/);
  });
});
