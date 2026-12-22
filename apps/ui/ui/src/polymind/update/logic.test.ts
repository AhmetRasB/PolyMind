import { describe, expect, it } from "vitest";
import {
  CHECK_INTERVAL_MS,
  FIRST_CHECK_MS,
  RETRY_MS,
  clampPercent,
  formatBytes,
  nextCheckDelay,
  notesPreview,
  popupMode,
  runningBreakdown,
  showUpdateDot,
  type UpdateState,
} from "./logic.ts";

const base: UpdateState = {
  supported: true, current: "1.0.0", lastChecked: null, autoCheck: true, available: true, version: "1.1.0", notes: null,
  skippedVersion: null, snoozedUntil: null, notify: true, phase: "idle", installVersion: null, progress: null, error: null,
  checkError: null, running: { total: 0, chat: 0, council: 0, recording: 0, automation: 0 }, updated: null,
};

describe("nextCheckDelay", () => {
  it("checks 15 s after start, then every 6 hours", () => {
    expect(nextCheckDelay({ enabled: true, supported: true, lastRunAt: null, now: 1000 })).toBe(FIRST_CHECK_MS);
    expect(nextCheckDelay({ enabled: true, supported: true, lastRunAt: 1000, now: 1000 })).toBe(CHECK_INTERVAL_MS);
    expect(nextCheckDelay({ enabled: true, supported: true, lastRunAt: 1000, now: 1000 + CHECK_INTERVAL_MS + 5 })).toBe(0);
  });
  it("spaces out retries after a check that could not reach the server (no tight loop)", () => {
    const now = 1000 + CHECK_INTERVAL_MS + 5;
    expect(nextCheckDelay({ enabled: true, supported: true, lastRunAt: 1000, lastFailedAt: now, now })).toBe(RETRY_MS);
    expect(nextCheckDelay({ enabled: true, supported: true, lastRunAt: null, lastFailedAt: 0, now: 0 })).toBe(RETRY_MS);
    expect(nextCheckDelay({ enabled: true, supported: true, lastRunAt: 1000, lastFailedAt: 0, now: 1000 })).toBe(CHECK_INTERVAL_MS);
    expect(nextCheckDelay({ enabled: true, supported: true, lastRunAt: 0, lastFailedAt: 0, now: RETRY_MS + CHECK_INTERVAL_MS })).toBe(0);
  });
  it("never checks when switched off or without an updater (plain browser)", () => {
    expect(nextCheckDelay({ enabled: false, supported: true, lastRunAt: null, now: 0 })).toBeNull();
    expect(nextCheckDelay({ enabled: true, supported: false, lastRunAt: null, now: 0 })).toBeNull();
  });
});

describe("popupMode / showUpdateDot", () => {
  it("shows the available popup only when the server says notify (not skipped, not snoozed)", () => {
    expect(popupMode(base, false)).toBe("available");
    expect(popupMode({ ...base, notify: false, snoozedUntil: 5 }, false)).toBe("hidden");
    expect(popupMode({ ...base, notify: false, skippedVersion: "1.1.0" }, false)).toBe("hidden");
    expect(popupMode({ ...base, available: false, version: null }, false)).toBe("hidden");
    expect(popupMode(null, false)).toBe("hidden");
    expect(popupMode({ ...base, supported: false }, false)).toBe("hidden");
  });
  it("follows the install phases; failed/ready can be closed, downloading cannot", () => {
    expect(popupMode({ ...base, phase: "downloading" }, false)).toBe("downloading");
    expect(popupMode({ ...base, phase: "downloading" }, true)).toBe("hidden");
    expect(popupMode({ ...base, phase: "restarting" }, false)).toBe("restarting");
    expect(popupMode({ ...base, phase: "restarting" }, true)).toBe("hidden");
    expect(popupMode({ ...base, phase: "failed" }, false)).toBe("failed");
    expect(popupMode({ ...base, phase: "failed" }, true)).toBe("hidden");
    expect(popupMode({ ...base, phase: "ready" }, true)).toBe("hidden");
  });
  it("dot: an offered update or an installed one waiting for a restart; not when snoozed", () => {
    expect(showUpdateDot(base)).toBe(true);
    expect(showUpdateDot({ ...base, notify: false })).toBe(false);
    expect(showUpdateDot({ ...base, notify: false, phase: "ready" })).toBe(true);
    expect(showUpdateDot(null)).toBe(false);
  });
});

describe("notesPreview", () => {
  it("strips markdown markers, skips blanks and keeps the first lines", () => {
    const notes = "## What is new\n\n- **Faster** model switching\n- See [the docs](https://x.y/z)\n1. Third\n* Fourth\n- Fifth";
    expect(notesPreview(notes, 4)).toEqual(["Faster model switching", "See the docs", "Third", "Fourth"]);
  });
  it("cuts long lines and handles empty notes", () => {
    expect(notesPreview("a".repeat(300), 1, 20)[0]).toHaveLength(20);
    expect(notesPreview(null)).toEqual([]);
    expect(notesPreview("# Only a title")).toEqual(["Only a title"]);
    expect(notesPreview("  \n \n")).toEqual([]);
  });
});

describe("small helpers", () => {
  it("formats sizes", () => {
    expect(formatBytes(500)).toBe("1 KB");
    expect(formatBytes(3 * 1024 * 1024)).toBe("3.0 MB");
    expect(formatBytes(48 * 1024 * 1024)).toBe("48 MB");
    expect(formatBytes(2.4 * 1024 * 1024, true)).toBe("2,4 MB");
  });
  it("lists only the running kinds", () => {
    expect(runningBreakdown({ total: 3, chat: 2, council: 0, recording: 1, automation: 0 })).toEqual([
      { key: "chat", count: 2 },
      { key: "recording", count: 1 },
    ]);
  });
  it("clamps percent", () => {
    expect(clampPercent(null)).toBe(0);
    expect(clampPercent(140)).toBe(100);
    expect(clampPercent(33.4)).toBe(33);
  });
});
