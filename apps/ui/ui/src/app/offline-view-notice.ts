// POLYMIND: a page's code is loaded on first visit. While the app's server is unreachable that load waits (see
// stale-chunk-reload.ts retryFailedControlUiImport), so the old page stayed on screen with no reason given
// (S2-102). This notice says why and goes away once the page can load.

import { t } from "../i18n/index.ts";
import { showToast, type ToastOptions } from "../lib/toast.ts";

export const OFFLINE_VIEW_NOTICE_KEY = "polymind-offline-view";

/** Shows the "waiting for the app" notice; call the returned function when the wait ends. */
export function showOfflineViewNotice(show: (options: ToastOptions) => unknown = showToast): () => void {
  const controller = new AbortController();
  show({
    severity: "warning",
    dedupeKey: OFFLINE_VIEW_NOTICE_KEY,
    message: t("lazyView.waitingForServer"),
    durationMs: null,
    signal: controller.signal,
  });
  return () => controller.abort();
}
