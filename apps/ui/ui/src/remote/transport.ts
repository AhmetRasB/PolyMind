// Embedder hook for the existing UI: `window.__openclawTransport.createWebSocket(url)` (see docs/REMOTE_ACCESS.md 7.3).
//
// SPIKE RESULT (read before relying on it):
//  * `createBrowserGatewaySocket` (src/api/gateway-browser-socket.ts) only uses addEventListener("open"|"message"|"close"|"error"),
//    `close()` and the socket object itself, so a RemoteSocket works there without changes to GatewayBrowserClient.
//  * The hook is consulted only when `hasEmbedderTransport()` is true, which needs BOTH `window.__openclawTransport` AND the
//    document attribute `data-openclaw-id-enabled="true"` plus `data-openclaw-control-ui-base-path` on <html>
//    (`openClawIdDocumentConfig()`). Setting that attribute also switches on the "OpenClaw ID" labs code paths
//    (web-push reconcile, the sign-in callback route in main.ts). `installUiTransportHook` sets only what is needed and the
//    caller decides whether to load the full UI at all; the shipped remote build uses its own small screens instead.
//  * The UI's own reconnect loop creates a NEW socket on every failure, so the backoff of `reconnect.ts` is applied here as a
//    start delay (`ConnectionLedger`).
import { RemoteSocket, type RemoteSocketOptions, type RemoteTarget } from "./remote-socket.ts";
import { Backoff, isFatalClose, retryFloorMs, type CloseKind } from "./reconnect.ts";

export class ConnectionLedger {
  private lastFailureAt = 0;
  private lastKind: CloseKind | null = null;
  readonly backoff: Backoff;
  constructor(
    private readonly now: () => number = Date.now,
    backoff?: Backoff,
  ) {
    this.backoff = backoff ?? new Backoff();
  }
  /** ms to wait before the next socket may start */
  startDelay(): number {
    if (this.lastKind === null) return 0;
    const wait = this.lastFailureAt + this.nextDelay - this.now();
    return Math.max(0, wait);
  }
  private nextDelay = 0;
  failed(kind: CloseKind): void {
    this.lastKind = kind;
    this.lastFailureAt = this.now();
    this.nextDelay = isFatalClose(kind) ? 60_000 : this.backoff.next(retryFloorMs(kind));
  }
  established(): void {
    this.backoff.reset();
    this.lastKind = null;
    this.nextDelay = 0;
  }
}

export type UiTransportHookOptions = {
  target: () => RemoteTarget;
  socketOptions?: Omit<RemoteSocketOptions, "target">;
  ledger?: ConnectionLedger;
  onClose?: (kind: CloseKind) => void;
};

export function createUiTransport(o: UiTransportHookOptions) {
  const ledger = o.ledger ?? new ConnectionLedger();
  return {
    ledger,
    createWebSocket(_url: string): WebSocket {
      const delay = ledger.startDelay();
      const opts: RemoteSocketOptions = { ...o.socketOptions, target: o.target(), onClosedKind: (k) => { if (k !== "local" && k !== "normal") ledger.failed(k); o.onClose?.(k); } };
      const make = () => {
        const s = new RemoteSocket(opts);
        s.onEstablished = () => ledger.established();
        return s;
      };
      if (delay <= 0) return make() as unknown as WebSocket;
      // The UI wants the socket object now; hold the real one back by the backoff delay.
      return new DelayedSocket(make, delay) as unknown as WebSocket;
    },
  };
}

/** Same surface as RemoteSocket, but the connection attempt starts after `delay` ms. */
class DelayedSocket extends EventTarget {
  readyState = 0;
  private inner: RemoteSocket | null = null;
  private timer: ReturnType<typeof setTimeout>;
  private cancelled = false;
  constructor(make: () => RemoteSocket, delay: number) {
    super();
    this.timer = setTimeout(() => {
      if (this.cancelled) return;
      const s = (this.inner = make());
      for (const t of ["open", "message", "close", "error"]) {
        s.addEventListener(t, (ev) => {
          this.readyState = s.readyState;
          const src = ev as unknown as { data?: unknown; code?: number; reason?: string; wasClean?: boolean };
          this.dispatchEvent(Object.assign(new Event(ev.type), { data: src.data, code: src.code, reason: src.reason, wasClean: src.wasClean }));
        });
      }
    }, delay);
  }
  send(d: string) {
    this.inner?.send(d);
  }
  close(code?: number, reason?: string) {
    this.cancelled = true;
    clearTimeout(this.timer);
    if (this.inner) this.inner.close(code, reason);
    else {
      this.readyState = 3;
      this.dispatchEvent(Object.assign(new Event("close"), { code: code ?? 1000, reason: reason ?? "", wasClean: true }));
    }
  }
}

export function installUiTransportHook(o: UiTransportHookOptions, doc: Document = document, win: Window = window): void {
  (win as unknown as { __openclawTransport: unknown }).__openclawTransport = createUiTransport(o);
  doc.documentElement.setAttribute("data-openclaw-id-enabled", "true"); // POLYMIND: remote (see SPIKE RESULT above)
  if (doc.documentElement.getAttribute("data-openclaw-control-ui-base-path") === null) doc.documentElement.setAttribute("data-openclaw-control-ui-base-path", "");
}
