// One authenticated relay WebSocket (role=phone): HELLO -> AUTH, binary frames, PING/PONG, liveness probe.
// Frame bytes are parsed and built by the Rust code (WASM), never by hand here.
import { classifyWsClose, type CloseKind } from "./reconnect.ts";
import { FrameType, fromHex, type ProtoModule } from "./proto.ts";

export interface WsLike {
  binaryType: string;
  readyState: number;
  bufferedAmount: number;
  send(data: Uint8Array): void;
  close(code?: number, reason?: string): void;
  onopen: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onclose: ((ev: { code: number; reason: string }) => void) | null;
  onerror: ((ev: unknown) => void) | null;
}
export type WsFactory = (url: string) => WsLike;

export const defaultWsFactory: WsFactory = (url) => new WebSocket(url) as unknown as WsLike;

export type RxFrame = { type: number; sid: Uint8Array; payload: Uint8Array };

export class RelayConnectError extends Error {
  constructor(
    readonly kind: CloseKind,
    readonly wsCode: number,
    message: string,
  ) {
    super(message);
    this.name = "RelayConnectError";
  }
}

export const PONG_DEADLINE_MS = 10_000;
export const IDLE_TIMEOUT_MS = 90_000;
export const AUTH_TIMEOUT_MS = 20_000;

export type RelayConnectionOptions = {
  proto: ProtoModule;
  url: string;
  deviceId: string; // 32 hex
  ed25519Seed: Uint8Array;
  wsFactory?: WsFactory;
  now?: () => number;
};

export class RelayConnection {
  onFrame: (f: RxFrame) => void = () => {};
  onClose: (info: { kind: CloseKind; code: number; reason: string }) => void = () => {};
  lastRx: number;
  closed = false;
  /** Why it closed. Kept so an owner that installs its handlers after the close happened can still learn about it. */
  closeInfo: { kind: CloseKind; code: number; reason: string } | null = null;
  private idleTimer: ReturnType<typeof setTimeout> | undefined;
  private pongTimer: ReturnType<typeof setTimeout> | undefined;
  private pongWaiters: Array<(ok: boolean) => void> = [];
  private pingPayload: Uint8Array | null = null;

  private constructor(
    private readonly proto: ProtoModule,
    readonly ws: WsLike,
    private readonly now: () => number,
  ) {
    this.lastRx = now();
  }

  /** Connect, authenticate, resolve when the relay confirmed AUTH. Rejects with RelayConnectError. */
  static open(o: RelayConnectionOptions): Promise<RelayConnection> {
    const now = o.now ?? Date.now;
    const factory = o.wsFactory ?? defaultWsFactory;
    return new Promise<RelayConnection>((resolve, reject) => {
      let ws: WsLike;
      try {
        ws = factory(o.url);
      } catch {
        reject(new RelayConnectError("network", 0, "websocket constructor failed"));
        return;
      }
      ws.binaryType = "arraybuffer";
      const conn = new RelayConnection(o.proto, ws, now);
      let phase: "hello" | "auth" | "done" = "hello";
      const fail = (kind: CloseKind, code: number, msg: string) => {
        if (phase === "done") return;
        phase = "done";
        clearTimeout(timer);
        ws.onmessage = ws.onclose = ws.onerror = ws.onopen = null;
        try {
          ws.close(1000);
        } catch {
          /* already closed */
        }
        reject(new RelayConnectError(kind, code, msg));
      };
      const timer = setTimeout(() => fail("timeout", 0, "relay handshake timed out"), AUTH_TIMEOUT_MS);
      ws.onerror = () => fail("network", 0, "relay socket error");
      ws.onclose = (ev) => fail(classifyWsClose(ev.code), ev.code, ev.reason || "closed");
      ws.onmessage = (ev) => {
        if (!(ev.data instanceof ArrayBuffer)) return fail("protocol", 4000, "text frame from relay");
        let f;
        try {
          f = o.proto.decodeFrame(new Uint8Array(ev.data));
        } catch {
          return fail("protocol", 4000, "bad frame from relay");
        }
        const type = f.type;
        const payload = f.payload;
        f.free();
        if (phase === "hello" && type === FrameType.HELLO) {
          try {
            const key = o.proto.DeviceSigningKey.fromSeed(o.ed25519Seed);
            const sig = key.signHello("phone", payload);
            key.free();
            const auth = new Uint8Array(16 + sig.length);
            auth.set(fromHex(o.deviceId), 0);
            auth.set(sig, 16);
            ws.send(o.proto.encodeFrame(FrameType.AUTH, new Uint8Array(16), auth));
            phase = "auth";
          } catch {
            fail("protocol", 4000, "could not sign the relay challenge");
          }
        } else if (phase === "auth" && type === FrameType.AUTH && payload.length === 1 && payload[0] === 1) {
          phase = "done";
          clearTimeout(timer);
          conn.attach();
          resolve(conn);
        } else if (type === FrameType.PING) {
          ws.send(o.proto.encodeFrame(FrameType.PONG, new Uint8Array(16), payload));
        } else {
          fail("protocol", 4000, "unexpected frame during relay handshake");
        }
      };
    });
  }

  private attach(): void {
    const { ws } = this;
    ws.onerror = () => {
      /* followed by close */
    };
    ws.onclose = (ev) => this.finish(classifyWsClose(ev.code), ev.code, ev.reason || "");
    ws.onmessage = (ev) => {
      if (this.closed) return;
      this.lastRx = this.now();
      this.armIdle();
      if (!(ev.data instanceof ArrayBuffer)) return this.fail("protocol", 4000, "text frame from relay");
      let type: number;
      let sid: Uint8Array;
      let payload: Uint8Array;
      try {
        const f = this.proto.decodeFrame(new Uint8Array(ev.data));
        type = f.type;
        sid = f.sid;
        payload = f.payload;
        f.free();
      } catch {
        return this.fail("protocol", 4000, "bad frame from relay");
      }
      if (type === FrameType.PING) {
        this.send(FrameType.PONG, new Uint8Array(16), payload);
        return;
      }
      if (type === FrameType.PONG) {
        if (this.pingPayload && payload.length === this.pingPayload.length && payload.every((b, i) => b === this.pingPayload![i])) {
          this.settlePong(true);
        }
        return;
      }
      this.onFrame({ type, sid, payload });
    };
    this.armIdle();
  }

  private armIdle(): void {
    clearTimeout(this.idleTimer);
    this.idleTimer = setTimeout(() => this.fail("timeout", 4002, "no frame from the relay for 90 s"), IDLE_TIMEOUT_MS);
  }

  send(type: number, sid: Uint8Array, payload: Uint8Array): void {
    if (this.closed) return;
    this.ws.send(this.proto.encodeFrame(type, sid, payload));
  }

  /** Ping the relay; resolves true when the echo arrives within the deadline (used after wake and on network change). */
  probe(deadlineMs = PONG_DEADLINE_MS): Promise<boolean> {
    if (this.closed) return Promise.resolve(false);
    return new Promise<boolean>((resolve) => {
      this.pongWaiters.push(resolve);
      if (!this.pingPayload) {
        this.pingPayload = this.proto.randomSid().slice(0, 8);
        this.send(FrameType.PING, new Uint8Array(16), this.pingPayload);
        this.pongTimer = setTimeout(() => this.settlePong(false), deadlineMs);
      }
    });
  }

  private settlePong(ok: boolean): void {
    clearTimeout(this.pongTimer);
    this.pingPayload = null;
    const waiters = this.pongWaiters;
    this.pongWaiters = [];
    for (const w of waiters) w(ok);
    if (!ok) this.fail("network", 4002, "relay did not answer the ping");
  }

  private fail(kind: CloseKind, code: number, reason: string): void {
    if (this.closed) return;
    try {
      this.ws.close(code >= 4000 && code < 5000 ? 1000 : code, reason.slice(0, 100));
    } catch {
      /* ignore */
    }
    this.finish(kind, code, reason);
  }

  private finish(kind: CloseKind, code: number, reason: string): void {
    if (this.closed) return;
    this.closed = true;
    this.closeInfo = { kind, code, reason };
    clearTimeout(this.idleTimer);
    clearTimeout(this.pongTimer);
    for (const w of this.pongWaiters) w(false);
    this.pongWaiters = [];
    this.ws.onmessage = this.ws.onclose = this.ws.onerror = null;
    this.onClose({ kind, code, reason });
  }

  close(code = 1000, reason = ""): void {
    if (this.closed) return;
    try {
      this.ws.close(code, reason);
    } catch {
      /* ignore */
    }
    this.finish("local", code, reason);
  }
}
