import { lazy, Loading } from "solid-js";
import type { ConfirmDialogChoice } from "./confirm-dialog-types.ts";
import type { ConfirmDialogViewOptions } from "./confirm-dialog-view.tsx";
import { abortOnHistoryNavigation } from "./dialog-guards.ts";
import { withPromiseModalHost } from "./promise-modal-host.ts";

const ConfirmDialogView = lazy(() => import("./confirm-dialog-view.tsx"), {
  export: "ConfirmDialogView",
});
let confirmationActive = false;

export function presentConfirmDialog(
  options: ConfirmDialogViewOptions,
): Promise<ConfirmDialogChoice> {
  if (confirmationActive) {
    return Promise.resolve(null);
  }
  confirmationActive = true;
  // POLYMIND: shell (browser Back closes the dialog; it stayed open over the next page)
  const history = abortOnHistoryNavigation(options.signal);
  return withPromiseModalHost<ConfirmDialogChoice>(
    { signal: history.signal, value: null },
    ({ render, finish }) => {
      render(() => (
        <Loading>
          <ConfirmDialogView options={options} finish={finish} />
        </Loading>
      ));
      return ConfirmDialogView.preload().then(() => undefined);
    },
  ).finally(() => {
    history.dispose();
    confirmationActive = false;
  });
}
