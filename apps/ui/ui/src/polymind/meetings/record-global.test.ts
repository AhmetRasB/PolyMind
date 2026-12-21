import { describe, expect, it } from "vitest";
import { bannerVisible, liveElapsed } from "./record-global.tsx";

describe("global recording indicator", () => {
  it("counts up while recording and freezes while paused", () => {
    expect(liveElapsed({ state: "recording", elapsedMs: 5000 }, 1000, 3000)).toBe(7000);
    expect(liveElapsed({ state: "paused", elapsedMs: 5000 }, 1000, 3000)).toBe(5000);
    expect(liveElapsed({ state: "idle" }, 1000, 3000)).toBe(0);
    expect(liveElapsed(null, 1000, 3000)).toBe(0);
  });
  it("shows whenever a recording is active except on the Meetings page", () => {
    expect(bannerVisible({ state: "recording" }, false)).toBe(true);
    expect(bannerVisible({ state: "finalizing" }, false)).toBe(true);
    expect(bannerVisible({ state: "recording" }, true)).toBe(false);
    expect(bannerVisible({ state: "idle" }, false)).toBe(false);
    expect(bannerVisible(null, false)).toBe(false);
  });
});
