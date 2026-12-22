import { describe, expect, it } from "vitest";
import {
  applySegmentEvent,
  detectionToast,
  isBusyElsewhere,
  isSilent,
  isThisMeeting,
  levelPercent,
  permissionProblems,
  permissionsReady,
  sentence,
  stageKey,
  type PermReport,
  type RecStatus,
} from "./record-logic.ts";
import { RECORD_STRING_KEYS, RECORD_TR_KEYS } from "./record-i18n.ts";

const seg = (seq: number, text: string, startMs = seq * 1000) => ({ seq, text, startMs, speaker: "You" });

describe("level meter", () => {
  it("is empty for silence and full at 0 dB", () => {
    expect(levelPercent(0)).toBe(0);
    expect(levelPercent(undefined)).toBe(0);
    expect(levelPercent(1)).toBe(100);
    expect(levelPercent(0.001)).toBe(0);
  });
  it("is logarithmic: -30 dB is half", () => {
    expect(levelPercent(10 ** (-30 / 20))).toBe(50);
  });
  it("flags a live but silent source", () => {
    expect(isSilent({ rms: 0, peak: 0, live: true })).toBe(true);
    expect(isSilent({ rms: 0.1, peak: 0.4, live: true })).toBe(false);
    expect(isSilent({ rms: 0, peak: 0, live: false })).toBe(false);
  });
});

describe("live segments", () => {
  it("inserts at the server index and renumbers", () => {
    const r = applySegmentEvent([seg(0, "a"), seg(1, "c")], { index: 1, segment: seg(0, "b"), segmentCount: 3 });
    expect(r.reload).toBe(false);
    expect(r.segments.map((s) => s.text)).toEqual(["a", "b", "c"]);
    expect(r.segments.map((s) => s.seq)).toEqual([0, 1, 2]);
  });
  it("asks for a reload when an event was missed", () => {
    const r = applySegmentEvent([seg(0, "a")], { index: 3, segment: seg(0, "d"), segmentCount: 4 });
    expect(r.reload).toBe(true);
    expect(r.segments).toHaveLength(1);
  });
  it("asks for a reload instead of splicing a malformed event", () => {
    const base = [seg(0, "a")];
    const noIndex = applySegmentEvent(base, { index: Number(undefined), segment: seg(0, "b"), segmentCount: 2 });
    expect(noIndex.reload).toBe(true);
    const noSegment = applySegmentEvent(base, { index: 1, segment: undefined as never, segmentCount: 2 });
    expect(noSegment.reload).toBe(true);
    const noText = applySegmentEvent(base, { index: 1, segment: { seq: 1 } as never, segmentCount: 2 });
    expect(noText.reload).toBe(true);
    expect(noText.segments.map((s) => s.text)).toEqual(["a"]);
  });
});

describe("permissions", () => {
  const report = (mic: PermReport["mic"]["state"], system: PermReport["system"]["state"]): PermReport => ({
    platform: "macos",
    mic: { state: mic, hint: "mic hint" },
    system: { state: system, hint: "system hint" },
  });
  it("reports only denied permissions of the wanted sources", () => {
    expect(permissionProblems(report("denied", "denied"), true, false).map((p) => p.source)).toEqual(["mic"]);
    expect(permissionProblems(report("granted", "denied"), true, true).map((p) => p.source)).toEqual(["system"]);
    expect(permissionProblems(null, true, true)).toEqual([]);
  });
  it("treats not-asked-yet as ready (the OS asks on first use)", () => {
    expect(permissionsReady(report("undetermined", "undetermined"), true, true)).toBe(true);
    expect(permissionsReady(report("denied", "granted"), true, true)).toBe(false);
  });
});

describe("status helpers", () => {
  const st = (state: RecStatus["state"], meetingId?: string): RecStatus => ({ state, meetingId });
  it("knows whose recording it is", () => {
    expect(isThisMeeting(st("recording", "a"), "a")).toBe(true);
    expect(isThisMeeting(st("idle"), "a")).toBe(false);
    expect(isBusyElsewhere(st("paused", "b"), "a")).toBe(true);
    expect(isBusyElsewhere(st("idle"), "a")).toBe(false);
  });
  it("maps unknown stages to the first one", () => {
    expect(stageKey("saving")).toBe("saving");
    expect(stageKey(undefined)).toBe("stopping");
    expect(stageKey("weird")).toBe("stopping");
  });
  it("picks the first detection not yet shown", () => {
    const list = [
      { id: "zoom", app: "Zoom", kind: "process", detectedAt: 1, reason: "" },
      { id: "teams", app: "Teams", kind: "process", detectedAt: 1, reason: "" },
    ];
    expect(detectionToast(list, new Set(["zoom"]))?.id).toBe("teams");
    expect(detectionToast(list, new Set(["zoom", "teams"]))).toBeNull();
  });
});

describe("strings", () => {
  it("has a Turkish string for every English key and vice versa", () => {
    expect([...RECORD_TR_KEYS].sort()).toEqual([...RECORD_STRING_KEYS].sort());
  });
});

describe("sentence", () => {
  it("closes a reason with a full stop only when it has none", () => {
    expect(sentence("needs macOS 14.2 or newer (this Mac runs 13.6)")).toBe("needs macOS 14.2 or newer (this Mac runs 13.6).");
    expect(sentence("Bu Mac'te 13.6 var.")).toBe("Bu Mac'te 13.6 var.");
    expect(sentence("  ")).toBe("");
    expect(sentence(null)).toBe("");
  });
});
