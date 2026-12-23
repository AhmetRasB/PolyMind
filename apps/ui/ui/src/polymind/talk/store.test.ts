// POLYMIND: unit tests of the Talk store (settings saves, state reads, the conversation loop) with a fake gateway
// client and a fake microphone.
import { flush as solidFlush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../lib/gateway-methods.ts", () => ({ isGatewayMethodAdvertised: () => true }));
vi.mock("../../lib/format-error.ts", () => ({ formatUiError: (e: unknown) => (e instanceof Error ? e.message : String(e)) }));

type CaptureResult = { blob: Blob | null; mime: string; heardSpeech: boolean; end: string };
const captures: { resolve: (r: CaptureResult) => void }[] = [];
vi.mock("./capture.ts", () => ({
  CaptureError: class extends Error {
    constructor(
      readonly code: string,
      message: string,
    ) {
      super(message);
    }
  },
  startCapture: () => {
    let resolve!: (r: CaptureResult) => void;
    const result = new Promise<CaptureResult>((r) => {
      resolve = r;
    });
    captures.push({ resolve });
    return Promise.resolve({ result, stop: () => undefined, cancel: () => resolve({ blob: null, mime: "audio/webm", heardSpeech: false, end: "cancelled" }) });
  },
}));

type Frame = { event: string; payload: unknown };
type Handler = (method: string, params: Record<string, unknown>) => Promise<unknown>;

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const baseState = () => ({
  available: true,
  settings: { language: "en", voice: "", speed: 1, sttModel: "", ttsModel: "browser", autoSpeak: false, mode: "continuous", silenceMs: 1000, sessionKey: "", speechStyle: "" },
  stt: { models: [{ id: "groq/whisper", provider: "groq", model: "whisper", displayName: "Whisper", free: true, local: false, voices: [] }], auto: "groq/whisper", active: null, locked: [] },
  tts: { models: [], auto: null, active: null, locked: [] },
  wake: { enabled: false, supported: false, reason: "" },
});

let listeners: Set<(f: Frame) => void>;
let gatewayListeners: Set<(f: Frame) => void>;
let handler: Handler;
let calls: { method: string; params: Record<string, unknown> }[];

function fakeApp() {
  const client = {
    request: (method: string, params: Record<string, unknown>) => {
      calls.push({ method, params });
      return handler(method, params);
    },
    addEventListener: (h: (f: Frame) => void) => {
      listeners.add(h);
      return () => listeners.delete(h);
    },
  };
  return {
    gateway: {
      snapshot: { client, phase: "connected", hello: { features: { methods: [] }, policy: { maxPayload: 1024 * 1024 } } },
      subscribe: () => () => undefined,
      subscribeEvents: (h: (f: Frame) => void) => {
        gatewayListeners.add(h);
        return () => gatewayListeners.delete(h);
      },
    },
  };
}

const emit = (payload: unknown) => listeners.forEach((h) => h({ event: "chat", payload }));
const flush = async (n = 10) => {
  for (let i = 0; i < n; i += 1) {
    await Promise.resolve();
  }
  solidFlush();
};
const speech = (): CaptureResult => ({ blob: new Blob([new Uint8Array(4000)], { type: "audio/webm" }), mime: "audio/webm", heardSpeech: true, end: "endOfTurn" });

async function loadStore() {
  vi.resetModules();
  const store = await import("./store.ts");
  store.bindApp(fakeApp() as never);
  return store;
}

beforeEach(() => {
  listeners = new Set();
  gatewayListeners = new Set();
  calls = [];
  captures.length = 0;
  handler = async (method) => (method === "polymind.talk.state" ? baseState() : {});
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("settings", () => {
  it("reads the state again when another window saved the voice settings", async () => {
    const store = await loadStore();
    const reads = () => calls.filter((c) => c.method === "polymind.talk.state").length;
    const send = (payload: unknown) => gatewayListeners.forEach((h) => h({ event: "talk.event", payload }));
    send({ type: "settings" });
    await flush();
    expect(reads()).toBe(0); // the page was never opened
    await store.loadState();
    solidFlush();
    handler = async () => ({ ...baseState(), settings: { ...baseState().settings, voice: "Yelda" } });
    send({ type: "transcript" });
    await flush();
    expect(reads()).toBe(1);
    send({ type: "settings" });
    await flush();
    expect(reads()).toBe(2);
    expect(store.settings()?.voice).toBe("Yelda");
  });

  it("words every coded voice refusal itself", async () => {
    const store = await loadStore();
    for (const code of ["NOT_AUDIO", "BAD_AUDIO_DATA", "REALTIME_NOT_SUPPORTED", "TOO_MANY_DICTATIONS", "DICTATION_NOT_FOUND"]) {
      expect(store.errorText(Object.assign(new Error("server text"), { details: { code } })), code).not.toContain("server text");
    }
  });

  it("sends changes one after the other and keeps showing the unconfirmed one", async () => {
    const store = await loadStore();
    await store.loadState();
    const first = deferred<unknown>();
    let server = baseState().settings;
    handler = async (method, params) => {
      if (method === "polymind.talk.settings.set") {
        const patch = params.settings as Record<string, unknown>;
        if (patch.language === "tr") {
          await first.promise;
        }
        server = { ...server, ...patch };
        return { settings: server };
      }
      return { ...baseState(), settings: server };
    };
    const a = store.saveSettings({ language: "tr" });
    const b = store.saveSettings({ voice: "Yelda" });
    await flush();
    // The second change waits for the first one.
    expect(calls.filter((c) => c.method === "polymind.talk.settings.set").length).toBe(1);
    expect(store.settings()?.language).toBe("tr");
    expect(store.settings()?.voice).toBe("Yelda");
    first.resolve(undefined);
    await Promise.all([a, b]);
    expect(calls.filter((c) => c.method === "polymind.talk.settings.set").map((c) => c.params.settings)).toEqual([{ language: "tr" }, { voice: "Yelda" }]);
    expect(store.settings()?.language).toBe("tr");
    expect(store.settings()?.voice).toBe("Yelda");
  });

  it("puts a refused change back and says why", async () => {
    const store = await loadStore();
    await store.loadState();
    handler = async (method) => {
      if (method === "polymind.talk.settings.set") {
        throw new Error("x/y cannot be used for speech right now");
      }
      return baseState();
    };
    await store.saveSettings({ ttsModel: "x/y" });
    expect(store.settings()?.ttsModel).toBe("browser");
    expect(store.notice()?.tone).toBe("danger");
    expect(store.notice()?.text).toContain("cannot be used");
  });

  it("reads once more when a read is asked for during a running one", async () => {
    const store = await loadStore();
    const gate = deferred<unknown>();
    let reads = 0;
    handler = async (method) => {
      if (method === "polymind.talk.state") {
        reads += 1;
        if (reads === 1) {
          await gate.promise;
        }
      }
      return baseState();
    };
    const one = store.loadState();
    void store.loadState();
    void store.loadState(true);
    gate.resolve(undefined);
    await one;
    expect(reads).toBe(2);
    expect(calls.filter((c) => c.method === "polymind.talk.state").map((c) => c.params.refresh)).toEqual([false, true]);
    expect(store.loading()).toBe(false);
  });
});

describe("conversation", () => {
  it("transcribes, streams the answer into the transcript and listens again", async () => {
    const store = await loadStore();
    await store.loadState();
    handler = async (method, params) => {
      if (method === "polymind.talk.transcribe") {
        return { text: " Merhaba " };
      }
      if (method === "chat.send") {
        const runId = params.idempotencyKey;
        queueMicrotask(() => {
          emit({ runId: "other", state: "final", message: { text: "not mine" } });
          emit({ runId, state: "delta", message: { content: [{ type: "text", text: "Mer" }] } });
          emit({ runId, state: "final", message: { content: "Merhaba!" } });
        });
        return { runId, status: "started" };
      }
      return baseState();
    };
    store.startConversation();
    await flush();
    expect(store.phase()).toBe("listening");
    captures[0]!.resolve(speech());
    await vi.waitFor(() => expect(captures.length).toBe(2));
    expect(store.turns().map((t) => [t.role, t.text, t.pending])).toEqual([
      ["user", "Merhaba", false],
      ["assistant", "Merhaba!", false],
    ]);
    expect(store.phase()).toBe("listening");
    store.stopConversation();
    solidFlush();
    expect(store.phase()).toBe("idle");
    expect(store.isActive()).toBe(false);
  });

  it("does not send a recording that is larger than one frame may be", async () => {
    const store = await loadStore();
    await store.loadState();
    store.startConversation();
    await flush();
    captures[0]!.resolve({ ...speech(), blob: new Blob([new Uint8Array(1024 * 1024)], { type: "audio/webm" }) });
    await vi.waitFor(() => expect(store.isActive()).toBe(false));
    expect(calls.some((c) => c.method === "polymind.talk.transcribe")).toBe(false);
    expect(store.notice()?.tone).toBe("danger");
    expect(store.notice()?.text).toMatch(/too long/);
  });

  it("leaves no empty answer bubble when the chat refuses the message", async () => {
    const store = await loadStore();
    await store.loadState();
    handler = async (method) => {
      if (method === "polymind.talk.transcribe") {
        return { text: "hello" };
      }
      if (method === "chat.send") {
        throw new Error("session is busy");
      }
      return baseState();
    };
    store.startConversation();
    await flush();
    captures[0]!.resolve(speech());
    await vi.waitFor(() => expect(store.phase()).toBe("error"));
    expect(store.turns().map((t) => t.role)).toEqual(["user"]);
    expect(store.notice()?.text).toContain("session is busy");
    await vi.waitFor(() => expect(store.isActive()).toBe(false));
  });

  it("aborts the server run when interrupted while thinking, then listens again", async () => {
    const store = await loadStore();
    await store.loadState();
    let runId = "";
    handler = async (method, params) => {
      if (method === "polymind.talk.transcribe") {
        return { text: "tell me a story" };
      }
      if (method === "chat.send") {
        runId = String(params.idempotencyKey);
        return { runId, status: "started" };
      }
      return method === "polymind.talk.state" ? baseState() : {};
    };
    store.startConversation();
    await flush();
    captures[0]!.resolve(speech());
    await vi.waitFor(() => expect(store.phase()).toBe("thinking"));
    store.interrupt();
    await vi.waitFor(() => expect(captures.length).toBe(2));
    expect(calls.some((c) => c.method === "chat.abort" && c.params.runId === runId)).toBe(true);
    expect(store.notice()).toBeNull();
    // A late final of the interrupted run changes nothing.
    emit({ runId, state: "final", message: { text: "Once upon a time" } });
    expect(store.turns().filter((t) => t.role === "assistant").every((t) => t.text === "")).toBe(true);
    store.stopConversation();
  });

  it("treats a transcription without text as nothing heard", async () => {
    const store = await loadStore();
    await store.loadState();
    handler = async (method) => (method === "polymind.talk.transcribe" ? { empty: true } : baseState());
    store.startConversation("push");
    await flush();
    captures[0]!.resolve(speech());
    await vi.waitFor(() => expect(store.isActive()).toBe(false));
    expect(store.turns()).toEqual([]);
    expect(store.notice()?.tone).toBe("info");
    expect(store.phase()).toBe("idle");
  });

  it("stops and says so when the connection is lost", async () => {
    const store = await loadStore();
    await store.loadState();
    store.stopForLostConnection();
    solidFlush();
    expect(store.notice()).toBeNull(); // nothing was running
    store.startConversation();
    await flush();
    store.stopForLostConnection();
    solidFlush();
    expect(store.isActive()).toBe(false);
    expect(store.notice()?.tone).toBe("danger");
  });
});

describe("speech with a model", () => {
  it("continues in the browser voice from the piece the model could not say", async () => {
    const spoken: string[] = [];
    class Utterance {
      lang = "";
      rate = 1;
      voice: unknown = null;
      onend: (() => void) | null = null;
      onerror: (() => void) | null = null;
      constructor(readonly text: string) {}
    }
    vi.stubGlobal("SpeechSynthesisUtterance", Utterance);
    vi.stubGlobal("speechSynthesis", {
      getVoices: () => [],
      cancel: () => undefined,
      addEventListener: () => undefined,
      speak: (u: Utterance) => {
        spoken.push(u.text);
        queueMicrotask(() => u.onend?.());
      },
    });
    class FakeAudio {
      playbackRate = 1;
      private ended: (() => void) | undefined;
      addEventListener(type: string, fn: () => void) {
        if (type === "ended") {
          this.ended = fn;
        }
      }
      pause() {}
      play() {
        queueMicrotask(() => this.ended?.());
        return Promise.resolve();
      }
    }
    vi.stubGlobal("Audio", FakeAudio);
    vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:x");
    vi.spyOn(URL, "revokeObjectURL").mockReturnValue(undefined);

    const first = "A".repeat(200) + ".";
    const second = "B".repeat(200) + ".";
    const store = await loadStore();
    handler = async (method, params) => {
      if (method === "polymind.talk.state") {
        const st = baseState();
        st.settings.ttsModel = "gemini/tts";
        st.settings.autoSpeak = true;
        return st;
      }
      if (method === "polymind.talk.transcribe") {
        return { text: "read it" };
      }
      if (method === "chat.send") {
        const runId = params.idempotencyKey;
        queueMicrotask(() => emit({ runId, state: "final", message: { text: `${first} ${second}` } }));
        return { runId };
      }
      if (method === "talk.speak") {
        if (String(params.text).startsWith("B")) {
          throw new Error("quota reached");
        }
        return { audioBase64: btoa("abc"), mimeType: "audio/mpeg" };
      }
      return {};
    };
    await store.loadState();
    store.startConversation("push");
    await flush();
    captures[0]!.resolve(speech());
    await vi.waitFor(() => expect(store.isActive()).toBe(false));
    expect(spoken).toEqual([second]);
    expect(store.notice()?.tone).toBe("info");
    vi.unstubAllGlobals();
  });
});

describe("error texts", () => {
  it("shows transport and known server errors in plain words, not raw gateway English", async () => {
    const store = await loadStore();
    expect(store.errorText(new Error("gateway not connected"))).not.toMatch(/gateway/i);
    expect(store.errorText(new Error("gateway not connected"))).toMatch(/Polymind/);
    // a text nobody maps stays as it is
    expect(store.errorText(new Error("The speech model is busy."))).toBe("The speech model is busy.");
  });

  it("a failed state read shows the mapped text", async () => {
    const store = await loadStore();
    handler = async () => {
      throw new Error("gateway not connected");
    };
    await store.loadState();
    await flush();
    expect(store.loadError()).not.toMatch(/gateway not connected/);
  });
});

describe("voice test", () => {
  it("a second click in the same tick stops the test instead of starting another", async () => {
    const spoken: string[] = [];
    class Utterance {
      lang = "";
      rate = 1;
      voice: unknown = null;
      onend: (() => void) | null = null;
      onerror: (() => void) | null = null;
      constructor(readonly text: string) {}
    }
    const box: { current: Utterance | null } = { current: null };
    vi.stubGlobal("SpeechSynthesisUtterance", Utterance);
    vi.stubGlobal("speechSynthesis", {
      getVoices: () => [],
      cancel: () => queueMicrotask(() => box.current?.onerror?.()),
      addEventListener: () => undefined,
      speak: (u: Utterance) => {
        box.current = u;
        spoken.push(u.text);
      },
    });
    const store = await loadStore();
    await store.loadState();
    await flush();
    const a = store.testVoice();
    const b = store.testVoice();
    await b;
    await flush(20);
    box.current?.onend?.();
    await a;
    expect(spoken.length).toBeLessThanOrEqual(1);
    expect(store.testing()).toBe(false);
    vi.unstubAllGlobals();
  });
});

describe("server voice codes", () => {
  it("words them in the UI language instead of the server's English", async () => {
    const store = await loadStore();
    for (const code of ["MODEL_NOT_USABLE", "NOTHING_TO_SAY", "NO_STT_MODEL", "NO_TTS_MODEL", "NO_TTS_MODEL_FOR_LANGUAGE", "BROWSER_VOICE_SELECTED", "MEDIA_UNAVAILABLE", "RECORDING_TOO_LONG"]) {
      const text = store.errorText(Object.assign(new Error("raw server text"), { details: { code } }));
      expect(text, code).not.toContain("raw server text");
      expect(text.length, code).toBeGreaterThan(10);
    }
  });

  it.each([
    ["code", Object.assign(new Error("x"), { details: { code: "NO_SPEECH" } })],
    ["text", new Error("transcription failed (groq/whisper: no speech was found: the recording is silent)")],
  ])("a silent recording is nothing heard, not a failure (%s)", async (_how, error) => {
    const store = await loadStore();
    await store.loadState();
    handler = async (method) => {
      if (method === "polymind.talk.transcribe") {
        throw error;
      }
      return baseState();
    };
    store.startConversation();
    await flush();
    captures[0]!.resolve(speech());
    // the conversation goes on: the microphone opens again
    await vi.waitFor(() => expect(captures.length).toBe(2));
    expect(store.notice()?.tone).toBe("info");
    store.stopConversation();
  });
});
