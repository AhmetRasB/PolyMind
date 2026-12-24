// S2-212: a lost connection does not end a dictation. The session is resumed and the missing audio is sent again.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const audio = vi.hoisted(() => ({ speak: undefined as undefined | ((samples: Float32Array) => void) }));
vi.mock("./talk/audio.ts", async (original) => ({
  ...(await original<typeof import("./talk/audio.ts")>()),
  RealtimeTalkMediaStreamMeter: class {
    start() {}
    stop() {}
  },
  RealtimeTalkPcmInputPump: class {
    start(_media: unknown, _context: unknown, onSamples: (samples: Float32Array) => void) {
      audio.speak = onSamples;
    }
    stop() {
      audio.speak = undefined;
    }
  },
}));
vi.mock("./talk/input.ts", () => ({
  RealtimeTalkInputOwner: class {
    open = async () => ({});
    stop() {}
    hasEchoCancellation = () => false;
  },
  describeRealtimeTalkInputError: () => "microphone error",
}));
// Node has no `Uint8Array.toBase64` yet, which browsers have.
vi.mock("../../lib/bytes-base64.ts", () => ({
  bytesToBase64: (bytes: Uint8Array) => Buffer.from(bytes).toString("base64"),
}));
vi.mock("../../app/settings.ts", () => ({ loadSettings: () => ({}) }));
vi.mock("../../lib/speech-playback.ts", () => ({
  GatewaySpeechPlayback: class {
    prepare() {}
    stop() {}
  },
}));

import type { GatewayBrowserClient } from "../../api/gateway.ts";
import { registerChatComposerEnglish } from "../../i18n/locales/en-chat-composer.ts";
import { ComposerDictationOwner } from "./composer-dictation.ts";
import { ComposerDictationSession } from "./composer-dictation-session.ts";

registerChatComposerEnglish();

type Listener = (frame: { event: string; payload: unknown }) => void;
const LOST = "Dictation stopped because the Gateway disconnected.";
const PROOF = "proof-1";

/** The dictation part of the server, with the rules of `feat_talk.rs`. */
class Server {
  audio: number[] = [];
  owner: Client | null = null;
  exists = false;
  resumes: unknown[] = [];
  closes: unknown[] = [];
  /** Runs instead of the normal answer, once. */
  intercept: ((method: string) => "lose-request" | "lose-answer" | undefined) | undefined;
}

class Client {
  connected = true;
  connectionGeneration = 1;
  listeners = new Set<Listener>();
  constructor(
    readonly server: Server,
    readonly gatewayUrl = "ws://127.0.0.1:4000",
  ) {}
  addEventListener(listener: Listener) {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }
  drop() {
    this.connected = false;
    this.connectionGeneration += 1;
  }
  emit(payload: object) {
    for (const listener of this.listeners) {
      listener({ event: "talk.event", payload: { transcriptionSessionId: "d1", ...payload } });
    }
  }
  request = vi.fn(async (method: string, params: Record<string, unknown> = {}) => {
    if (!this.connected) {
      throw new Error("gateway not connected");
    }
    const fault = this.server.intercept?.(method);
    if (fault === "lose-request") {
      this.drop();
      throw new Error("gateway closed (1006)");
    }
    const answer = this.answer(method, params);
    if (fault === "lose-answer") {
      this.drop();
      throw new Error("gateway closed (1006)");
    }
    return answer;
  });
  private answer(method: string, params: Record<string, unknown>) {
    const { server } = this;
    if (method === "talk.session.create") {
      server.exists = true;
      server.owner = this;
      return {
        sessionId: "d1",
        transcriptionSessionId: "d1",
        resumeToken: PROOF,
        resumeWithinMs: 60_000,
        audio: { inputEncoding: "g711_ulaw", inputSampleRateHz: 8000 },
      };
    }
    if (method === "talk.session.resume") {
      server.resumes.push(params);
      if (!server.exists || params.resumeToken !== PROOF) {
        throw new Error("unknown dictation session");
      }
      server.owner = this;
      return { ok: true, receivedBytes: server.audio.length };
    }
    if (!server.exists || server.owner !== this) {
      throw new Error("unknown dictation session");
    }
    if (method === "talk.session.appendAudio") {
      server.audio.push(...Buffer.from(params.audioBase64 as string, "base64"));
      return { ok: true };
    }
    server.closes.push(params);
    if (server.intercept?.("text") === undefined && !params.discard) {
      this.emit({ type: "transcript", final: true, text: `heard ${server.audio.length}` });
      this.emit({ type: "close", reason: "closed" });
    }
    return { ok: true };
  }
}

const asClient = (client: Client) => client as unknown as GatewayBrowserClient;
const part = (size: number, level: number) => new Float32Array(size).fill(level);
const settle = () => vi.advanceTimersByTimeAsync(0);
/** Loses the connection at the next call of `method`, before or after the server handled it. */
const faultAt = (server: Server, method: string, kind: "lose-request" | "lose-answer") => {
  server.intercept = (called) => {
    if (called !== method) {
      return undefined;
    }
    server.intercept = undefined;
    return kind;
  };
};

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal(
    "AudioContext",
    class {
      sampleRate = 8000;
      close = async () => undefined;
    },
  );
  vi.stubGlobal("document", new EventTarget());
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function dictate() {
  const server = new Server();
  const client = new Client(server);
  const onError = vi.fn();
  const session = new ComposerDictationSession(
    asClient(client),
    { onError, onReady: () => undefined, onTranscriptChange: () => undefined },
    { inputDeviceId: undefined },
  );
  await session.start();
  return { server, client, onError, session };
}

describe("a dictation whose connection is lost", () => {
  it.each(["lose-request", "lose-answer"] as const)("sends no audio twice and none too little (%s)", async (kind) => {
    const { server, client, onError, session } = await dictate();
    audio.speak!(part(100, 0.1));
    await settle();
    faultAt(server, "talk.session.appendAudio", kind);
    audio.speak!(part(50, 0.2));
    await settle();
    audio.speak!(part(25, 0.3)); // spoken while offline
    await vi.advanceTimersByTimeAsync(5_000);
    expect(server.resumes).toEqual([]);

    client.connected = true;
    await vi.advanceTimersByTimeAsync(1_000);
    audio.speak!(part(10, 0.4));
    await settle();
    expect(server.resumes).toEqual([{ sessionId: "d1", resumeToken: PROOF }]);
    const runs = server.audio.filter((byte, i) => byte !== server.audio[i - 1]);
    expect([server.audio.length, runs.length]).toEqual([185, 4]);

    await expect(session.finish(true)).resolves.toBe("heard 185");
    expect(onError).not.toHaveBeenCalled();
  });

  it("sends only the rest of a part the server has half of", async () => {
    const { server, client, session } = await dictate();
    client.drop();
    audio.speak!(part(100, 0.1));
    server.audio.push(...new Array<number>(40).fill(1));
    client.connected = true;
    await vi.advanceTimersByTimeAsync(1_000);
    expect(server.audio).toHaveLength(100);
    await expect(session.finish(true)).resolves.toBe("heard 100");
  });

  it("can be stopped while offline: the text comes after the reconnect", async () => {
    const { client, onError, session } = await dictate();
    client.drop();
    audio.speak!(part(80, 0.1));
    const text = session.finish(true);
    // longer than the usual wait for the last text
    await vi.advanceTimersByTimeAsync(30_000);
    client.connected = true;
    await vi.advanceTimersByTimeAsync(1_000);
    await expect(text).resolves.toBe("heard 80");
    expect(onError).not.toHaveBeenCalled();
  });

  it("is closed again when the text never arrived", async () => {
    const { server, client, onError, session } = await dictate();
    audio.speak!(part(80, 0.1));
    await settle();
    let closes = 0;
    server.intercept = (called) => {
      if (called === "talk.session.close") {
        closes += 1;
      }
      if (closes !== 1) {
        return undefined;
      }
      return called === "talk.session.close" || called === "text" ? "lose-answer" : undefined;
    };
    const text = session.finish(true);
    await settle();
    expect(client.connected).toBe(false);
    client.connected = true;
    await vi.advanceTimersByTimeAsync(1_000);
    await expect(text).resolves.toBe("heard 80");
    expect(server.closes).toHaveLength(2);
    expect(onError).not.toHaveBeenCalled();
  });

  it("keeps a text that did arrive, once", async () => {
    const { server, client, session } = await dictate();
    audio.speak!(part(80, 0.1));
    await settle();
    client.request.mockImplementationOnce(async () => {
      client.emit({ type: "transcript", final: true, text: "hello" });
      client.drop();
      throw new Error("gateway closed (1006)");
    });
    await expect(session.finish(true)).resolves.toBe("hello");
    expect(server.resumes).toEqual([]);
  });

  it("ends with a message when the server no longer has it", async () => {
    const { server, client, onError } = await dictate();
    client.drop();
    audio.speak!(part(80, 0.1));
    server.exists = false;
    client.connected = true;
    await vi.advanceTimersByTimeAsync(1_000);
    expect(onError.mock.calls).toEqual([[LOST, false]]);
    expect(server.resumes).toHaveLength(1);
  });

  it("ends with a message when the connection does not come back in time", async () => {
    const { client, onError, session } = await dictate();
    client.drop();
    audio.speak!(part(80, 0.1));
    const text = session.finish(true);
    await vi.advanceTimersByTimeAsync(59_000);
    expect(onError).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(2_000);
    await expect(text).resolves.toBe("");
    expect(onError.mock.calls).toEqual([[LOST, false]]);
  });

  it("stops trying when it is cancelled", async () => {
    const { server, client, onError, session } = await dictate();
    client.drop();
    audio.speak!(part(80, 0.1));
    await settle();
    await session.cancel();
    client.connected = true;
    await vi.advanceTimersByTimeAsync(70_000);
    expect(server.resumes).toEqual([]);
    expect(onError).not.toHaveBeenCalled();
  });
});

describe("the composer microphone", () => {
  async function record() {
    const server = new Server();
    const client = new Client(server);
    const onCommit = vi.fn(async () => true);
    const onError = vi.fn();
    const options = (next: Client, connected: boolean, draftKey = "draft") => ({
      client: asClient(next),
      sessionKey: "agent:main:main",
      draftKey,
      connected,
      enabled: true,
      realtimeTalkActive: false,
      onCommit,
      onError,
    });
    const owner = new ComposerDictationOwner(options(client, true));
    expect(owner.startDirect()).toBe(true);
    await vi.waitFor(() => expect(audio.speak).toBeTruthy());
    audio.speak!(part(100, 0.1));
    await settle();
    expect(owner.active).toBe(true);
    return { server, client, owner, options, onCommit, onError };
  }

  it("keeps recording over a reconnect of the same client", async () => {
    const t = await record();
    t.client.drop();
    t.owner.update(t.options(t.client, false));
    expect(t.owner.active).toBe(true);
    audio.speak!(part(4096, 0.2));
    t.client.connected = true;
    t.owner.update(t.options(t.client, true));
    await vi.advanceTimersByTimeAsync(1_000);
    expect(t.server.audio).toHaveLength(4196);
    await expect(t.owner.finishActive()).resolves.toBe(true);
    expect(t.onCommit).toHaveBeenCalledWith("heard 4196", true);
    expect(t.onError).not.toHaveBeenCalled();
    t.owner.dispose();
  });

  it("goes on over a new client of the same server", async () => {
    const t = await record();
    t.client.drop();
    t.owner.update(t.options(t.client, false));
    const next = new Client(t.server);
    t.owner.update(t.options(next, true));
    expect(t.owner.active).toBe(true);
    await vi.advanceTimersByTimeAsync(1_000);
    await expect(t.owner.finishActive()).resolves.toBe(true);
    expect(t.server.owner).toBe(next);
    expect(t.onCommit).toHaveBeenCalledWith("heard 100", true);
    expect(t.client.listeners.size + next.listeners.size).toBe(0);
    t.owner.dispose();
  });

  it("never gives the resume token to another server, and ends with another draft", async () => {
    const other = await record();
    const elsewhere = new Client(new Server(), "ws://127.0.0.1:5000");
    other.owner.update(other.options(elsewhere, true));
    expect(other.owner.active).toBe(false);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(elsewhere.request).not.toHaveBeenCalled();
    other.owner.dispose();

    const moved = await record();
    moved.owner.update(moved.options(moved.client, true, "another draft"));
    expect(moved.owner.active).toBe(false);
    moved.owner.dispose();
  });
});
