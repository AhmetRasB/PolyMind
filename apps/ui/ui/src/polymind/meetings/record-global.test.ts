import { describe, expect, it } from "vitest";
import { bannerVisible, isLinkError, liveElapsed, stopAlreadyDone } from "./record-global.tsx";

describe("global recording indicator", () => {
  it("counts up while recording and freezes while paused", () => {
    expect(liveElapsed({ state: "recording", elapsedMs: 5000 }, 1000, 3000)).toBe(7000);
    expect(liveElapsed({ state: "paused", elapsedMs: 5000 }, 1000, 3000)).toBe(5000);
    expect(liveElapsed({ state: "idle" }, 1000, 3000)).toBe(0);
    expect(liveElapsed(null, 1000, 3000)).toBe(0);
  });
  it("stops counting once the connection is lost", () => {
    // read at 1 s, lost at 2 s, now 60 s: only the second before the loss counts
    expect(liveElapsed({ state: "recording", elapsedMs: 5000 }, 1000, 60_000, 2000)).toBe(6000);
  });
  it("treats a stop that already happened as success and spots link failures", () => {
    expect(stopAlreadyDone({ details: { code: "RECORDING_FINISHING" }, message: "x" })).toBe(true);
    expect(stopAlreadyDone({ message: "the recording is already finishing" })).toBe(true);
    expect(stopAlreadyDone({ code: "NOT_RECORDING" })).toBe(true);
    expect(stopAlreadyDone(new Error("the microphone is blocked"))).toBe(false);
    expect(isLinkError(new Error("gateway closed (4000): inbound silence probe timeout"))).toBe(true);
    expect(isLinkError(new Error("gateway not connected"))).toBe(true);
    expect(isLinkError(new Error("the recording is already finishing"))).toBe(false);
  });
  it("shows whenever a recording is active except on the Meetings page", () => {
    expect(bannerVisible({ state: "recording" }, false)).toBe(true);
    expect(bannerVisible({ state: "finalizing" }, false)).toBe(true);
    expect(bannerVisible({ state: "recording" }, true)).toBe(false);
    expect(bannerVisible({ state: "idle" }, false)).toBe(false);
    expect(bannerVisible(null, false)).toBe(false);
  });
});
