import { afterEach, describe, expect, it, vi } from "vitest";
import {
  councilStatusKind,
  councilWhen,
  createRefreshThrottle,
  needsSetupNudge,
  healthView,
  jobStatusKind,
  jobTitle,
  kindKey,
  msUntilNextLocalDay,
  statusKey,
} from "./logic.ts";

describe("dashboard helpers", () => {
  it("maps every provider health the server sends", () => {
    expect(healthView("ok")).toEqual({ label: "healthOk", kind: "ok" });
    expect(healthView("auth_error").kind).toBe("danger");
    expect(healthView("rate_limited").label).toBe("healthRate");
  });
  it("does not crash on a health value this build does not know", () => {
    expect(healthView("melted")).toEqual({ label: "healthUnknown", kind: "muted" });
    expect(healthView(null).label).toBe("healthUnknown");
    expect(healthView("toString").label).toBe("healthUnknown");
  });
  it("translates known statuses and leaves others as sent", () => {
    expect(statusKey("succeeded")).toBe("st_succeeded");
    expect(statusKey("cancelled")).toBe("st_cancelled");
    expect(statusKey("paused")).toBeNull();
    expect(statusKey(undefined)).toBeNull();
  });
  it("picks badge kinds", () => {
    expect(jobStatusKind("queued")).toBe("running");
    expect(jobStatusKind("failed")).toBe("danger");
    expect(jobStatusKind("cancelled")).toBe("muted");
    expect(councilStatusKind("completed")).toBe("ok");
    expect(councilStatusKind("failed")).toBe("danger");
  });
  it("knows the studio kinds", () => {
    expect(kindKey("transcription")).toBe("k_transcription");
    expect(kindKey("3d")).toBeNull();
  });
});

describe("dashboard studio and council rows", () => {
  it("titles a transcription by its file name, not the whole input path", () => {
    expect(jobTitle("transcription", "/Users/a/Kayıtlar/toplantı 1.m4a")).toBe("toplantı 1.m4a");
    expect(jobTitle("transcription", "C:\\Users\\a\\rec.wav")).toBe("rec.wav");
    expect(jobTitle("image", "a cat / a dog")).toBe("a cat / a dog");
    expect(jobTitle("speech", "   ")).toBeNull();
    expect(jobTitle("image", null)).toBeNull();
  });
  it("reads the council report time and ignores anything else", () => {
    expect(councilWhen("2026-12-22_09-05-33")).toBe("2026-12-22 09:05");
    expect(councilWhen("")).toBe("");
    expect(councilWhen(42)).toBe("");
    expect(councilWhen("yesterday")).toBe("");
  });
});

describe("dashboard day rollover", () => {
  it("waits until the next local midnight", () => {
    const now = new Date(2026, 11, 22, 23, 59, 0);
    expect(msUntilNextLocalDay(now)).toBe(60_000);
    expect(msUntilNextLocalDay(new Date(2026, 11, 31, 12, 0, 0))).toBe(12 * 3_600_000);
  });
  it("never schedules a busy loop right at midnight", () => {
    expect(msUntilNextLocalDay(new Date(2026, 0, 1, 23, 59, 59, 999))).toBeGreaterThanOrEqual(1_000);
  });
});

describe("dashboard refresh throttle", () => {
  afterEach(() => {
    vi.useRealTimers();
  });
  it("coalesces a burst into one refresh after the quiet delay", () => {
    vi.useFakeTimers();
    const fn = vi.fn();
    const t = createRefreshThrottle(fn, 1000, 5000);
    t.poke();
    vi.advanceTimersByTime(500);
    t.poke();
    vi.advanceTimersByTime(999);
    expect(fn).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(fn).toHaveBeenCalledTimes(1);
  });
  it("still refreshes during an endless stream of events", () => {
    vi.useFakeTimers();
    const fn = vi.fn();
    const t = createRefreshThrottle(fn, 1000, 5000);
    for (let i = 0; i < 120; i += 1) {
      t.poke();
      vi.advanceTimersByTime(100);
    }
    // 12 s of events every 100 ms: one refresh per 5 s window instead of none
    expect(fn).toHaveBeenCalledTimes(2);
  });
  it("does nothing after dispose", () => {
    vi.useFakeTimers();
    const fn = vi.fn();
    const t = createRefreshThrottle(fn, 1000, 5000);
    t.poke();
    t.dispose();
    vi.advanceTimersByTime(10_000);
    expect(fn).not.toHaveBeenCalled();
  });
});

describe("dashboard counted texts", () => {
  it("uses the singular form for one", async () => {
    const { tdn } = await import("./strings.ts");
    expect(tdn("roundsN", 1)).toBe("1 round");
    expect(tdn("roundsN", 2)).toBe("2 rounds");
    expect(tdn("tokensN", 1500, { n: "1.5k" })).toBe("1.5k tokens");
    expect(tdn("tileProvidersAttention", 1)).toBe("1 needs attention");
    expect(tdn("tileErrors", 1)).toBe("1 failed");
  });
});

describe("setup nudge", () => {
  it("shows when no model is ready, even when sessions exist", () => {
    expect(needsSetupNudge({ freeModels: 0, healthy: 0 })).toBe(true);
    expect(needsSetupNudge({ freeModels: 3, healthy: 1 })).toBe(false);
    expect(needsSetupNudge({ freeModels: 0, healthy: 2 })).toBe(false);
    expect(needsSetupNudge(null)).toBe(false);
  });
});
