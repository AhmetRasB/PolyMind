// POLYMIND: building blocks shared by the Access / Roles / Apps / Labs / Infrastructure / Exports / Background runs pages.
import type { JSX } from "@solidjs/web";
import { createSignal, Show } from "solid-js";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import {
  RetryAction,
  SettingsLoadingSkeleton,
  SettingsPageHeader,
  SettingsUnavailable,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { registerRouteSubtitlesEnglish } from "../../i18n/locales/en-route-subtitles.ts";
import { getLocale, registerEnglishCatalog, t } from "../../lib/reactive/i18n.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { focusWhenConnected } from "./logic.ts";
import { advertised, bindApp, gatewayConnected, type Notice } from "./rpc.ts";
import { ta } from "./strings.ts";
import "./access.css";

/** Header + workspace + the "this part is not on this gateway" state shared by every page of the family. */
export function PageShell(props: {
  /** Route name of the regular catalogs: `tabs.<name>` / `subtitles.<name>`. */
  name: string;
  /** The read method whose presence says the server has this feature. */
  method: string;
  intro?: string;
  /** A top-level page (not under Settings): its header already shows the page name, no subtitle under it. */
  top?: boolean;
  actions?: JSX.Element;
  notice?: Notice | null;
  onClearNotice?: () => void;
  error?: string | null;
  onRetry?: () => void;
  loading?: boolean;
  ready?: boolean;
  children?: JSX.Element;
}) {
  registerEnglishCatalog(registerRouteSubtitlesEnglish);
  const app = useApplication();
  bindApp(app);
  return (
    <div class="pm-acc-page">
      <SettingsPageHeader title={t(`tabs.${props.name}`)} subtitle={props.top ? undefined : t(`subtitles.${props.name}`)} actions={props.actions} />
      <SettingsWorkspace>
        {/* While the connection is down nothing is advertised: say "connecting", not "not available". */}
        <Show
          when={advertised(props.method)}
          fallback={<SettingsUnavailable message={gatewayConnected() ? ta("unavailable") : ta("reconnecting")} />}
        >
          <div class="pm-acc-stack">
            <Show when={props.intro}>
              <p class="pm-acc-hint">{props.intro}</p>
            </Show>
            <Show when={props.notice}>
              {(n) => (
                <InlineAlert tone={n().tone} onDismiss={props.onClearNotice} dismissLabel={ta("close")}>
                  {n().text}
                </InlineAlert>
              )}
            </Show>
            <Show when={props.error}>
              {(e) => (
                <InlineAlert tone="danger" action={props.onRetry ? <RetryAction onRetry={props.onRetry} label={ta("retry")} /> : undefined}>
                  {e()}
                </InlineAlert>
              )}
            </Show>
            <Show when={props.ready} fallback={<Show when={!props.error}><SettingsLoadingSkeleton rows={4} /></Show>}>
              {props.children}
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}

/** A button that asks "are you sure?" in place before it does anything. */
export function ConfirmButton(props: {
  label: string;
  message: string;
  confirmLabel?: string;
  onConfirm: () => void | Promise<void>;
  class?: string;
  danger?: boolean;
  disabled?: boolean;
}) {
  const [open, setOpen] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  /** Keyboard users keep their place: the question takes the focus, Esc cancels, and the button gets it back. */
  let returnFocus = false;
  // Plain flag, not the signal: a double click on the confirm button must run the action once.
  let running = false;
  const close = (refocus: boolean) => {
    returnFocus = refocus;
    setOpen(false);
  };
  // The ref runs before the element is in the page, so wait until it is (a plain microtask was too early).
  // An element that never arrives (the confirm closed at once) just stops the wait after a few frames.
  const focusSoon = (el: HTMLElement) => void focusWhenConnected(el);
  return (
    <span class="pm-acc-confirm">
      <Show
        when={open()}
        fallback={
          <button
            type="button"
            class={props.class ?? "btn btn--sm btn--ghost"}
            disabled={props.disabled}
            ref={(el) => {
              if (returnFocus) {
                returnFocus = false;
                focusSoon(el);
              }
            }}
            onClick={() => setOpen(true)}
          >
            {props.label}
          </button>
        }
      >
        <span
          class="pm-acc-confirm__box"
          role="group"
          aria-label={props.message}
          onKeyDown={(e) => {
            if (e.key === "Escape" && !running) {
              e.preventDefault();
              e.stopPropagation();
              close(true);
            }
          }}
        >
          <span class="pm-acc-confirm__text">{props.message}</span>
          <button
            type="button"
            class={props.danger ? "btn btn--sm danger" : "btn btn--sm primary"}
            disabled={busy()}
            ref={(el) => {
              if (!props.danger) {
                focusSoon(el);
              }
            }}
            onClick={async () => {
              if (running) {
                return;
              }
              running = true;
              setBusy(true);
              try {
                await props.onConfirm();
              } finally {
                running = false;
                setBusy(false);
                close(false);
              }
            }}
          >
            {props.confirmLabel ?? ta("confirm")}
          </button>
          {/* A dangerous question starts on Cancel, so a second Enter never deletes by accident. */}
          <button
            type="button"
            class="btn btn--sm btn--ghost"
            disabled={busy()}
            ref={(el) => {
              if (props.danger) {
                focusSoon(el);
              }
            }}
            onClick={() => close(true)}
          >
            {ta("cancel")}
          </button>
        </span>
      </Show>
    </span>
  );
}

/** `Date` as a short local time, in the language of the UI (not the browser's: a Turkish UI shows Turkish month names). */
export function when(ms: number | null | undefined): string {
  if (!ms) {
    return "";
  }
  try {
    return new Date(ms).toLocaleString(getLocale() === "tr" ? "tr-TR" : undefined, { dateStyle: "medium", timeStyle: "short" });
  } catch {
    return "";
  }
}
