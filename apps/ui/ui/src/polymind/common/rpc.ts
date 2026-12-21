// POLYMIND: gateway access for the hub pages: a reactive connection handle, a loader with a refresh guard, and event refresh.
import { createSignal, onCleanup } from "solid-js";
import { formatUiError } from "../../lib/format-error.ts";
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

export function errText(e: unknown): string {
  return formatUiError(e) || String(e);
}

/** Loads `fn` into a signal, keeps the last good value while refreshing, ignores stale answers. */
export function createLoader<T>(fn: () => Promise<T>) {
  const [data, setData] = createSignal<T | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let seq = 0;
  async function load(quiet = false) {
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
