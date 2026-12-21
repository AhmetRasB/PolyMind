// Fake desktop peer for piece E tests (pieces C and D are not built yet).
//
// It is the desktop side of docs/REMOTE_CONTRACTS.md: it dials the relay as role=desktop, answers OPEN with Noise
// IK / XXpsk3 / XX (using the same WASM module as the phone), asks for approval on pairing, and then speaks gateway v4
// JSON inside the tunnel, either from a built-in stub or by proxying to a real local gateway (`ui_dev --demo`).
//
// Erasable TypeScript only (no enums, no parameter properties) so `node fake-desktop.ts` runs on Node 24 as it is.
import { readFileSync } from "node:fs";

export type Proto = typeof import("../src/remote/wasm/pm_remote_proto.js");
type WHandshake = import("../src/remote/wasm/pm_remote_proto.js").Handshake;
type WSession = import("../src/remote/wasm/pm_remote_proto.js").Session;

export async function loadProtoNode(): Promise<Proto> {
  const mod = (await import("../src/remote/wasm/pm_remote_proto.js")) as Proto & { initSync: (m: { module: BufferSource }) => unknown };
  const wasm = readFileSync(new URL("../src/remote/wasm/pm_remote_proto_bg.wasm", import.meta.url));
  mod.initSync({ module: wasm });
  return mod;
}

const T = { HELLO: 1, AUTH: 2, OPEN: 0x10, ACCEPT: 0x11, DATA: 0x12, CLOSE: 0x13, PING: 0x20, PONG: 0x21 } as const;
const R = { NORMAL: 0, REVOKED: 1, UNAUTHORIZED: 2, NOT_FOUND: 3, PROTOCOL: 5 } as const;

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

export type Offer = { pairId: string; pattern: "XXpsk3" | "XX"; psk?: Uint8Array };

export type DesktopOptions = {
  proto: Proto;
  relayWsUrl: string;
  deviceId: string; // 32 hex
  ed25519Seed: Uint8Array;
  x25519Private: Uint8Array;
  wsFactory: (url: string) => WsLike;
  name?: string;
  /** called with the comparison number once a pairing handshake is complete; resolve true to approve */
  onPairRequest?: (info: { pairId: string; sas: string; phoneStatic: Uint8Array }) => Promise<boolean> | boolean;
  /** proxy gateway frames to a real local gateway instead of the stub */
  proxy?: { url: string; token: string; origin?: string; wsFactory?: (url: string, origin: string) => GatewayWs };
  log?: (line: string) => void;
};

export interface GatewayWs {
  send(s: string): void;
  close(): void;
  onmessage: ((d: string) => void) | null;
  onclose: (() => void) | null;
  onopen: (() => void) | null;
}

const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
const unhex = (h: string) => Uint8Array.from(h.match(/../g)!.map((x) => parseInt(x, 16)));
const b64u = (b: Uint8Array) => Buffer.from(b).toString("base64url");

type Sess = {
  sid: Uint8Array;
  sidHex: string;
  hs: WHandshake | null;
  session: WSession | null;
  phoneStatic: Uint8Array | null;
  approved: boolean;
  gw: Gateway | null;
  pairId?: string;
};

type Approval = { id: string; dangerous: boolean; runId: string; sessionKey: string; resolveWith?: (d: string) => void; payload: Record<string, unknown>; confirmed: boolean };

export class FakeDesktop {
  readonly o: DesktopOptions;
  ws: WsLike | null = null;
  readonly offers = new Map<string, Offer>();
  readonly knownPhones = new Set<string>(); // b64u static keys
  readonly sessions = new Map<string, Sess>();
  readonly approvals = new Map<string, Approval>();
  readonly history = new Map<string, Array<Record<string, unknown>>>();
  readonly audit: string[] = [];
  /** set to true to answer approval.resolve of dangerous approvals with REMOTE_NEEDS_DESKTOP_CONFIRM (the contract) */
  dangerousNeedsConfirm = true;
  private seq = 0;
  ready: Promise<void>;
  private resolveReady!: () => void;
  private rejectReady!: (e: Error) => void;

  constructor(o: DesktopOptions) {
    this.o = o;
    this.ready = new Promise((res, rej) => {
      this.resolveReady = res;
      this.rejectReady = rej;
    });
  }

  private log(s: string) {
    this.o.log?.(s);
  }

  connect(): Promise<void> {
    const { proto } = this.o;
    this.ready = new Promise((res, rej) => {
      this.resolveReady = res;
      this.rejectReady = rej;
    });
    const ws = this.o.wsFactory(this.o.relayWsUrl);
    this.ws = ws;
    ws.binaryType = "arraybuffer";
    ws.onclose = (ev) => {
      this.log(`desktop relay socket closed ${ev.code}`);
      this.rejectReady(new Error("relay closed " + ev.code));
    };
    ws.onerror = () => {};
    ws.onmessage = (ev) => {
      const f = proto.decodeFrame(new Uint8Array(ev.data as ArrayBuffer));
      const type = f.type;
      const sid = f.sid;
      const payload = f.payload;
      f.free();
      this.onFrame(type, sid, payload);
    };
    return this.ready;
  }

  private send(type: number, sid: Uint8Array, payload: Uint8Array) {
    this.ws?.send(this.o.proto.encodeFrame(type, sid, payload));
  }

  private onFrame(type: number, sid: Uint8Array, payload: Uint8Array) {
    const { proto } = this.o;
    if (type === T.HELLO) {
      const key = proto.DeviceSigningKey.fromSeed(this.o.ed25519Seed);
      const sig = key.signHello("desktop", payload);
      key.free();
      const auth = new Uint8Array(80);
      auth.set(unhex(this.o.deviceId), 0);
      auth.set(sig, 16);
      this.send(T.AUTH, new Uint8Array(16), auth);
    } else if (type === T.AUTH) {
      if (payload[0] === 1) this.resolveReady();
    } else if (type === T.PING) {
      this.send(T.PONG, new Uint8Array(16), payload);
    } else if (type === T.OPEN) {
      void this.onOpen(sid, payload);
    } else if (type === T.DATA) {
      this.onData(sid, payload);
    } else if (type === T.CLOSE) {
      this.dropSession(hex(sid), "peer close");
    }
  }

  private dropSession(sidHex: string, why: string) {
    const s = this.sessions.get(sidHex);
    if (!s) return;
    this.sessions.delete(sidHex);
    s.gw?.close();
    this.log(`session ${sidHex.slice(0, 6)} dropped: ${why}`);
  }

  private closeSid(sid: Uint8Array, reason: number) {
    this.send(T.CLOSE, sid, new Uint8Array([reason]));
    this.dropSession(hex(sid), "closed by desktop");
  }

  private async onOpen(sid: Uint8Array, payload: Uint8Array) {
    const { proto } = this.o;
    const kind = payload[0];
    const target = hex(payload.slice(1, 17));
    const m1 = payload.slice(17);
    const kp = proto.Keypair.fromPrivate(this.o.x25519Private);
    const sess: Sess = { sid, sidHex: hex(sid), hs: null, session: null, phoneStatic: null, approved: false, gw: null };
    try {
      if (kind === 0) {
        const hs = proto.Handshake.responder("IK", kp, null);
        hs.readMessage(m1);
        const phone = hs.remoteStatic()!;
        if (!this.knownPhones.has(b64u(phone))) {
          this.audit.push("ik_refused_unknown_phone");
          this.send(T.CLOSE, sid, new Uint8Array([R.UNAUTHORIZED]));
          return;
        }
        const m2 = hs.writeMessage(new Uint8Array(0));
        sess.phoneStatic = phone;
        sess.session = hs.intoSession();
        sess.approved = true;
        this.sessions.set(sess.sidHex, sess);
        this.send(T.ACCEPT, sid, m2);
        this.audit.push("connected");
        this.startGateway(sess);
      } else {
        const offer = this.offers.get(target);
        if (!offer) {
          this.send(T.CLOSE, sid, new Uint8Array([R.NOT_FOUND]));
          return;
        }
        const hs = proto.Handshake.responder(offer.pattern, kp, offer.psk ?? null);
        hs.readMessage(m1);
        const m2 = hs.writeMessage(new Uint8Array(0));
        sess.hs = hs;
        sess.pairId = target;
        this.sessions.set(sess.sidHex, sess);
        this.send(T.ACCEPT, sid, m2);
      }
    } catch (e) {
      this.log("OPEN failed: " + (e instanceof Error ? e.message : e));
      this.send(T.CLOSE, sid, new Uint8Array([R.PROTOCOL]));
    } finally {
      kp.free();
    }
  }

  private onData(sid: Uint8Array, payload: Uint8Array) {
    const s = this.sessions.get(hex(sid));
    if (!s) return;
    if (s.hs && !s.session) {
      // third handshake message of a pairing
      void this.finishPairing(s, payload);
      return;
    }
    if (!s.session || !s.approved) return;
    try {
      const msg = s.session.open(payload);
      if (msg !== undefined) s.gw?.fromPhone(new TextDecoder().decode(msg));
    } catch (e) {
      this.log("decrypt failure: " + (e instanceof Error ? e.message : e));
      this.closeSid(sid, R.PROTOCOL);
    }
  }

  private async finishPairing(s: Sess, m3: Uint8Array) {
    try {
      s.hs!.readMessage(m3);
      const sas = s.hs!.comparisonNumber();
      s.phoneStatic = s.hs!.remoteStatic()!;
      s.session = s.hs!.intoSession();
      s.hs = null;
      const phoneStatic = s.phoneStatic!;
      const ok = this.o.onPairRequest ? await this.o.onPairRequest({ pairId: s.pairId!, sas, phoneStatic }) : true;
      if (!ok) {
        this.audit.push("pair_denied");
        this.closeSid(s.sid, R.UNAUTHORIZED);
        return;
      }
      this.knownPhones.add(b64u(phoneStatic));
      this.offers.delete(s.pairId!);
      s.approved = true;
      this.audit.push("paired");
      this.startGateway(s);
    } catch (e) {
      this.log("pairing failed: " + (e instanceof Error ? e.message : e));
      this.closeSid(s.sid, R.PROTOCOL);
    }
  }

  forgetPhone(pub: Uint8Array) {
    this.knownPhones.delete(b64u(pub));
  }

  private emitTo(s: Sess, text: string) {
    if (!s.session) return;
    for (const ct of s.session.seal(new TextEncoder().encode(text)) as Uint8Array[]) this.send(T.DATA, s.sid, ct);
  }

  broadcast(event: string, payload: unknown) {
    const text = JSON.stringify({ type: "event", event, payload });
    for (const s of this.sessions.values()) if (s.approved) this.emitTo(s, text);
  }

  private startGateway(s: Sess) {
    const gw = new Gateway(this, s, (t) => this.emitTo(s, t));
    s.gw = gw;
    gw.start();
  }

  // ---- scripted controls used by the e2e driver
  nextId(p: string) {
    return `${p}-${++this.seq}`;
  }

  /** a synthetic dangerous approval, resolved only by `confirmOnDesktop` */
  injectApproval(dangerous: boolean, command = "rm -rf ./build"): string {
    const id = this.nextId(dangerous ? "danger" : "appr");
    const now = Date.now();
    const payload = {
      id,
      createdAtMs: now,
      expiresAtMs: now + 10 * 60_000,
      canDecide: true,
      request: {
        command,
        sessionKey: "agent:main:main",
        agentId: "main",
        host: "gateway",
        allowedDecisions: ["allow-once", "deny"],
        toolName: "bash",
        risk: dangerous ? "dangerous" : "write",
        ...(dangerous ? { warningText: "This action is classified as dangerous." } : {}),
      },
    };
    this.approvals.set(id, { id, dangerous, runId: "run-x", sessionKey: "agent:main:main", payload, confirmed: false });
    this.broadcast("exec.approval.requested", payload);
    return id;
  }

  confirmOnDesktop(id: string, allow: boolean) {
    const a = this.approvals.get(id);
    if (!a) return false;
    this.approvals.delete(id);
    this.audit.push(allow ? "desktop_confirmed" : "desktop_denied");
    this.broadcast("exec.approval.resolved", { id, decision: allow ? "allow-once" : "deny", ts: Date.now() });
    return true;
  }

  close() {
    for (const s of this.sessions.values()) s.gw?.close();
    this.ws?.close(1000, "bye");
  }
}

// -------------------------------------------------------------------- gateway (stub or proxy)
class Gateway {
  private upstream: GatewayWs | null = null;
  private upstreamQueue: string[] = [];
  private upstreamReady = false;
  private readonly d: FakeDesktop;
  private readonly s: Sess;
  private readonly out: (t: string) => void;
  constructor(d: FakeDesktop, s: Sess, out: (t: string) => void) {
    this.d = d;
    this.s = s;
    this.out = out;
  }

  start() {
    const px = this.d.o.proxy;
    if (px) {
      const mk = px.wsFactory!;
      const u = mk(px.url, px.origin ?? "http://127.0.0.1");
      this.upstream = u;
      u.onmessage = (data) => {
        // pass the server's frames through; the loopback `connect.challenge` doubles as ours
        this.out(data);
      };
      u.onclose = () => this.s.gw && this.d.sessions.has(this.s.sidHex) && (this.d as unknown as { closeSid(s: Uint8Array, r: number): void }).closeSid(this.s.sid, R.NORMAL);
      u.onopen = () => {
        this.upstreamReady = true;
        for (const q of this.upstreamQueue) u.send(q);
        this.upstreamQueue = [];
      };
      return;
    }
    this.out(JSON.stringify({ type: "event", event: "connect.challenge", payload: { nonce: "stub", ts: Date.now(), capabilities: [] } }));
  }

  close() {
    this.upstream?.close();
  }

  fromPhone(text: string) {
    let f: { type?: string; id?: string; method?: string; params?: Record<string, unknown> };
    try {
      f = JSON.parse(text);
    } catch {
      return;
    }
    if (f.type !== "req" || !f.id || !f.method) return;
    const method = f.method;
    // dangerous approvals are never answered by the proxied gateway: the contract says "needs desktop confirmation"
    if (method === "approval.resolve") {
      const id = String(f.params?.id ?? "");
      const a = this.d.approvals.get(id);
      if (a && a.dangerous && this.d.dangerousNeedsConfirm) {
        this.d.audit.push("approval_needs_desktop_confirm");
        return this.res(f.id, false, undefined, { code: "INVALID_REQUEST", message: "this approval needs a second confirmation on the desktop", details: { code: "REMOTE_NEEDS_DESKTOP_CONFIRM", reason: "REMOTE_NEEDS_DESKTOP_CONFIRM" } });
      }
      if (a && !a.dangerous) {
        this.d.approvals.delete(id);
        this.d.audit.push("approval_resolved_remote");
        this.res(f.id, true, { applied: true, approval: { id, status: f.params?.decision === "deny" ? "denied" : "allowed", decision: f.params?.decision } });
        this.d.broadcast("exec.approval.resolved", { id, decision: f.params?.decision, ts: Date.now() });
        return this.afterApproval(a, String(f.params?.decision));
      }
    }
    if (this.upstream) {
      let out = text;
      if (method === "connect") {
        const p = { ...(f.params ?? {}), auth: { token: this.d.o.proxy!.token } };
        out = JSON.stringify({ ...f, params: p });
      }
      if (this.upstreamReady) this.upstream.send(out);
      else this.upstreamQueue.push(out);
      return;
    }
    void this.stub(f.id, method, f.params ?? {});
  }

  private res(id: string, ok: boolean, payload?: unknown, error?: unknown) {
    this.out(JSON.stringify(ok ? { type: "res", id, ok: true, payload } : { type: "res", id, ok: false, error }));
  }

  private ev(event: string, payload: unknown) {
    this.d.broadcast(event, payload);
  }

  private afterApproval(a: Approval, decision: string) {
    const text = decision === "deny" ? "Understood, I did not make the change." : "Done: the change was applied.";
    setTimeout(() => this.finishRun(a.sessionKey, a.runId, text), 120);
  }

  private finishRun(sessionKey: string, runId: string, text: string) {
    const msg = { role: "assistant", content: [{ type: "text", text }], timestamp: Date.now(), __openclaw: { id: this.d.nextId("m"), runId } };
    const h = this.d.history.get(sessionKey) ?? [];
    h.push(msg);
    this.d.history.set(sessionKey, h);
    this.ev("chat", { runId, sessionKey, agentId: "main", seq: 99, state: "final", message: msg, stopReason: "end_turn" });
  }

  private async stub(id: string, method: string, p: Record<string, unknown>) {
    const key = String(p.sessionKey ?? p.key ?? "agent:main:main");
    switch (method) {
      case "connect":
        return this.res(id, true, {
          type: "hello-ok",
          protocol: 4,
          server: { version: "fake-desktop", connId: this.s.sidHex },
          features: { methods: [], events: [], capabilities: [] },
          snapshot: { sessionDefaults: { defaultAgentId: "main", mainKey: "main", mainSessionKey: "agent:main:main" } },
          auth: { method: "device", role: "operator", scopes: ["operator.read", "operator.write", "operator.approvals"], roleAllowsAdmin: false },
          policy: { maxPayload: 8 * 1024 * 1024, tickIntervalMs: 30000 },
        });
      case "sessions.list":
        return this.res(id, true, { count: 1, sessions: [{ key: "agent:main:main", displayName: "Main", kind: "direct", agentId: "main", updatedAt: Date.now() }] });
      case "agents.list":
        return this.res(id, true, { agents: [{ id: "main", name: "Polymind", identity: { name: "Polymind" } }] });
      case "chat.history":
        return this.res(id, true, { sessionKey: key, messages: this.d.history.get(key) ?? [], hasMore: false });
      case "sessions.messages.subscribe":
        return this.res(id, true, { key, subscribed: true, approvalReplay: [] });
      case "exec.approval.list":
        return this.res(id, true, [...this.d.approvals.values()].map((a) => a.payload));
      case "plugin.approval.list":
        return this.res(id, true, []);
      case "chat.abort":
        return this.res(id, true, { ok: true, aborted: false, runIds: [] });
      case "chat.send": {
        const message = String(p.message ?? "");
        const runId = String(p.idempotencyKey ?? this.d.nextId("run"));
        this.res(id, true, { runId, status: "started" });
        const user = { role: "user", content: [{ type: "text", text: message }], timestamp: Date.now(), __openclaw: { id: this.d.nextId("m"), runId } };
        const h = this.d.history.get(key) ?? [];
        h.push(user);
        this.d.history.set(key, h);
        this.ev("session.message", { sessionKey: key, runId, message: user });
        if (/danger/i.test(message) || /approve/i.test(message)) {
          const apId = this.d.injectApproval(/danger/i.test(message), /danger/i.test(message) ? "rm -rf ./build" : "Edit src/config.rs");
          const ap = this.d.approvals.get(apId)!;
          ap.runId = runId;
          ap.sessionKey = key;
          return;
        }
        const answer = `You said: ${message}. This answer is streamed from the fake desktop in several small pieces.`;
        const words = answer.split(/(?<= )/);
        let acc = "";
        for (let i = 0; i < words.length; i += 3) {
          acc += words.slice(i, i + 3).join("");
          await new Promise((r) => setTimeout(r, 40));
          this.ev("chat", { runId, sessionKey: key, agentId: "main", seq: i + 1, state: "delta", deltaText: words.slice(i, i + 3).join(""), message: { role: "assistant", content: [{ type: "text", text: acc }], timestamp: Date.now() } });
        }
        return this.finishRun(key, runId, answer);
      }
      default:
        return this.res(id, false, undefined, { code: "INVALID_REQUEST", message: `unknown method: ${method}`, details: { code: "METHOD_NOT_FOUND" } });
    }
  }
}

