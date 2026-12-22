// RemoteSocket: a WebSocket-shaped object (EventTarget with open/message/close/error, send, close, readyState) that carries
// the unchanged gateway v4 JSON text frames through the relay inside a Noise IK session.
//
// One RemoteSocket is ONE gateway connection: one relay socket, one Noise session. When it dies it closes, exactly like a
// network WebSocket would, and whoever owns it (the UI's gateway client or GatewaySession in gateway-lite.ts) opens a new one;
// that is a fresh IK handshake and a fresh gateway `connect.challenge`/`connect`. Transparent re-keying below the gateway
// protocol would be wrong: the server-side connection state would be gone anyway.
//
// Reconnect policy lives in `reconnect.ts` (1 s to 60 s backoff with jitter); this class never retries by itself.
import { RelayConnection, RelayConnectError, defaultWsFactory, type RxFrame, type WsFactory } from "./relay-connection.ts";
import { runInitiatorHandshake, hexToId } from "./noise-bridge.ts";
import { FrameType, loadProto, type ProtoModule, type ProtoSession } from "./proto.ts";
import { classifyCloseReason, type CloseKind } from "./reconnect.ts";
import { FrameLimiter, SendQueue, SEND_QUEUE_LIMIT } from "./send-queue.ts";

export type RemoteTarget = {
  relayWsUrl: string;
  deviceId: string; // this phone, 32 hex
  ed25519Seed: Uint8Array;
  x25519Private: Uint8Array;
  desktopId: string; // 32 hex
  desktopX25519Pub: Uint8Array; // pinned at pairing
};

export type RemoteSocketOptions = {
  target: RemoteTarget;
  proto?: ProtoModule;
  wsFactory?: WsFactory;
  now?: () => number;
  /** adopt an already established relay connection and session (the pairing flow hands its session over) */
  adopt?: { conn: RelayConnection; session: ProtoSession; sid: Uint8Array; early?: RxFrame[] };
  queueLimit?: number;
  maxMessage?: number;
  onClosedKind?: (kind: CloseKind) => void;
};

const CONNECTING = 0;
const OPEN = 1;
const CLOSING = 2;
const CLOSED = 3;

export const REMOTE_MAX_MESSAGE = 8 * 1024 * 1024;
const BUFFERED_HIGH_WATER = 256 * 1024;

function makeEvent(type: string, init: Record<string, unknown>): Event {
  const g = globalThis as unknown as Record<string, unknown>;
  const ctor = (type === "close" ? g.CloseEvent : type === "message" ? g.MessageEvent : undefined) as (new (t: string, i: object) => Event) | undefined;
  if (ctor) return new ctor(type, init);
  return Object.assign(new Event(type), init);
}

export class RemoteSocket extends EventTarget {
  static readonly CONNECTING = CONNECTING;
  static readonly OPEN = OPEN;
  static readonly CLOSING = CLOSING;
  static readonly CLOSED = CLOSED;
  readonly CONNECTING = CONNECTING;
  readonly OPEN = OPEN;
  readonly CLOSING = CLOSING;
  readonly CLOSED = CLOSED;
  readonly url: string;
  readonly protocol = "";
  readonly extensions = "";
  binaryType: BinaryType = "blob";
  readyState = CONNECTING;
  /** why it closed (for the reconnect state machine and the UI) */
  closeKind: CloseKind | null = null;

  onopen: ((ev: Event) => void) | null = null;
  onmessage: ((ev: MessageEvent) => void) | null = null;
  onclose: ((ev: CloseEvent) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;

  private conn: RelayConnection | null = null;
  private session: ProtoSession | null = null;
  private sid: Uint8Array = new Uint8Array(16);
  private readonly queue: SendQueue;
  private readonly limiter: FrameLimiter;
  private pumpTimer: ReturnType<typeof setTimeout> | undefined;
  private readonly enc = new TextEncoder();
  private readonly dec = new TextDecoder("utf-8", { fatal: true });
  private established = false;
  private readonly now: () => number;
  private readonly maxMessage: number;
  /** set by the owner: first gateway data arrived */
  onEstablished: (() => void) | null = null;

  constructor(private readonly opts: RemoteSocketOptions) {
    super();
    this.url = opts.target.relayWsUrl;
    this.now = opts.now ?? Date.now;
    this.queue = new SendQueue(opts.queueLimit ?? SEND_QUEUE_LIMIT);
    this.limiter = new FrameLimiter(15, 40, this.now());
    this.maxMessage = opts.maxMessage ?? REMOTE_MAX_MESSAGE;
    void this.start();
  }

  private fire(ev: Event): void {
    this.dispatchEvent(ev);
    const h = (this as unknown as Record<string, unknown>)[`on${ev.type}`];
    if (typeof h === "function") (h as (e: Event) => void).call(this, ev);
  }

  get bufferedAmount(): number {
    return this.queue.pendingBytes + (this.conn?.ws.bufferedAmount ?? 0);
  }

  private async start(): Promise<void> {
    try {
      const proto = this.opts.proto ?? (await loadProto());
      if (this.readyState !== CONNECTING) return;
      let early: RxFrame[] = [];
      if (this.opts.adopt) {
        this.conn = this.opts.adopt.conn;
        this.session = this.opts.adopt.session;
        this.sid = this.opts.adopt.sid;
        early = this.opts.adopt.early ?? [];
      } else {
        const t = this.opts.target;
        const conn = await RelayConnection.open({ proto, url: t.relayWsUrl, deviceId: t.deviceId, ed25519Seed: t.ed25519Seed, wsFactory: this.opts.wsFactory ?? defaultWsFactory, now: this.now });
        if (this.readyState !== CONNECTING) {
          conn.close(1000, "closed while connecting");
          return;
        }
        this.conn = conn;
        const est = await runInitiatorHandshake({
          proto,
          conn,
          pattern: "IK",
          localPrivate: t.x25519Private,
          target: { kind: 0, id: hexToId(t.desktopId) },
          remotePub: t.desktopX25519Pub,
        });
        this.session = est.session;
        this.sid = est.sid;
        early = est.early;
      }
      if (this.readyState !== CONNECTING) {
        this.teardown(1000, "closed while connecting", "local", false);
        return;
      }
      const conn = this.conn!;
      conn.onFrame = (f) => this.onFrame(f);
      conn.onClose = (info) => this.finish(info.code >= 1000 ? info.code : 4400, info.reason, info.kind);
      if (conn.closed) {
        // The relay socket died between the handshake and here: report it like any other close (the owner reconnects).
        const info = conn.closeInfo ?? { kind: "network" as const, code: 4400, reason: "relay closed" };
        this.finish(info.code >= 1000 ? info.code : 4400, info.reason, info.kind);
        return;
      }
      this.readyState = OPEN;
      this.fire(new Event("open"));
      for (const f of early) this.onFrame(f);
    } catch (e) {
      const err = e instanceof RelayConnectError ? e : new RelayConnectError("protocol", 4400, e instanceof Error ? e.message.slice(0, 80) : "error");
      if (this.readyState === CLOSED) return;
      this.fire(new Event("error"));
      this.finish(err.wsCode || 4401, err.message, err.kind);
    }
  }

  private onFrame(f: RxFrame): void {
    if (this.readyState !== OPEN && this.readyState !== CLOSING) return;
    if (!this.sidMatches(f.sid)) return;
    if (f.type === FrameType.CLOSE) {
      const kind = classifyCloseReason(f.payload[0] ?? 5);
      this.finish(4100 + (f.payload[0] ?? 5), `peer closed: ${kind}`, kind);
      return;
    }
    if (f.type !== FrameType.DATA) return;
    try {
      const msg = this.session!.open(f.payload);
      if (msg === undefined) return; // more chunks follow
      const text = this.dec.decode(msg);
      if (!this.established) {
        this.established = true;
        this.onEstablished?.();
      }
      this.fire(makeEvent("message", { data: text }));
    } catch {
      // A decrypt, reassembly or UTF-8 failure kills the session (docs/REMOTE_CONTRACTS.md 1.4): CLOSE PROTOCOL, reconnect.
      try {
        this.conn?.send(FrameType.CLOSE, this.sid, new Uint8Array([5]));
      } catch {
        /* gone */
      }
      this.finish(4400, "session error", "protocol");
    }
  }

  private sidMatches(s: Uint8Array): boolean {
    return s.length === this.sid.length && s.every((b, i) => b === this.sid[i]);
  }

  send(data: string | ArrayBufferLike | ArrayBufferView | Blob): void {
    if (this.readyState === CONNECTING) throw new DOMException("RemoteSocket is still connecting", "InvalidStateError");
    if (this.readyState !== OPEN) return;
    let bytes: Uint8Array;
    if (typeof data === "string") bytes = this.enc.encode(data);
    else if (data instanceof ArrayBuffer) bytes = new Uint8Array(data);
    else if (ArrayBuffer.isView(data)) bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    else throw new TypeError("RemoteSocket carries text frames only");
    if (bytes.length > this.maxMessage) {
      this.closeWithCode(1009, "message too big");
      return;
    }
    if (!this.queue.enqueue(bytes)) {
      // Same behaviour as the desktop on overflow: close (1013) so the UI resyncs instead of dropping data silently.
      this.closeWithCode(1013, "send queue full");
      return;
    }
    this.pump();
  }

  private pump(): void {
    clearTimeout(this.pumpTimer);
    const conn = this.conn;
    const session = this.session;
    if (!conn || !session || this.readyState !== OPEN) return;
    try {
      for (;;) {
        if (conn.ws.bufferedAmount > BUFFERED_HIGH_WATER) {
          this.pumpTimer = setTimeout(() => this.pump(), 50);
          return;
        }
        const payload = this.queue.peek((m) => session.seal(m) as Uint8Array[]);
        if (!payload) return;
        const wait = this.limiter.take(this.now());
        if (wait > 0) {
          this.pumpTimer = setTimeout(() => this.pump(), wait);
          return;
        }
        conn.send(FrameType.DATA, this.sid, payload);
        this.queue.sent();
      }
    } catch {
      this.finish(4400, "session error", "protocol");
    }
  }

  /** Ping the relay now; false (and a close) when it does not answer in time. Call after wake or a network change. */
  async probe(): Promise<boolean> {
    return this.conn ? this.conn.probe() : false;
  }

  close(code = 1000, reason = ""): void {
    if (this.readyState === CLOSED) return;
    if (this.readyState === CONNECTING && !this.conn) {
      this.finish(code, reason, "local");
      return;
    }
    this.closeWithCode(code, reason);
  }

  private closeWithCode(code: number, reason: string): void {
    if (this.readyState === CLOSED) return;
    this.readyState = CLOSING;
    try {
      this.conn?.send(FrameType.CLOSE, this.sid, new Uint8Array([code === 1013 ? 6 : code === 1000 ? 0 : code === 4002 ? 7 : 5]));
    } catch {
      /* gone */
    }
    // 4002 (the gateway handshake never finished) is retried like a relay timeout; "local" closes are final.
    this.finish(code, reason, code === 1013 ? "overloaded" : code === 4002 ? "timeout" : "local");
  }

  private teardown(code: number, reason: string, kind: CloseKind, notify: boolean): void {
    clearTimeout(this.pumpTimer);
    this.queue.clear();
    try {
      this.session?.kill();
      this.session?.free();
    } catch {
      /* already freed */
    }
    this.session = null;
    const conn = this.conn;
    this.conn = null;
    if (conn) {
      conn.onFrame = () => {};
      conn.onClose = () => {};
      conn.close(1000, reason.slice(0, 100));
    }
    if (notify) this.opts.onClosedKind?.(kind);
  }

  private finish(code: number, reason: string, kind: CloseKind): void {
    if (this.readyState === CLOSED) return;
    this.readyState = CLOSED;
    this.closeKind = kind;
    this.teardown(code, reason, kind, true);
    this.fire(makeEvent("close", { code, reason, wasClean: kind === "normal" || kind === "local" }));
  }
}
