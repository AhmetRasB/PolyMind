// POLYMIND: gateway access for the hub pages: a reactive connection handle, a loader with a refresh guard, and event refresh.
import { createEffect, createSignal, onCleanup } from "solid-js";
import { formatUiError } from "../../lib/format-error.ts";
import { gatewayTransportErrorCode } from "@openclaw/gateway-client/browser";
import { localizeErrorValue, localizeServerError, serverCodeText } from "./server-errors.ts";
import { usePolymindGateway } from "../coding/rpc.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { useApplication } from "../../lib/reactive/context.ts";

export type Gw = ReturnType<typeof usePolymindGateway>;

/** Gateway handle that re-evaluates `advertised()` when the `hello` frame lands. */
export function useHubGateway() {
  const app = useApplication();
  trackGateway(app);
  const gw = usePolymindGateway();
  return {
    app,
    gw,
    advertised: (method: string) => {
      gatewayRevision();
      return gw.advertised(method);
    },
  };
}

/** Error text for the UI: raw transport and server texts go through the shared mapping (plain words, Turkish UI). */
export function errText(e: unknown): string {
  if (gatewayTransportErrorCode(e) || serverCodeText(e)) {
    return localizeErrorValue(e);
  }
  return localizeServerError(formatUiError(e) || String(e));
}

/** Loads `fn` into a signal, keeps the last good value while refreshing, ignores stale answers. */
export function createLoader<T>(fn: () => Promise<T>) {
  const [data, setData] = createSignal<T | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let seq = 0;
  // A plain variable, not a signal: Solid batches signal writes, so `loading()` read right after a click in the same
  // tick is still false and five quick clicks on Refresh sent five requests. A visible load joins the one in flight.
  let inflight: Promise<void> | null = null;
  function load(quiet = false): Promise<void> {
    if (inflight && !quiet) {
      return inflight;
    }
    const run = runLoad(quiet);
    if (!quiet) {
      inflight = run;
      void run.finally(() => {
        if (inflight === run) {
          inflight = null;
        }
      });
    }
    return run;
  }
  async function runLoad(quiet: boolean) {
    const mine = ++seq;
    if (!quiet) {
      setLoading(true);
    }
    try {
      const v = await fn();
      if (mine === seq) {
        setData(() => v);
        setError(null);
      }
    } catch (e) {
      if (mine === seq && !quiet) {
        setError(errText(e));
      }
    } finally {
      if (mine === seq) {
        setLoading(false);
      }
    }
  }
  return { data, loading, error, load, setData };
}

/**
 * Decides whether a "gateway is ready" edge should load the page. A deep link or a reconnect flips the gateway
 * snapshot several times within a second (the dashboard loaded its overview 4 times); edges closer than `minGapMs` to
 * the previous load are skipped, unless that load failed.
 */
export function createReadyGate(minGapMs = 3000, now: () => number = Date.now) {
  let last = Number.NEGATIVE_INFINITY;
  return (lastFailed: boolean): boolean => {
    const t = now();
    if (!lastFailed && t - last < minGapMs) {
      return false;
    }
    last = t;
    return true;
  };
}

/** Loads `loader` each time `ready()` turns true (see `createReadyGate`). Must be called in a component body. */
export function loadWhenReady(ready: () => boolean, loader: { load: () => unknown; error: () => string | null }): void {
  const gate = createReadyGate();
  createEffect(ready, (ok) => {
    if (ok && gate(loader.error() !== null)) {
      void loader.load();
    }
  });
}

/** True for the event that says a project was added, renamed or removed in some window (users.rs `projects_changed`). */
export function isProjectsChange(event: string, payload: unknown): boolean {
  return event === "sessions.changed" && (payload as { reason?: unknown } | null | undefined)?.reason === "projects";
}

/** Calls `fn` (debounced) whenever one of `events` arrives; unsubscribes with the component. */
export function refreshOnEvents(gw: Gw, events: readonly string[], fn: () => void, delayMs = 1200) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const off = gw.onEvent((event) => {
    if (events.includes(event)) {
      clearTimeout(timer);
      timer = setTimeout(fn, delayMs);
    }
  });
  onCleanup(() => {
    clearTimeout(timer);
    off();
  });
}
