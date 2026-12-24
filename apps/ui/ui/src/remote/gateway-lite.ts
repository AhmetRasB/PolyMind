// Minimal gateway v4 client for the dedicated mobile screens (chat, approvals). It speaks the same req/res/event JSON frames
// as the desktop UI over a RemoteSocket, reconnects with backoff (reconnect.ts) and tells its owner when to resync.
import { currentLang } from "./i18n.ts";
import { ConnectionDriver, type CloseKind, type ConnState } from "./reconnect.ts";
import type { RemoteSocket } from "./remote-socket.ts";

export type GatewayError = { code: string; message: string; details?: Record<string, unknown> };
export class GatewayRequestError extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly details: Record<string, unknown> = {},
  ) {
    super(message);
    this.name = "GatewayRequestError";
  }
  /** The approval was dangerous and needs a second confirmation on the desktop (contract: REMOTE_NEEDS_DESKTOP_CONFIRM). */
  get needsDesktopConfirm(): boolean {
    return this.code === "REMOTE_NEEDS_DESKTOP_CONFIRM" || this.details.code === "REMOTE_NEEDS_DESKTOP_CONFIRM" || this.details.reason === "REMOTE_NEEDS_DESKTOP_CONFIRM";
  }
  /** The method policy of the desktop refused the call (REMOTE_METHOD_DENIED): scope too low, never-remote or unclassified. */
  get methodDenied(): boolean {
    return this.code === "REMOTE_METHOD_DENIED" || this.details.code === "REMOTE_METHOD_DENIED";
  }
  /** With methodDenied: a higher permission does not help either, this is only possible on the computer itself. */
  get computerOnly(): boolean {
    const reason = this.details.reason;
    return this.methodDenied && typeof reason === "string" && reason !== "scope";
  }
  /** The session sent more than 30 requests per second sustained (REMOTE_RATE_LIMITED); the session stays open. */
  get rateLimited(): boolean {
    return this.code === "REMOTE_RATE_LIMITED" || this.details.code === "REMOTE_RATE_LIMITED";
  }
  get retryAfterSecs(): number {
    const ms = typeof this.details.retryAfterMs === "number" ? this.details.retryAfterMs : 1000;
    return Math.max(1, Math.ceil(ms / 1000));
  }
  /** With needsDesktopConfirm: when the computer stops waiting for its user (the deadline its own dialog shows). */
  get confirmExpiresAtMs(): number | null {
    const v = this.details.expiresAtMs;
    return typeof v === "number" && Number.isFinite(v) && v > 0 ? v : null;
  }
  get approvalGone(): boolean {
    return this.details.code === "APPROVAL_NOT_FOUND" || this.details.reason === "APPROVAL_NOT_FOUND" || this.code === "APPROVAL_NOT_FOUND";
  }
}

export type GatewayStatus = "idle" | "connecting" | "handshaking" | "ready" | "backoff" | "fatal";

export type HelloInfo = { authMethod: string; scopes: string[]; mainSessionKey: string; defaultAgentId: string; serverVersion: string; raw: unknown };

export const GATEWAY_HANDSHAKE_TIMEOUT_MS = 30_000;

type Pending = { resolve: (v: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> };

export type GatewaySessionOptions = {
  makeSocket: () => RemoteSocket;
  client?: { id: string; version: string; platform: string; mode: string };
  scopes?: string[];
  /** language sent with connect, so the computer writes approval texts and arguments in it; default: the phone's language */
  locale?: () => string;
  requestTimeoutMs?: number;
  /** from relay socket open to hello-ok (connect.challenge + connect); default GATEWAY_HANDSHAKE_TIMEOUT_MS */
  handshakeTimeoutMs?: number;
  onStatus?: (s: GatewayStatus, detail: { kind?: CloseKind; delayMs?: number; attempt?: number }) => void;
  onEvent?: (event: string, payload: unknown) => void;
  /** after every (re)connect once hello-ok arrived: re-read what the screens show (history, sessions, approvals) */
  onReady?: (hello: HelloInfo, reconnect: boolean) => void;
};

export class GatewaySession {
  status: GatewayStatus = "idle";
  hello: HelloInfo | null = null;
  private socket: RemoteSocket | null = null;
  private pending = new Map<string, Pending>();
  private seq = 0;
  private everReady = false;
  private handshakeTimer: ReturnType<typeof setTimeout> | undefined;
  readonly driver: ConnectionDriver;
  private visHandlers: Array<() => void> = [];

  constructor(private readonly o: GatewaySessionOptions) {
    this.driver = new ConnectionDriver({
      connect: () => this.connect(),
      closeSocket: () => this.socket?.close(1000, "stopped"),
      probe: () => void this.socket?.probe(),
      onState: (s) => this.onState(s),
    });
  }

  start(): void {
    this.driver.dispatch({ type: "start" });
    this.watchWake();
  }

  stop(): void {
    clearTimeout(this.handshakeTimer);
    this.driver.dispatch({ type: "stop" });
    this.rejectAll("STOPPED");
    for (const off of this.visHandlers) off();
    this.visHandlers = [];
    this.setStatus("idle", {});
  }

  /** Tab visible again, network back, bfcache restore: probe the relay now; a dead link reconnects immediately. */
  wake(): void {
    this.driver.dispatch({ type: "wake" });
  }

  private watchWake(): void {
    if (typeof document === "undefined" || this.visHandlers.length) return;
    const onVis = () => document.visibilityState === "visible" && this.wake();
    const onOnline = () => this.wake();
    const onShow = (e: Event) => (e as PageTransitionEvent).persisted && this.wake();
    document.addEventListener("visibilitychange", onVis);
    window.addEventListener("online", onOnline);
    window.addEventListener("pageshow", onShow);
    this.visHandlers.push(
      () => document.removeEventListener("visibilitychange", onVis),
      () => window.removeEventListener("online", onOnline),
      () => window.removeEventListener("pageshow", onShow),
    );
  }

  private setStatus(s: GatewayStatus, detail: { kind?: CloseKind; delayMs?: number; attempt?: number }) {
    this.status = s;
    this.o.onStatus?.(s, detail);
  }

  private onState(s: ConnState): void {
    if (s.tag === "backoff") this.setStatus("backoff", { kind: s.reason, delayMs: s.delayMs, attempt: s.attempt });
    else if (s.tag === "fatal") this.setStatus("fatal", { kind: s.reason });
    else if (s.tag === "connecting") this.setStatus("connecting", { attempt: s.attempt });
  }

  private connect(): void {
    const socket = this.o.makeSocket();
    this.socket = socket;
    let finished = false;
    socket.onEstablished = () => this.driver.dispatch({ type: "established" });
    socket.addEventListener("open", () => {
      if (this.socket !== socket) return;
      this.driver.dispatch({ type: "opened" });
      this.setStatus("handshaking", {});
      // A desktop that never sends connect.challenge (or never answers connect) must not leave the phone on
      // "connecting" forever: close as a timeout, which the reconnect policy retries with backoff.
      clearTimeout(this.handshakeTimer);
      this.handshakeTimer = setTimeout(() => {
        if (this.socket === socket && this.status !== "ready") socket.close(4002, "gateway handshake timed out");
      }, this.o.handshakeTimeoutMs ?? GATEWAY_HANDSHAKE_TIMEOUT_MS);
    });
    socket.addEventListener("message", (ev) => {
      if (this.socket !== socket) return;
      this.onFrame((ev as MessageEvent).data as string, socket);
    });
    socket.addEventListener("close", () => {
      if (finished) return;
      finished = true;
      if (this.socket !== socket) return;
      clearTimeout(this.handshakeTimer);
      this.socket = null;
      this.hello = null;
      this.rejectAll("DISCONNECTED");
      this.driver.dispatch({ type: "closed", kind: socket.closeKind ?? "network" });
    });
  }

  private onFrame(text: string, socket: RemoteSocket): void {
    let f: { type?: string; id?: string; ok?: boolean; payload?: unknown; error?: GatewayError; event?: string };
    try {
      f = JSON.parse(text);
    } catch {
      return;
    }
    if (f.type === "event") {
      if (f.event === "connect.challenge") return void this.sendConnect(socket);
      if (f.event === "tick") return;
      this.o.onEvent?.(f.event ?? "", f.payload);
    } else if (f.type === "res" && f.id) {
      const p = this.pending.get(f.id);
      if (!p) return;
      this.pending.delete(f.id);
      clearTimeout(p.timer);
      if (f.ok) p.resolve(f.payload);
      else {
        const e = f.error ?? { code: "ERROR", message: "request failed" };
        const code = (e.details as { code?: string } | undefined)?.code ?? e.code;
        p.reject(new GatewayRequestError(code, e.message, e.details ?? {}));
      }
    }
  }

  private sendConnect(socket: RemoteSocket): void {
    const c = this.o.client ?? { id: "polymind-remote-pwa", version: "0", platform: "web", mode: "webchat" };
    this.rawRequest(socket, "connect", {
      minProtocol: 4,
      maxProtocol: 4,
      client: c,
      // The computer picks the language of approval cards (warning, arguments) and events per connection from this.
      // A language change on the phone reloads the page, so the next connect carries the new one.
      locale: (this.o.locale ?? currentLang)(),
      role: "operator",
      scopes: this.o.scopes ?? ["operator.read", "operator.write", "operator.approvals"],
      auth: {},
    }).then(
      (payload) => {
        if (this.socket !== socket) return; // stopped or replaced while connect was in flight
        clearTimeout(this.handshakeTimer);
        const p = payload as { auth?: { method?: string; scopes?: string[] }; snapshot?: { sessionDefaults?: { mainSessionKey?: string; defaultAgentId?: string } }; server?: { version?: string } };
        this.hello = {
          authMethod: p.auth?.method ?? "",
          scopes: p.auth?.scopes ?? [],
          mainSessionKey: p.snapshot?.sessionDefaults?.mainSessionKey ?? "agent:main:main",
          defaultAgentId: p.snapshot?.sessionDefaults?.defaultAgentId ?? "main",
          serverVersion: p.server?.version ?? "",
          raw: payload,
        };
        this.setStatus("ready", {});
        const reconnect = this.everReady;
        this.everReady = true;
        this.o.onReady?.(this.hello, reconnect);
      },
      // A refused connect is final until the user retries; a connect that only timed out is retried automatically.
      (e) => socket.close(e instanceof GatewayRequestError && e.code === "TIMEOUT" ? 4002 : 4401, "connect refused"),
    );
  }

  private rawRequest(socket: RemoteSocket, method: string, params: unknown, timeoutMs = this.o.requestTimeoutMs ?? 30_000): Promise<unknown> {
    const id = `m${++this.seq}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new GatewayRequestError("TIMEOUT", `${method} timed out`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject: (e) => reject(e), timer });
      try {
        socket.send(JSON.stringify({ type: "req", id, method, params }));
      } catch (e) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(new GatewayRequestError("NOT_CONNECTED", e instanceof Error ? e.message : "send failed"));
      }
    });
  }

  request<T = unknown>(method: string, params: unknown = {}, timeoutMs?: number): Promise<T> {
    if (!this.socket || this.status !== "ready") return Promise.reject(new GatewayRequestError("NOT_CONNECTED", "not connected"));
    return this.rawRequest(this.socket, method, params, timeoutMs) as Promise<T>;
  }

  private rejectAll(code: string): void {
    for (const [, p] of this.pending) {
      clearTimeout(p.timer);
      p.reject(new GatewayRequestError(code, "connection closed"));
    }
    this.pending.clear();
  }
}
