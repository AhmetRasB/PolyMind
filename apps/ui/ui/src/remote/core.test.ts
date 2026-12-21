import { describe, expect, it, beforeAll } from "vitest";
import { loadProtoNode } from "../../remote-dev/fake-desktop.ts";
import { Backoff, ConnectionDriver, classifyCloseReason, classifyWsClose, isFatalClose, reduce, retryFloorMs, type ConnState } from "./reconnect.ts";
import { FrameLimiter, SendQueue } from "./send-queue.ts";
import { FrameType, b64u, fromB64u, fromHex, toHex, type ProtoModule } from "./proto.ts";

let proto: ProtoModule;
beforeAll(async () => {
  proto = (await loadProtoNode()) as unknown as ProtoModule;
});

describe("frames and chunking (WASM)", () => {
  it("round-trips a frame and rejects a bad version", () => {
    const sid = proto.randomSid();
    const bytes = proto.encodeFrame(FrameType.DATA, sid, new Uint8Array([1, 2, 3]));
    expect(bytes[0]).toBe(1);
    expect(bytes.length).toBe(18 + 3);
    const f = proto.decodeFrame(bytes);
    expect(f.type).toBe(FrameType.DATA);
    expect(Array.from(f.payload)).toEqual([1, 2, 3]);
    const bad = bytes.slice();
    bad[0] = 9;
    expect(() => proto.decodeFrame(bad)).toThrow(/FRAME_BAD_VERSION/);
    expect(() => proto.decodeFrame(bytes.slice(0, 10))).toThrow(/FRAME_TOO_SHORT/);
  });

  it("chunks at 60 KiB and reassembles exactly", () => {
    const sizes = [0, 1, 61_440, 61_441, 122_880, 5 * 1024 * 1024];
    for (const n of sizes) {
      const msg = new Uint8Array(n).map((_, i) => (i * 31) & 255);
      const recs = proto.chunkMessage(msg) as Uint8Array[];
      expect(recs.length).toBe(Math.max(1, Math.ceil(n / 61_440)));
      for (const r of recs) expect(r.length).toBeLessThanOrEqual(61_441);
      const re = new proto.Reassembler();
      let out: Uint8Array | undefined;
      recs.forEach((r, i) => {
        const got = re.push(r);
        if (i < recs.length - 1) expect(got).toBeUndefined();
        else out = got;
      });
      expect(out).toBeDefined();
      expect(out!.length).toBe(n);
      expect(out!.every((b, i) => b === ((i * 31) & 255))).toBe(true);
    }
  });

  it("refuses unknown tunnel flags and an overflowing reassembly", () => {
    const re = new proto.Reassembler();
    expect(() => re.push(new Uint8Array([0x02, 1]))).toThrow(/TUNNEL_BAD_FLAGS/);
    const small = new proto.Reassembler(100);
    expect(() => small.push(new Uint8Array([1, ...new Uint8Array(200)]))).toThrow();
  });

  it("base64url and hex helpers are canonical", () => {
    const b = crypto.getRandomValues(new Uint8Array(32));
    expect(fromB64u(b64u(b))).toEqual(b);
    expect(b64u(b)).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(fromHex(toHex(b))).toEqual(b);
    expect(() => fromHex("zz")).toThrow();
  });
});

describe("Backoff", () => {
  it("grows exponentially inside 1 s .. 60 s with jitter", () => {
    const lows = new Backoff(1000, 60000, () => 0);
    const highs = new Backoff(1000, 60000, () => 1);
    const lo = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(() => lows.next());
    const hi = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(() => highs.next());
    expect(lo[0]).toBe(1000);
    expect(hi[0]).toBeCloseTo(1200, 5);
    expect(lo[3]).toBeCloseTo(6400, 5);
    expect(hi[3]).toBeCloseTo(9600, 5);
    for (const d of [...lo, ...hi]) {
      expect(d).toBeGreaterThanOrEqual(1000);
      expect(d).toBeLessThanOrEqual(60000);
    }
    expect(hi[8]).toBe(60000);
    expect(lo[8]).toBeGreaterThanOrEqual(48000);
  });
  it("honours a floor and resets", () => {
    const b = new Backoff(1000, 60000, () => 0.5);
    expect(b.next(10_000)).toBe(10_000);
    b.reset();
    expect(b.attempt).toBe(0);
    expect(b.next()).toBe(1000);
  });
});

describe("close classification", () => {
  it("maps relay close codes and CLOSE bytes", () => {
    expect(classifyWsClose(4004)).toBe("revoked");
    expect(classifyWsClose(4003)).toBe("terms");
    expect(classifyWsClose(4010)).toBe("account-deleted");
    expect(classifyWsClose(1001)).toBe("going-away");
    expect(classifyWsClose(4008)).toBe("rate-limited");
    expect(classifyCloseReason(1)).toBe("revoked");
    expect(classifyCloseReason(3)).toBe("offline");
    expect(classifyCloseReason(6)).toBe("overloaded");
    expect(classifyCloseReason(200)).toBe("protocol");
    expect(isFatalClose("revoked")).toBe(true);
    expect(isFatalClose("offline")).toBe(false);
    expect(retryFloorMs("rate-limited")).toBeGreaterThan(retryFloorMs("overloaded"));
  });
});

type Ev = Parameters<typeof reduce>[1];
describe("reconnect state machine", () => {
  const run = (events: Ev[], backoff = new Backoff(1000, 60000, () => 0.5)) => {
    let s: ConnState = { tag: "idle" };
    const effects: string[] = [];
    for (const ev of events) {
      const [n, e] = reduce(s, ev, backoff);
      s = n;
      effects.push(e.do);
    }
    return { s, effects, backoff };
  };

  it("start connects, open then close schedules a retry, timer reconnects", () => {
    const r = run([{ type: "start" }, { type: "opened" }, { type: "closed", kind: "network" }, { type: "timer" }]);
    expect(r.effects).toEqual(["connect", "none", "schedule", "connect"]);
    expect(r.s.tag).toBe("connecting");
  });

  it("repeated failures back off, a successful session resets the counter", () => {
    const b = new Backoff(1000, 60000, () => 0.5);
    let s: ConnState = { tag: "idle" };
    const delays: number[] = [];
    const feed = (ev: Ev) => {
      const [n, e] = reduce(s, ev, b);
      s = n;
      if (e.do === "schedule") delays.push(e.ms);
    };
    feed({ type: "start" });
    for (let i = 0; i < 4; i++) {
      feed({ type: "closed", kind: "network" });
      feed({ type: "timer" });
    }
    expect(delays).toEqual([1000, 2000, 4000, 8000]);
    feed({ type: "opened" });
    feed({ type: "established" });
    expect(b.attempt).toBe(0);
    feed({ type: "closed", kind: "network" });
    expect(delays[4]).toBe(1000);
  });

  it("offline desktop and rate limits wait at least their floor", () => {
    const off = run([{ type: "start" }, { type: "closed", kind: "offline" }]);
    expect(off.s).toMatchObject({ tag: "backoff", reason: "offline" });
    expect((off.s as { delayMs: number }).delayMs).toBeGreaterThanOrEqual(5000);
    const rl = run([{ type: "start" }, { type: "closed", kind: "rate-limited" }]);
    expect((rl.s as { delayMs: number }).delayMs).toBeGreaterThanOrEqual(10000);
  });

  it("revoked, unauthorized, terms and deleted accounts are fatal (no retry), start resumes", () => {
    for (const kind of ["revoked", "unauthorized", "terms", "account-deleted"] as const) {
      const r = run([{ type: "start" }, { type: "opened" }, { type: "closed", kind }, { type: "timer" }]);
      expect(r.s).toEqual({ tag: "fatal", reason: kind });
      expect(r.effects[3]).toBe("none");
    }
    const again = run([{ type: "start" }, { type: "closed", kind: "revoked" }, { type: "start" }]);
    expect(again.s.tag).toBe("connecting");
  });

  it("wake probes an open link and reconnects at once from a stale backoff", () => {
    const open = run([{ type: "start" }, { type: "opened" }, { type: "wake" }]);
    expect(open.effects[2]).toBe("probe");
    expect(open.s.tag).toBe("open");
    const waiting = run([{ type: "start" }, { type: "closed", kind: "network" }, { type: "wake" }]);
    expect(waiting.effects[2]).toBe("connect");
    expect(waiting.s.tag).toBe("connecting");
    const limited = run([{ type: "start" }, { type: "closed", kind: "rate-limited" }, { type: "wake" }]);
    expect(limited.s.tag).toBe("backoff");
  });

  it("stop returns to idle and ignores late closes", () => {
    const r = run([{ type: "start" }, { type: "opened" }, { type: "stop" }, { type: "closed", kind: "network" }, { type: "timer" }]);
    expect(r.s.tag).toBe("idle");
    expect(r.effects[2]).toBe("close-socket");
  });

  it("driver runs timers", async () => {
    const calls: string[] = [];
    const d = new ConnectionDriver({ connect: () => calls.push("connect"), closeSocket: () => {}, probe: () => {}, onState: () => {} }, new Backoff(5, 20, () => 0.5));
    d.dispatch({ type: "start" });
    d.dispatch({ type: "closed", kind: "network" });
    await new Promise((r) => setTimeout(r, 60));
    expect(calls.length).toBe(2);
    d.dispatch({ type: "stop" });
  });
});

describe("send queue and limiter", () => {
  it("caps queued bytes but always admits a lone message", () => {
    const q = new SendQueue(1000);
    expect(q.enqueue(new Uint8Array(5000))).toBe(true);
    expect(q.enqueue(new Uint8Array(1))).toBe(false);
    const seal = (m: Uint8Array) => [m.slice(0, 10), m.slice(10)];
    expect(q.peek(seal)!.length).toBe(10);
    q.sent();
    expect(q.pendingBytes).toBe(5000);
    expect(q.peek(seal)!.length).toBe(4990);
    q.sent();
    expect(q.pendingBytes).toBe(0);
    expect(q.length).toBe(0);
    expect(q.enqueue(new Uint8Array(600))).toBe(true);
    expect(q.enqueue(new Uint8Array(300))).toBe(true);
    expect(q.enqueue(new Uint8Array(200))).toBe(false);
  });
  it("seals lazily and in order", () => {
    const q = new SendQueue();
    const order: number[] = [];
    q.enqueue(new Uint8Array([1]));
    q.enqueue(new Uint8Array([2]));
    const seal = (m: Uint8Array) => (order.push(m[0]!), [m]);
    q.peek(seal);
    q.peek(seal);
    expect(order).toEqual([1]);
    q.sent();
    q.peek(seal);
    expect(order).toEqual([1, 2]);
  });
  it("token bucket paces below the relay's 20 frames/s", () => {
    const l = new FrameLimiter(15, 40, 0);
    let t = 0;
    for (let i = 0; i < 40; i++) expect(l.take(t)).toBe(0);
    const wait = l.take(t);
    expect(wait).toBeGreaterThan(0);
    expect(wait).toBeLessThanOrEqual(67);
    t += 1000;
    let n = 0;
    while (l.take(t) === 0) n++;
    expect(n).toBeGreaterThanOrEqual(14);
    expect(n).toBeLessThanOrEqual(16);
  });
});
