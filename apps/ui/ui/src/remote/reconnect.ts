// Reconnect policy: exponential backoff with jitter (1 s to 60 s) and a pure state machine around it.
// The machine has no timers and no sockets: `reduce` returns the next state plus ONE effect for the driver to run.

export const BACKOFF_MIN_MS = 1_000;
export const BACKOFF_MAX_MS = 60_000;

export class Backoff {
  attempt = 0;
  constructor(
    private readonly minMs = BACKOFF_MIN_MS,
    private readonly maxMs = BACKOFF_MAX_MS,
    private readonly random: () => number = Math.random,
  ) {}
  /** Delay before the next attempt; advances the attempt counter. `floorMs` raises the lower bound (rate limits). */
  next(floorMs = 0): number {
    const base = Math.min(this.maxMs, this.minMs * 2 ** Math.min(this.attempt, 16));
    this.attempt++;
    // +-20 % jitter around the exponential base, then clamped into [min, max].
    const jittered = base * (0.8 + 0.4 * this.random());
    return Math.min(this.maxMs, Math.max(this.minMs, floorMs, jittered));
  }
  reset(): void {
    this.attempt = 0;
  }
}

export type CloseKind =
  | "normal"
  | "local"
  | "revoked"
  | "unauthorized"
  | "terms"
  | "account-deleted"
  | "offline"
  | "rate-limited"
  | "overloaded"
  | "replaced"
  | "timeout"
  | "protocol"
  | "going-away"
  | "network";

/**
 * Close kinds that must NOT be retried automatically: the user has to act (re-pair, sign in, accept terms). `replaced`
 * too: the computer keeps one session per phone, so two tabs that both retry would take it from each other forever; the
 * tab that lost stays parked and offers "Try again" to take it back.
 */
export function isFatalClose(kind: CloseKind): boolean {
  return kind === "revoked" || kind === "unauthorized" || kind === "terms" || kind === "account-deleted" || kind === "local" || kind === "replaced";
}

export function retryFloorMs(kind: CloseKind): number {
  switch (kind) {
    case "rate-limited":
      return 10_000;
    case "overloaded":
      return 3_000;
    case "offline":
      return 5_000; // the desktop is offline: do not hammer it
    default:
      return 0;
  }
}

/** Relay WebSocket close code (docs/REMOTE_CONTRACTS.md 2.9). */
export function classifyWsClose(code: number): CloseKind {
  switch (code) {
    case 1000:
      return "normal";
    case 1001:
      return "going-away";
    case 1013:
      return "overloaded";
    case 4000:
      return "protocol";
    case 4001:
      return "unauthorized";
    case 4002:
      return "timeout";
    case 4003:
      return "terms";
    case 4004:
      return "revoked";
    case 4008:
      return "rate-limited";
    case 4009:
      return "replaced";
    case 4010:
      return "account-deleted";
    default:
      return "network";
  }
}

/** Per-session CLOSE reason byte (docs/REMOTE_CONTRACTS.md 1.3). */
export function classifyCloseReason(byte: number): CloseKind {
  switch (byte) {
    case 0:
      return "normal";
    case 1:
      return "revoked";
    case 2:
      return "unauthorized";
    case 3:
      return "offline";
    case 4:
      return "rate-limited";
    case 5:
      return "protocol";
    case 6:
      return "overloaded";
    case 7:
      return "timeout";
    case 8:
      return "replaced";
    default:
      return "protocol";
  }
}

export type ConnState =
  | { tag: "idle" }
  | { tag: "connecting"; attempt: number }
  | { tag: "open"; attempt: number; established: boolean }
  | { tag: "backoff"; attempt: number; delayMs: number; reason: CloseKind }
  | { tag: "fatal"; reason: CloseKind };

export type ConnEvent =
  | { type: "start" }
  | { type: "opened" }
  | { type: "established" } // first gateway data arrived: the whole stack works
  | { type: "closed"; kind: CloseKind }
  | { type: "timer" }
  | { type: "wake" } // tab visible again, network back, bfcache restore
  | { type: "stop" };

export type ConnEffect =
  | { do: "none" }
  | { do: "connect" }
  | { do: "schedule"; ms: number }
  | { do: "cancel-timer" }
  | { do: "close-socket" }
  | { do: "probe" }; // ping the relay; the driver sends `closed(network)` when no pong arrives

export function reduce(state: ConnState, ev: ConnEvent, backoff: Backoff): [ConnState, ConnEffect] {
  switch (ev.type) {
    case "start":
      if (state.tag === "idle" || state.tag === "fatal") {
        backoff.reset();
        return [{ tag: "connecting", attempt: 0 }, { do: "connect" }];
      }
      return [state, { do: "none" }];
    case "stop":
      return [{ tag: "idle" }, state.tag === "open" || state.tag === "connecting" ? { do: "close-socket" } : { do: "cancel-timer" }];
    case "opened":
      return state.tag === "connecting" ? [{ tag: "open", attempt: state.attempt, established: false }, { do: "none" }] : [state, { do: "none" }];
    case "established":
      if (state.tag === "open" && !state.established) {
        backoff.reset();
        return [{ tag: "open", attempt: 0, established: true }, { do: "none" }];
      }
      return [state, { do: "none" }];
    case "closed": {
      if (state.tag === "idle" || state.tag === "fatal" || state.tag === "backoff") return [state, { do: "none" }];
      if (isFatalClose(ev.kind)) return [{ tag: "fatal", reason: ev.kind }, { do: "cancel-timer" }];
      const attempt = state.tag === "open" || state.tag === "connecting" ? state.attempt + 1 : 1;
      const delayMs = backoff.next(retryFloorMs(ev.kind));
      return [{ tag: "backoff", attempt, delayMs, reason: ev.kind }, { do: "schedule", ms: delayMs }];
    }
    case "timer":
      return state.tag === "backoff" ? [{ tag: "connecting", attempt: state.attempt }, { do: "connect" }] : [state, { do: "none" }];
    case "wake":
      if (state.tag === "open") return [state, { do: "probe" }];
      // Waiting in backoff while the phone slept: the wait is stale, try now (counts as a fresh attempt).
      if (state.tag === "backoff" && state.reason !== "rate-limited") return [{ tag: "connecting", attempt: state.attempt }, { do: "connect" }];
      return [state, { do: "none" }];
  }
}

/** Runs the machine with real timers. `connect` must report back through the returned handle. */
export class ConnectionDriver {
  state: ConnState = { tag: "idle" };
  private timer: ReturnType<typeof setTimeout> | undefined;
  readonly backoff: Backoff;
  constructor(
    private readonly hooks: {
      connect: () => void;
      closeSocket: () => void;
      probe: () => void;
      onState: (s: ConnState) => void;
    },
    backoff: Backoff = new Backoff(),
  ) {
    this.backoff = backoff;
  }
  dispatch(ev: ConnEvent): void {
    const [next, eff] = reduce(this.state, ev, this.backoff);
    const changed = next !== this.state;
    this.state = next;
    switch (eff.do) {
      case "connect":
        clearTimeout(this.timer);
        this.hooks.connect();
        break;
      case "schedule":
        clearTimeout(this.timer);
        this.timer = setTimeout(() => this.dispatch({ type: "timer" }), eff.ms);
        break;
      case "cancel-timer":
        clearTimeout(this.timer);
        break;
      case "close-socket":
        clearTimeout(this.timer);
        this.hooks.closeSocket();
        break;
      case "probe":
        this.hooks.probe();
        break;
      case "none":
        break;
    }
    if (changed) this.hooks.onState(next);
  }
}
