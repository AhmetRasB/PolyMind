// In-memory stand-in for the relay's WebSocket router, used by the vitest suite only (the e2e run uses the real pm-relay).
// It implements the parts of docs/REMOTE_CONTRACTS.md 2.9 the client depends on: HELLO/AUTH with a real Ed25519 check
// (through the WASM `verifyHello`), OPEN routing to the desktop, ACCEPT/DATA/CLOSE by sid, PING/PONG, revocation.
import type { Proto, WsLike } from "./fake-desktop.ts";

const T = { HELLO: 1, AUTH: 2, OPEN: 0x10, ACCEPT: 0x11, DATA: 0x12, CLOSE: 0x13, PING: 0x20, PONG: 0x21 } as const;
const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
const hexToBytes = (h: string) => Uint8Array.from(h.match(/../g)!.map((x) => parseInt(x, 16)));

type Sock = { id: number; role: "phone" | "desktop"; deviceId: string | null; pair: Pair; authed: boolean; nonce: Uint8Array };

class Pair {
  client: WsLike;
  onServerMessage: (data: Uint8Array) => void = () => {};
  closed = false;
  relay: MemoryRelay;
  constructor(relay: MemoryRelay) {
    this.relay = relay;
    const self = this;
    this.client = {
      binaryType: "blob",
      readyState: 0,
      bufferedAmount: 0,
      onopen: null,
      onmessage: null,
      onclose: null,
      onerror: null,
      send(d: Uint8Array) {
        if (self.closed) return;
        const copy = new Uint8Array(d);
        setTimeout(() => self.onServerMessage(copy), 0);
      },
      close(code = 1000) {
        self.closeFromClient(code);
      },
    };
  }
  toClient(data: Uint8Array) {
    if (this.closed) return;
    const buf = data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength);
    setTimeout(() => this.client.onmessage?.({ data: buf }), 0);
  }
  closeFromServer(code: number, reason: string) {
    if (this.closed) return;
    this.closed = true;
    this.client.readyState = 3;
    setTimeout(() => this.client.onclose?.({ code, reason }), 0);
    this.relay.dropSock(this);
  }
  closeFromClient(code: number) {
    if (this.closed) return;
    this.closed = true;
    this.client.readyState = 3;
    this.relay.dropSock(this);
    setTimeout(() => this.client.onclose?.({ code, reason: "" }), 0);
  }
}

export class MemoryRelay {
  readonly devices = new Map<string, { role: "phone" | "desktop"; edPub: Uint8Array; revoked: boolean }>();
  private socks = new Map<Pair, Sock>();
  private sessions = new Map<string, { phone: Sock; desktop: Sock }>();
  private seq = 0;
  /** when true the relay stops answering PING (simulates a dead path) */
  swallowPongs = false;
  readonly seen: Array<{ from: string; type: number }> = [];
  readonly proto: Proto;

  constructor(proto: Proto) {
    this.proto = proto;
  }

  addDevice(id: string, role: "phone" | "desktop", edPub: Uint8Array) {
    this.devices.set(id, { role, edPub, revoked: false });
  }

  connect(url: string): WsLike {
    const role = new URL(url).searchParams.get("role") === "desktop" ? "desktop" : "phone";
    const pair = new Pair(this);
    const sock: Sock = { id: ++this.seq, role, deviceId: null, pair, authed: false, nonce: crypto.getRandomValues(new Uint8Array(32)) };
    this.socks.set(pair, sock);
    pair.onServerMessage = (d) => this.onFrame(sock, d);
    setTimeout(() => {
      pair.client.readyState = 1;
      pair.client.onopen?.({});
      pair.toClient(this.proto.encodeFrame(T.HELLO, new Uint8Array(16), sock.nonce));
    }, 0);
    return pair.client;
  }

  dropSock(pair: Pair) {
    const s = this.socks.get(pair);
    this.socks.delete(pair);
    if (!s) return;
    for (const [k, v] of [...this.sessions]) {
      if (v.phone === s || v.desktop === s) {
        this.sessions.delete(k);
        const other = v.phone === s ? v.desktop : v.phone;
        other.pair.toClient(this.proto.encodeFrame(T.CLOSE, hexToBytes(k), new Uint8Array([v.phone === s ? 0 : 3])));
      }
    }
  }

  revoke(deviceId: string) {
    const d = this.devices.get(deviceId);
    if (d) d.revoked = true;
    for (const s of [...this.socks.values()]) if (s.deviceId === deviceId) s.pair.closeFromServer(4004, "DEVICE_REVOKED");
  }

  killAllSockets(code = 1001, reason = "GOING_AWAY", role?: "phone" | "desktop") {
    for (const s of [...this.socks.values()]) if (!role || s.role === role) s.pair.closeFromServer(code, reason);
  }

  sendPing(payload = new Uint8Array(0)) {
    for (const s of this.socks.values()) if (s.authed) s.pair.toClient(this.proto.encodeFrame(T.PING, new Uint8Array(16), payload));
  }

  private desktopSock(): Sock | undefined {
    return [...this.socks.values()].find((s) => s.role === "desktop" && s.authed);
  }

  private onFrame(sock: Sock, data: Uint8Array) {
    const f = this.proto.decodeFrame(data);
    const type = f.type;
    const sid = f.sid;
    const payload = f.payload;
    f.free();
    this.seen.push({ from: sock.role, type });
    if (!sock.authed) {
      if (type !== T.AUTH || payload.length !== 80) return sock.pair.closeFromServer(4000, "PROTOCOL");
      const id = hex(payload.slice(0, 16));
      const dev = this.devices.get(id);
      if (!dev || dev.role !== sock.role) return sock.pair.closeFromServer(4001, "UNAUTHORIZED");
      if (dev.revoked) return sock.pair.closeFromServer(4004, "DEVICE_REVOKED");
      try {
        this.proto.verifyHello(dev.edPub, sock.role === "desktop" ? "desktop" : "phone", sock.nonce, payload.slice(16));
      } catch {
        return sock.pair.closeFromServer(4001, "UNAUTHORIZED");
      }
      sock.authed = true;
      sock.deviceId = id;
      return sock.pair.toClient(this.proto.encodeFrame(T.AUTH, new Uint8Array(16), new Uint8Array([1])));
    }
    const sidHex = hex(sid);
    if (type === T.PING) {
      if (!this.swallowPongs) sock.pair.toClient(this.proto.encodeFrame(T.PONG, new Uint8Array(16), payload));
      return;
    }
    if (type === T.PONG) return;
    if (type === T.OPEN && sock.role === "phone") {
      const d = this.desktopSock();
      if (!d) return sock.pair.toClient(this.proto.encodeFrame(T.CLOSE, sid, new Uint8Array([3])));
      this.sessions.set(sidHex, { phone: sock, desktop: d });
      return d.pair.toClient(data);
    }
    const sess = this.sessions.get(sidHex);
    if (!sess) return sock.pair.toClient(this.proto.encodeFrame(T.CLOSE, sid, new Uint8Array([3])));
    const target = sock === sess.phone ? sess.desktop : sess.phone;
    if (type === T.CLOSE) this.sessions.delete(sidHex);
    target.pair.toClient(data);
  }
}
