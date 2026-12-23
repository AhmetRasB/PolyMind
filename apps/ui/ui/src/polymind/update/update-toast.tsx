// POLYMIND: update. Non-blocking corner popup ("Polymind X is available"), the "stop running tasks?" dialog and the
// "Updated to X" notice. Mounted once in the app shell. Starts the update watcher (silent checks).
import { createMemo, For, onSettled, Show } from "solid-js";
import { useOptionalApplication } from "../../lib/reactive/context.ts";
import {
  acknowledgeUpdated, cancelWarning, closePopup, installAndRestart, popupClosed, restartNow, retryInstall, skipVersion,
  snoozeVersion, startUpdateWatcher, updateBusy, updateCallError, updateState, updateWarning,
} from "./store.ts";
import { clampPercent, notesPreview, popupMode, runningBreakdown } from "./logic.ts";
import { createPopupFocus, isPopupEscape, openInTopLayer } from "./popup-focus.ts";
import { errorWords, kindLabel, percentText, sizeText, tu } from "./strings.ts";
import "./update.css";

export function UpdateProgressBar(props: { percent: number | null; label: string }) {
  return (
    <div
      class={["pm-upd-bar", { "pm-upd-bar--indeterminate": props.percent === null }]}
      role="progressbar"
      aria-label={props.label}
      aria-valuemin="0"
      aria-valuemax="100"
      aria-valuenow={props.percent ?? undefined}
    >
      <div class="pm-upd-bar__fill" style={{ width: props.percent === null ? "40%" : `${clampPercent(props.percent)}%` }} />
    </div>
  );
}

export function UpdateToast() {
  const app = useOptionalApplication();
  onSettled(() => {
    if (app) {
      startUpdateWatcher(app);
    }
  });
  const s = updateState;
  const mode = createMemo(() => popupMode(s(), popupClosed()));
  // "Available" names the newest found version; a leftover installVersion from an earlier failed install would name an
  // older one (and Later / Skip would act on it). Download, ready and failed name the version being installed.
  const version = () => (mode() === "available" ? s()?.version : (s()?.installVersion ?? s()?.version)) ?? "";
  const lines = createMemo(() => notesPreview(s()?.notes, 4));
  const percent = () => s()?.progress?.percent ?? null;

  // Keyboard: Esc inside the popup closes it, and closing gives focus back (see popup-focus.ts).
  let stack: HTMLDivElement | undefined;
  const focus = createPopupFocus({
    doc: () => document,
    fallback: () => {
      const main = document.getElementById("control-ui-main");
      if (main && !main.hasAttribute("tabindex")) {
        main.setAttribute("tabindex", "-1"); // as the skip link does: <main> can take focus without joining Tab order
      }
      return main;
    },
  });
  const focusInside = () => Boolean(stack?.contains(document.activeElement));
  const dismiss = (close: () => void | Promise<void>) => void focus.dismiss(close, focusInside());
  /** What Esc does in each state: the popup's own "Later" / "Hide" / "Close" / "OK". */
  const escapeAction = (target: EventTarget | null): (() => void | Promise<void>) | null => {
    const section = (target as Element | null)?.closest?.("[data-testid^='update-']");
    if (section?.getAttribute("data-testid") === "update-updated") {
      return acknowledgeUpdated;
    }
    const m = mode();
    if (m === "hidden") {
      return null;
    }
    return m === "available" ? () => snoozeVersion(version()) : closePopup;
  };

  return (
    <>
      <div
        ref={stack}
        class="pm-upd-stack"
        aria-live="polite"
        onFocusIn={(e) => focus.enter(e.relatedTarget, (n) => Boolean(stack?.contains(n as Node)))}
        onKeyDown={(e) => {
          if (!isPopupEscape(e)) {
            return;
          }
          const action = escapeAction(e.target);
          if (action) {
            e.preventDefault();
            e.stopPropagation();
            dismiss(action);
          }
        }}
      >
        <Show when={s()?.updated}>
          {(u) => (
            <section class="pm-upd" role="status" data-testid="update-updated">
              <h3 class="pm-upd__title">{tu("updatedTitle", { version: u().version })}</h3>
              <Show when={notesPreview(u().notes, 4).length > 0}>
                <p class="pm-upd__sub">{tu("updatedHint")}</p>
                <ul class="pm-upd__notes">
                  <For each={notesPreview(u().notes, 4)}>{(l) => <li>{l}</li>}</For>
                </ul>
              </Show>
              <div class="pm-upd__actions">
                <button type="button" class="btn btn--sm primary" onClick={() => dismiss(acknowledgeUpdated)}>
                  {tu("ok")}
                </button>
              </div>
            </section>
          )}
        </Show>

        <Show when={mode() !== "hidden"}>
          <section class="pm-upd" role="status" data-testid="update-popup" data-mode={mode()}>
            <Show when={mode() === "available"}>
              <h3 class="pm-upd__title">{tu("availableTitle", { version: version() })}</h3>
              <p class="pm-upd__sub">{tu("availableSub", { current: s()?.current ?? "" })}</p>
              <Show when={lines().length > 0}>
                <ul class="pm-upd__notes">
                  <For each={lines()}>{(l) => <li>{l}</li>}</For>
                </ul>
              </Show>
              <div class="pm-upd__actions">
                <button type="button" class="btn btn--sm primary" disabled={updateBusy() !== null} onClick={() => void installAndRestart()}>
                  {tu("updateNow")}
                </button>
                <button type="button" class="btn btn--sm" onClick={() => dismiss(() => snoozeVersion(version()))}>
                  {tu("later")}
                </button>
                <button type="button" class="btn btn--sm pm-upd__link" onClick={() => dismiss(() => skipVersion(version()))}>
                  {tu("skip")}
                </button>
              </div>
            </Show>

            <Show when={mode() === "downloading"}>
              <h3 class="pm-upd__title">{tu("downloadingTitle", { version: version() })}</h3>
              <UpdateProgressBar percent={percent()} label={tu("progressLabel")} />
              <p class="pm-upd__sub">
                <Show when={percent() !== null} fallback={sizeText(s()?.progress?.downloaded ?? 0)}>
                  {percentText(percent() ?? 0)}
                  <Show when={s()?.progress?.total}>{(t) => <> · {sizeText(s()?.progress?.downloaded ?? 0)} / {sizeText(t())}</>}</Show>
                </Show>
              </p>
              <p class="pm-upd__sub">{tu("downloadingHint")}</p>
              <div class="pm-upd__actions">
                <button type="button" class="btn btn--sm" onClick={() => dismiss(closePopup)}>
                  {tu("hide")}
                </button>
              </div>
            </Show>

            <Show when={mode() === "ready"}>
              <h3 class="pm-upd__title">{tu("readyTitle", { version: version() })}</h3>
              <p class="pm-upd__sub">{tu("readyHint")}</p>
              <div class="pm-upd__actions">
                <button type="button" class="btn btn--sm primary" disabled={updateBusy() !== null} onClick={() => void restartNow(false)}>
                  {tu("restart")}
                </button>
                <button type="button" class="btn btn--sm" onClick={() => dismiss(closePopup)}>
                  {tu("later")}
                </button>
              </div>
            </Show>

            <Show when={mode() === "restarting"}>
              <h3 class="pm-upd__title">{tu("restarting")}</h3>
              <UpdateProgressBar percent={null} label={tu("restarting")} />
              <div class="pm-upd__actions">
                <button type="button" class="btn btn--sm" onClick={() => dismiss(closePopup)}>
                  {tu("close")}
                </button>
              </div>
            </Show>

            <Show when={mode() === "failed"}>
              <h3 class="pm-upd__title">{tu("failedTitle")}</h3>
              <p class="pm-upd__error" role="alert">{errorWords(s()?.error?.code, s()?.error?.detail)}</p>
              <div class="pm-upd__actions">
                <button type="button" class="btn btn--sm primary" disabled={updateBusy() !== null} onClick={() => void retryInstall()}>
                  {tu("retry")}
                </button>
                <button type="button" class="btn btn--sm" onClick={() => dismiss(closePopup)}>
                  {tu("close")}
                </button>
              </div>
            </Show>
            <Show when={updateCallError() && mode() !== "failed"}>
              <p class="pm-upd__error" role="alert">{updateCallError()}</p>
            </Show>
          </section>
        </Show>
      </div>

      <Show when={updateWarning()}>
        {(w) => {
          const running = () => w().running;
          let cancel: HTMLButtonElement | undefined;
          let dialog: HTMLDialogElement | undefined;
          onSettled(() => {
            // Top layer: stays above any open modal (S2-137).
            if (dialog) {
              openInTopLayer(dialog);
            }
            cancel?.focus();
          });
          // Tab and Shift+Tab stay inside the dialog (showModal makes the page inert, but Tab can still reach the
          // browser's own controls, and the fallback path has no inert page at all).
          const trapTab = (e: KeyboardEvent) => {
            if (e.key !== "Tab" || !dialog) {
              return;
            }
            const items = [...dialog.querySelectorAll<HTMLElement>("button:not([disabled]), [href], [tabindex]:not([tabindex='-1'])")];
            const first = items[0];
            const last = items[items.length - 1];
            if (!first || !last) {
              return;
            }
            const active = document.activeElement;
            if (e.shiftKey && (active === first || !dialog.contains(active))) {
              e.preventDefault();
              last.focus();
            } else if (!e.shiftKey && (active === last || !dialog.contains(active))) {
              e.preventDefault();
              first.focus();
            }
          };
          return (
            <dialog
              ref={dialog}
              class="pm-upd-dialog"
              role="alertdialog"
              aria-modal="true"
              aria-labelledby="pm-upd-warn-title"
              data-testid="update-warning"
              // A click on the dimmed area lands on the <dialog> itself; clicks on the content land on the inner box.
              onClick={(e) => {
                if (e.target === dialog) {
                  cancelWarning();
                }
              }}
              // Esc on a modal <dialog> fires "cancel" and would close it natively; the store decides instead.
              onCancel={(e) => {
                e.preventDefault();
                cancelWarning();
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  cancelWarning();
                } else {
                  trapTab(e);
                }
              }}
            >
              <div class="pm-upd-dialog__box">
                <h3 id="pm-upd-warn-title" class="pm-upd__title">
                  {running().total === 1 ? tu("warnTitleOne") : tu("warnTitle", { count: running().total })}
                </h3>
                <p class="pm-upd__sub">{tu("warnBody")}</p>
                <ul class="pm-upd__notes">
                  <For each={runningBreakdown(running())}>{(k) => <li>{kindLabel(k.key, k.count)}</li>}</For>
                </ul>
                <p class="pm-upd__sub">{tu("warnDrafts")}</p>
                <div class="pm-upd__actions">
                  <button type="button" class="btn btn--sm primary" ref={cancel} onClick={cancelWarning}>
                    {tu("cancel")}
                  </button>
                  <button type="button" class="btn btn--sm danger" disabled={updateBusy() !== null} onClick={() => void restartNow(true)}>
                    {tu("updateAnyway")}
                  </button>
                </div>
              </div>
            </dialog>
          );
        }}
      </Show>
    </>
  );
}
