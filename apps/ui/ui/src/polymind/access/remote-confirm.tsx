// POLYMIND: desktop confirmation of a phone's dangerous approval. Mounted once in the app shell. When a phone (without the
// "approve dangerous actions" flag) allows something dangerous, the engine is not answered until the user confirms here
// (docs/REMOTE_ACCESS.md section 5). The dialog names the phone and the exact action, counts down 2 minutes (no answer =
// decline) and calls `polymind.remote.confirmApproval`. "Decide later" hides it: a pill on every page and a row on the
// Access card bring it back. This never goes through a remote method.
import { createEffect, createMemo, createSignal, Errored, For, onSettled, Show } from "solid-js";
import { useOptionalApplication } from "../../lib/reactive/context.ts";
import { showToast } from "../../lib/toast.ts";
import { errorText } from "./rpc.ts";
import {
  type Confirmation,
  CONFIRMATION_TIMEOUT_MS,
  confirmationText,
  countdownText,
  dialogConfirmation,
  liveConfirmations,
  msLeft,
  remainingShare,
  remoteErrorCode,
} from "./remote-logic.ts";
import {
  acquireClock,
  answerConfirmation,
  hideConfirmation,
  remoteConfirmations,
  remoteHidden,
  remoteLastEvent,
  remoteNow,
  showConfirmationAgain,
  startRemoteStore,
} from "./remote-store.ts";
import { remoteErrorText, rs } from "./remote-strings.ts";
import { RemoteDialog } from "./remote-ui.tsx";

/** Pending confirmations whose time has not run out. Reads the clock, so it re-evaluates every second while any exist. */
export function pendingConfirmations(): Confirmation[] {
  return liveConfirmations(remoteConfirmations(), remoteNow());
}

function ConfirmationDialog(props: { c: Confirmation; index: number; total: number }) {
  const [busy, setBusy] = createSignal<"allow" | "decline" | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  let decline: HTMLButtonElement | undefined;
  const c = () => props.c;
  const left = createMemo(() => msLeft(c().expiresAtMs, remoteNow()));

  // A plain flag, not `busy()`: two clicks in the same tick both read the signal before its write lands.
  let answering = false;
  async function answer(confirm: boolean): Promise<void> {
    if (answering) {
      return;
    }
    answering = true;
    setBusy(confirm ? "allow" : "decline");
    setError(null);
    try {
      await answerConfirmation(c().approvalId, confirm);
      showToast({ message: confirm ? rs("cfAllowed") : rs("cfDeclined"), severity: confirm ? "success" : "info" });
    } catch (e) {
      const code = remoteErrorCode(e);
      if (code === "REMOTE_BAD_REQUEST" || code === "INVALID_REQUEST" || /not found|no longer|unknown/i.test(errorText(e))) {
        showToast({ message: rs("cfGone"), severity: "warning" });
      } else {
        setError(rs("cfFailed", { error: remoteErrorText(e) }));
      }
    } finally {
      answering = false;
      setBusy(null);
    }
  }

  const what = () => confirmationText(c());

  return (
    <RemoteDialog
      title={rs("cfTitle")}
      width="560px"
      class="pm-rm-confirm"
      testId="remote-confirm"
      closable={false}
      initialFocus={() => decline ?? null}
      onClose={() => hideConfirmation(c().approvalId)}
      footer={
        <>
          <button type="button" class="btn btn--ghost pm-rm-later" disabled={busy() !== null} onClick={() => hideConfirmation(c().approvalId)}>
            {rs("cfHide")}
          </button>
          <button
            type="button"
            class="btn"
            ref={(el) => {
              decline = el;
            }}
            autofocus
            disabled={busy() !== null}
            onClick={() => void answer(false)}
          >
            {rs("cfDecline")}
          </button>
          <button type="button" class="btn danger" disabled={busy() !== null} onClick={() => void answer(true)}>
            {rs("cfAllow")}
          </button>
        </>
      }
    >
      <div class="pm-rm-stack">
        <p class="pm-rm-confirm__intro">{rs("cfIntro", { device: `“${c().deviceName}”` })}</p>
        <Show when={props.total > 1}>
          <p class="pm-acc-hint">{rs("cfCount", { i: props.index + 1, n: props.total })}</p>
        </Show>
        <dl class="pm-rm-facts">
          <dt>{rs("cfFrom")}</dt>
          <dd>{c().deviceName}</dd>
          <dt>{rs("cfWhat")}</dt>
          <dd>
            <span class="pm-rm-kind">{c().kind === "plugin" ? rs("cfKindPlugin") : rs("cfKindExec")}</span>
            {/* The tool name only when it adds something: "demo_cleanup" three times in a row says nothing more. */}
            <Show when={c().toolName && c().toolName !== what() ? c().toolName : null}>
              {(tool) => <span class="pm-rm-kind pm-rm-kind--tool">{tool()}</span>}
            </Show>
            <pre class="pm-rm-code" data-testid="remote-confirm-detail">
              {what()}
            </pre>
          </dd>
          <Show when={c().cwd}>
            {(cwd) => (
              <>
                <dt>{rs("cfWhere")}</dt>
                <dd class="pm-acc-mono">{cwd()}</dd>
              </>
            )}
          </Show>
          <dt>{rs("cfDecision")}</dt>
          <dd class={c().decision === "allow-always" ? "pm-rm-always" : undefined}>{c().decision === "allow-always" ? rs("cfAlways") : rs("cfOnce")}</dd>
        </dl>
        <div class="pm-rm-countdown" role="timer" aria-live="off">
          <div class="pm-rm-countdown__bar" aria-hidden="true">
            <div class="pm-rm-countdown__fill pm-rm-countdown__fill--warn" style={{ width: `${Math.round(remainingShare(c().expiresAtMs, remoteNow(), CONFIRMATION_TIMEOUT_MS) * 100)}%` }} />
          </div>
          <span class="pm-rm-countdown__text" data-testid="remote-confirm-countdown">
            {rs("cfCountdown", { t: countdownText(left()) })}
          </span>
        </div>
        <Show when={error()}>
          {(m) => (
            <p class="pm-rm-error" role="alert">
              {m()}
            </p>
          )}
        </Show>
      </div>
    </RemoteDialog>
  );
}

/**
 * Mounted from the app shell. Renders the dialog and, while the dialog is hidden, the pill. Its own error boundary: a bad
 * confirmation must never replace the whole shell (the user could not answer anything then).
 */
export function RemoteConfirmHost() {
  return (
    <Errored
      fallback={(error, reset) => {
        console.error("remote confirmation view failed", error());
        return (
          <div class="pm-rm-pill" role="alert" data-testid="remote-confirm-broken">
            <span class="pm-rm-pill__dot" aria-hidden="true" />
            <span class="pm-rm-pill__text">{rs("cfBroken")}</span>
            <span class="pm-rm-pill__short">{rs("cfBrokenShort")}</span>
            <button type="button" class="pm-rm-pill__btn" onClick={() => reset()}>
              {rs("tryAgain")}
            </button>
          </div>
        );
      }}
    >
      <ConfirmHostInner />
    </Errored>
  );
}

function ConfirmHostInner() {
  const app = useOptionalApplication();
  onSettled(() => {
    if (app) {
      startRemoteStore(app);
    }
  });
  // The clock only runs while something is waiting.
  createEffect(
    () => remoteConfirmations().length > 0,
    (has) => (has ? acquireClock() : undefined),
  );
  const live = createMemo(() => pendingConfirmations());
  const shown = createMemo(() => dialogConfirmation(live(), remoteHidden()));
  // A request that timed out while nobody answered: say so once (the desktop already declined it).
  createEffect(
    () => remoteLastEvent(),
    (ev) => {
      if (ev && ev.confirmation.state === "expired") {
        showToast({ message: rs("cfExpired", { device: ev.was?.deviceName ?? "" }), severity: "warning" });
      } else if (ev && !ev.mine && ev.was && (ev.confirmation.state === "confirmed" || ev.confirmation.state === "declined")) {
        // Answered in another window (or its phone was revoked there): the dialog here must not just vanish.
        showToast({ message: rs("cfElsewhere", { device: ev.was.deviceName }), severity: "info" });
      }
    },
  );
  return (
    <>
      <Show when={shown()} keyed>
        {(c) => <ConfirmationDialog c={c} index={Math.max(0, live().findIndex((x) => x.approvalId === c.approvalId))} total={live().length} />}
      </Show>
      <Show when={live().length > 0 && !shown()}>
        <div class="pm-rm-pill" role="status" aria-live="polite" data-testid="remote-confirm-pill">
          <span class="pm-rm-pill__dot" aria-hidden="true" />
          <span class="pm-rm-pill__text">
            {live().length === 1 ? rs("cfPill", { device: live()[0]?.deviceName ?? "" }) : rs("cfPillMore", { n: live().length })}
          </span>
          <span class="pm-rm-pill__short">{live().length === 1 ? rs("cfPillShort") : rs("cfPillShortMore", { n: live().length })}</span>
          <span class="pm-rm-pill__time">{countdownText(msLeft(live()[0]?.expiresAtMs ?? 0, remoteNow()))}</span>
          <button
            type="button"
            class="pm-rm-pill__btn"
            onClick={() => {
              for (const c of live()) {
                showConfirmationAgain(c.approvalId);
              }
            }}
          >
            {rs("cfPillReview")}
          </button>
        </div>
      </Show>
    </>
  );
}

/** A row for the Access card: shown while a phone request waits (also after "Decide later"). */
export function ConfirmationsBanner() {
  const live = createMemo(() => pendingConfirmations());
  return (
    <Show when={live().length > 0}>
      <div class="pm-rm-waiting-card" role="alert" data-testid="remote-confirm-banner">
        <div class="pm-rm-waiting-card__text">
          <strong>{rs("cfCardTitle")}</strong>
          <For each={live()} keyed={(c) => c.approvalId}>
            {(c) => <span>{rs("cfCardBody", { device: `“${c().deviceName}”` })}</span>}
          </For>
        </div>
        <button
          type="button"
          class="btn btn--sm primary"
          onClick={() => {
            for (const c of live()) {
              showConfirmationAgain(c.approvalId);
            }
          }}
        >
          {rs("cfOpen")}
        </button>
      </div>
    </Show>
  );
}
