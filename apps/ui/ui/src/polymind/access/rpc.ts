// POLYMIND: gateway calls shared by the Access / Roles / Apps / Labs / Infrastructure / Exports / Background runs pages.
import { createEffect, createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";

let appRef: ApplicationContext | undefined;

export function bindApp(app: ApplicationContext): ApplicationContext {
  appRef = app;
  trackGateway(app);
  return app;
}

/** True when the server offers `method`. Re-evaluates when the gateway `hello` arrives (deep link / reload). */
export function advertised(method: string): boolean {
  gatewayRevision();
  return appRef ? isGatewayMethodAdvertised(appRef.gateway.snapshot, method) === true : false;
}

/** True while the window is connected to the server. Re-evaluates on every gateway change, like `advertised`. */
export function gatewayConnected(): boolean {
  gatewayRevision();
  return appRef?.gateway.snapshot.phase === "connected";
}

export function call<T>(method: string, params: unknown = {}): Promise<T> {
  const client = appRef?.gateway.snapshot.client;
  if (!client) {
    return Promise.reject(new Error("not connected"));
  }
  return client.request<T>(method, params);
}

export function errorText(error: unknown): string {
  return formatUiError(error) || String(error);
}

export type Loaded<T> = {
  data: () => T | null;
  error: () => string | null;
  loading: () => boolean;
  reload: (silent?: boolean) => Promise<void>;
  set: (value: T | null) => void;
};

/** One read method, loaded when the server offers it and again on `reload()`. Must be called in a component body. */
export function loadOnce<T>(method: string, params: () => unknown = () => ({})): Loaded<T> {
  bindApp(useApplication());
  const [data, setData] = createSignal<T | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [loading, setLoading] = createSignal(false);
  let serial = 0;
  async function reload(silent = false) {
    const mine = ++serial;
    if (!silent) {
      setLoading(true);
    }
    try {
      const value = await call<T>(method, params());
      if (mine === serial) {
        // Function form: a generic `T` could itself be a function, which the setter would call.
        setData(() => value as T);
        setError(null);
      }
    } catch (e) {
      if (mine === serial) {
        setError(errorText(e));
      }
    } finally {
      if (mine === serial) {
        setLoading(false);
      }
    }
  }
  createEffect(
    () => advertised(method),
    (ok) => {
      if (ok) {
        void reload();
      }
    },
  );
  return { data, error, loading, reload, set: setData };
}

export type Notice = { tone: "success" | "danger" | "info"; text: string };

export function createNotice() {
  const [notice, setNotice] = createSignal<Notice | null>(null);
  return {
    notice,
    clear: () => setNotice(null),
    say: (tone: Notice["tone"], text: string) => setNotice({ tone, text }),
    fail: (e: unknown) => setNotice({ tone: "danger", text: errorText(e) }),
  };
}
