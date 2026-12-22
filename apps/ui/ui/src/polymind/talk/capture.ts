// POLYMIND: microphone capture for the Talk page: MediaRecorder for the audio that is sent to the transcription
// model, an analyser for the level meter and the end-of-turn detector (see logic.ts).
import { initialVad, pickRecorderMime, rmsOf, stepVad, VAD_DEFAULTS, type VadConfig } from "./logic.ts";

export type CaptureEnd = "endOfTurn" | "manual" | "maxLength" | "noSpeech" | "cancelled";
export type CaptureResult = { blob: Blob | null; mime: string; heardSpeech: boolean; end: CaptureEnd };
export type Capture = { result: Promise<CaptureResult>; stop: () => void; cancel: () => void };
export type CaptureOptions = {
  /** End the turn by itself after a pause (continuous mode). Push to talk ends when the button is released. */
  autoEnd: boolean;
  silenceMs: number;
  onLevel: (level: number) => void;
  onSpeech?: () => void;
};

export class CaptureError extends Error {
  constructor(readonly code: "denied" | "missing" | "unsupported" | "failed", message: string) {
    super(message);
  }
}

/**
 * Test hook for browsers without a microphone (headless Chrome): when `window.__pmTalkFixture` holds a recorded clip,
 * the next capture "records" that clip instead of opening the microphone. Everything after the capture (upload,
 * transcription, chat, speech) is the real product path.
 */
export type TalkFixture = { base64: string; mime: string; delayMs?: number };

function takeFixture(): TalkFixture | undefined {
  const w = window as unknown as { __pmTalkFixture?: TalkFixture };
  const fixture = w.__pmTalkFixture;
  if (fixture) {
    delete w.__pmTalkFixture;
  }
  return fixture;
}

function fixtureCapture(fixture: TalkFixture, options: CaptureOptions): Capture {
  let finish!: (r: CaptureResult) => void;
  const result = new Promise<CaptureResult>((resolve) => {
    finish = resolve;
  });
  const bytes = Uint8Array.from(atob(fixture.base64), (c) => c.charCodeAt(0));
  let done = false;
  const end = (reason: CaptureEnd) => {
    if (done) {
      return;
    }
    done = true;
    window.clearTimeout(timer);
    options.onLevel(0);
    finish({ blob: reason === "cancelled" ? null : new Blob([bytes], { type: fixture.mime }), mime: fixture.mime, heardSpeech: reason !== "cancelled", end: reason });
  };
  options.onLevel(0.4);
  options.onSpeech?.();
  const timer = window.setTimeout(() => end(options.autoEnd ? "endOfTurn" : "manual"), fixture.delayMs ?? 700);
  return { result, stop: () => end("manual"), cancel: () => end("cancelled") };
}

export async function startCapture(options: CaptureOptions, cfg: Partial<VadConfig> = {}): Promise<Capture> {
  const fixture = takeFixture();
  if (fixture) {
    return fixtureCapture(fixture, options);
  }
  if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") {
    throw new CaptureError("unsupported", "recording is not supported");
  }
  let stream: MediaStream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
  } catch (error) {
    const name = error instanceof DOMException ? error.name : "";
    if (name === "NotAllowedError" || name === "SecurityError") {
      throw new CaptureError("denied", "microphone access was denied");
    }
    if (name === "NotFoundError" || name === "OverconstrainedError") {
      throw new CaptureError("missing", "no microphone found");
    }
    throw new CaptureError("failed", error instanceof Error ? error.message : String(error));
  }
  const mime = pickRecorderMime((m) => MediaRecorder.isTypeSupported(m));
  let recorder: MediaRecorder;
  let ctx: AudioContext;
  let analyser: AnalyserNode;
  try {
    recorder = mime ? new MediaRecorder(stream, { mimeType: mime }) : new MediaRecorder(stream);
    ctx = new AudioContext();
    analyser = ctx.createAnalyser();
    analyser.fftSize = 1024;
    ctx.createMediaStreamSource(stream).connect(analyser);
  } catch (error) {
    // Never leave the microphone on when the recorder could not be set up.
    stream.getTracks().forEach((track) => track.stop());
    throw new CaptureError("failed", error instanceof Error ? error.message : String(error));
  }
  // Safari creates the context suspended outside a click (the next turn of a continuous conversation): without
  // resume() the analyser reads silence and the turn would never be detected.
  if (ctx.state === "suspended") {
    void ctx.resume().catch(() => undefined);
  }
  const type = recorder.mimeType || mime || "audio/webm";
  const chunks: Blob[] = [];
  recorder.ondataavailable = (e) => {
    if (e.data.size > 0) {
      chunks.push(e.data);
    }
  };
  const buffer = new Float32Array(analyser.fftSize);
  const vadCfg: VadConfig = { ...VAD_DEFAULTS, silenceMs: options.silenceMs, ...cfg };
  let vad = initialVad();
  let reason: CaptureEnd = "manual";
  let finished = false;
  let stopRequested = false;
  let stopGuard: number | undefined;
  let resolveResult!: (r: CaptureResult) => void;
  const result = new Promise<CaptureResult>((resolve) => {
    resolveResult = resolve;
  });
  const TICK_MS = 60;
  const timer = window.setInterval(() => {
    if (stopRequested) {
      return;
    }
    analyser.getFloatTimeDomainData(buffer);
    const rms = rmsOf(buffer);
    options.onLevel(Math.min(1, rms * 6));
    const step = stepVad(vad, rms, TICK_MS, vadCfg);
    vad = step.state;
    if (step.event === "speech") {
      options.onSpeech?.();
    }
    if (step.event === "maxLength" || step.event === "noSpeech" || (step.event === "endOfTurn" && options.autoEnd)) {
      stop(step.event);
    }
  }, TICK_MS);
  const finish = () => {
    if (finished) {
      return;
    }
    finished = true;
    window.clearInterval(timer);
    window.clearTimeout(stopGuard);
    stream.getTracks().forEach((track) => track.stop());
    void ctx.close().catch(() => undefined);
    options.onLevel(0);
    resolveResult({ blob: reason === "cancelled" ? null : new Blob(chunks, { type }), mime: type, heardSpeech: vad.heardSpeech, end: reason });
  };
  recorder.onstop = finish;
  // A recorder that fails (device unplugged, encoder error) ends the capture with what was recorded so far.
  recorder.onerror = () => stop("manual");
  /** Asks the recorder to stop; the result comes with its `stop` event, after the last audio chunk was delivered.
   *  Only the first request counts (the detector keeps reporting the end of the turn on every tick), except that a
   *  later cancel still drops the recording. */
  function stop(why: CaptureEnd) {
    if (finished) {
      return;
    }
    if (stopRequested) {
      if (why === "cancelled") {
        reason = "cancelled";
      }
      return;
    }
    stopRequested = true;
    reason = why;
    window.clearInterval(timer);
    if (recorder.state === "inactive") {
      finish();
      return;
    }
    try {
      recorder.stop();
    } catch {
      finish();
      return;
    }
    // Some engines never fire `stop` after an error: do not hang the conversation.
    stopGuard = window.setTimeout(finish, 3000);
  }
  try {
    recorder.start(250);
  } catch (error) {
    stopRequested = true;
    reason = "cancelled";
    finish();
    throw new CaptureError("failed", error instanceof Error ? error.message : String(error));
  }
  return { result, stop: () => stop("manual"), cancel: () => stop("cancelled") };
}
