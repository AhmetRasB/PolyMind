// POLYMIND: a page whose code is loaded on first visit cannot open while the app's server is unreachable. The old page
// stayed on screen and only a notice said why (S2-102). A route wrapped here opens at once with an offline state and
// shows the real page as soon as its code can be loaded.

import type { JSX } from "@solidjs/web";
import { createSignal, onSettled, Show, untrack } from "solid-js";
import type { SolidRouteProps } from "../app-route-types.tsx";
import { PanelErrorState } from "../components/solid/lazy-view-error.tsx";
import { t } from "../lib/reactive/i18n.ts";
import { isStaleChunkImportError, retryFailedControlUiImport } from "./stale-chunk-reload.ts";

type RouteView<Data> = (props: SolidRouteProps<Data>) => JSX.Element;
type RouteModule<Data> = { renderSolid: RouteView<Data> };
type Retry = typeof retryFailedControlUiImport;

/** Loads code; when it cannot be fetched, waits for the server and loads it then. Other errors are thrown. */
export function importWhenReachable<T>(
  load: () => Promise<T>,
  signal: AbortSignal,
  retry: Retry = retryFailedControlUiImport,
): Promise<T> {
  return load().catch((error: unknown) => retry(error, load, signal));
}

/** Waits until the page can be loaded; reports nothing after the returned function was called. */
export function waitForRouteModule<Data>(
  error: unknown,
  load: () => Promise<RouteModule<Data>>,
  done: { loaded: (module: RouteModule<Data>) => void; failed: (error: unknown) => void },
  retry: Retry = retryFailedControlUiImport,
): () => void {
  const controller = new AbortController();
  const { signal } = controller;
  void retry(error, load, signal).then(
    (module) => {
      if (!signal.aborted) {
        done.loaded(module);
      }
    },
    (failure: unknown) => {
      if (!signal.aborted) {
        done.failed(failure);
      }
    },
  );
  return () => controller.abort();
}

function OfflineRoute<Data>(props: {
  error: unknown;
  load: () => Promise<RouteModule<Data>>;
  known: () => RouteModule<Data> | undefined;
  onLoaded: (module: RouteModule<Data>) => void;
  page: SolidRouteProps<Data>;
}) {
  const [view, setView] = createSignal<RouteModule<Data> | undefined>(untrack(() => props.known()));
  const [failure, setFailure] = createSignal<{ error: unknown } | undefined>(undefined);
  onSettled(() => {
    if (props.known()) {
      return undefined;
    }
    return waitForRouteModule(props.error, props.load, {
      loaded: (module) => {
        props.onLoaded(module);
        setView(module);
      },
      failed: (error) => setFailure({ error }),
    });
  });
  const offline = () => {
    const failed = failure();
    if (failed) {
      throw failed.error; // the outlet shows its load error with a Reload button
    }
    return (
      <PanelErrorState
        role="status"
        title={t("common.offline")}
        subtitle={t("lazyView.waitingForServer")}
      />
    );
  };
  return (
    <Show when={view()} fallback={<>{offline()}</>}>
      {(loaded) => {
        const View = loaded().renderSolid;
        return (
          <View
            data={props.page.data}
            loaderPending={props.page.loaderPending}
            presented={props.page.presented}
          />
        );
      }}
    </Show>
  );
}

/** Loads a page's module; when its code cannot be fetched, a module that shows the offline state. */
export async function loadRouteOrOffline<Data>(
  load: () => Promise<RouteModule<Data>>,
): Promise<RouteModule<Data>> {
  try {
    return await load();
  } catch (error) {
    if (!isStaleChunkImportError(error)) {
      throw error;
    }
    // The router keeps this module for the route, so it remembers the real page for the next visit.
    let known: RouteModule<Data> | undefined;
    return {
      renderSolid: (props) => (
        <OfflineRoute
          error={error}
          load={load}
          known={() => known}
          onLoaded={(module) => (known = module)}
          page={props}
        />
      ),
    };
  }
}
