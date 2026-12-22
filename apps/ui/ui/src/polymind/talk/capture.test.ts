// POLYMIND: unit tests of the microphone capture with fake browser recording objects.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CaptureError, startCapture } from "./capture.ts";

class FakeRecorder {
  static last: FakeRecorder | undefined;
  static failOnStart = false;
  state: "inactive" | "recording" = "inactive";
  mimeType = "audio/webm";
  ondataavailable: ((e: { data: Blob }) => void) | null = null;
  onstop: ((e: Event) => void) | null = null;
  onerror: ((e: Event) => void) | null = null;
  stopCalls = 0;
  static isTypeSupported = (m: string) => m === "audio/webm";
  constructor() {
    FakeRecorder.last = this;
  }
  start() {
    if (FakeRecorder.failOnStart) {
      throw new Error("start failed");
    }
    this.state = "recording";
  }
  stop() {
    this.stopCalls += 1;
    this.state = "inactive";
  }
  /** What the browser does a little later: the last chunk, then `stop`. */
  flush(bytes: number) {
    this.ondataavailable?.({ data: new Blob([new Uint8Array(bytes)]) });
    this.onstop?.(new Event("stop"));
  }
}

let loud = 0;
const trackStop = vi.fn();

class FakeAudioContext {
  state = "running";
  createAnalyser() {
    return {
      fftSize: 1024,
      getFloatTimeDomainData: (buf: Float32Array) => buf.fill(loud),
    };
  }
  createMediaStreamSource() {
    return { connect: () => undefined };
  }
  close() {
    return Promise.resolve();
  }
  resume() {
    return Promise.resolve();
  }
}

beforeEach(() => {
  vi.useFakeTimers();
  loud = 0;
  trackStop.mockReset();
  FakeRecorder.failOnStart = false;
  const g = globalThis as Record<string, unknown>;
  g.window = globalThis;
  g.MediaRecorder = FakeRecorder;
  g.AudioContext = FakeAudioContext;
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: { mediaDevices: { getUserMedia: () => Promise.resolve({ getTracks: () => [{ stop: trackStop }] }) } },
  });
});

afterEach(() => {
  vi.useRealTimers();
});

const opts = { autoEnd: true, silenceMs: 300, onLevel: () => undefined };

describe("startCapture", () => {
  it("waits for the recorder's last chunk after the end of the turn", async () => {
    const capture = await startCapture(opts);
    const rec = FakeRecorder.last!;
    loud = 0.5;
    vi.advanceTimersByTime(120);
    loud = 0;
    // Far past the pause: the detector keeps reporting the end of the turn on every tick.
    vi.advanceTimersByTime(1500);
    expect(rec.stopCalls).toBe(1);
    let settled = false;
    void capture.result.then(() => (settled = true));
    await Promise.resolve();
    expect(settled).toBe(false);
    rec.flush(500);
    const r = await capture.result;
    expect(r.end).toBe("endOfTurn");
    expect(r.blob?.size).toBe(500);
    expect(r.heardSpeech).toBe(true);
    expect(trackStop).toHaveBeenCalled();
  });

  it("a cancel after a stop drops the recording", async () => {
    const capture = await startCapture({ ...opts, autoEnd: false });
    const rec = FakeRecorder.last!;
    capture.stop();
    capture.cancel();
    rec.flush(500);
    const r = await capture.result;
    expect(r.end).toBe("cancelled");
    expect(r.blob).toBeNull();
  });

  it("does not hang when the recorder never reports that it stopped", async () => {
    const capture = await startCapture({ ...opts, autoEnd: false });
    capture.stop();
    vi.advanceTimersByTime(3500);
    const r = await capture.result;
    expect(r.end).toBe("manual");
  });

  it("releases the microphone when recording cannot start", async () => {
    FakeRecorder.failOnStart = true;
    await expect(startCapture(opts)).rejects.toBeInstanceOf(CaptureError);
    expect(trackStop).toHaveBeenCalled();
  });
});
