// POLYMIND: Remote access dialogs opened from the Access card: sign in (GitHub device code or email code) and pair a phone
// (QR or short code, countdown, approve or deny with a scope).
import { createEffect, createMemo, createSignal, Show, onSettled } from "solid-js";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { QrCode } from "../../components/solid/qr-code.tsx";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { copyToClipboard } from "../../lib/clipboard.ts";
import { showToast } from "../../lib/toast.ts";
import {
  type PairingOffer,
  type PairingStatus,
  type RemoteDevice,
  type RemoteScope,
  type SignInPoll,
  type SignInPrompt,
  PAIRING_TTL_MS,
  codeDigits,
  deviceNameProblem,
  pairApproveName,
  dangerousFlagApplies,
  countdownText,
  isDisconnectedError,
  isTerminalPairState,
  msLeft,
  nextPollDelayMs,
  pairOfferDead,
  remoteErrorCode,
  remainingShare,
} from "./remote-logic.ts";
import { acquireClock, pairingRevision, refreshAll, refreshDevices, remoteCall, remoteNow } from "./remote-store.ts";
import { remoteErrorText, rs } from "./remote-strings.ts";
import { DangerousToggle, RemoteDialog, ScopeChooser } from "./remote-ui.tsx";

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

// ------------------------------------------------------------------------------------------------ sign in

type SignInEnd = "approved" | "denied" | "expired" | "failed" | "terms";

export function SignInDialog(props: { method: "github" | "email"; email: string; acceptTerms: boolean; onClose: (signedIn: boolean) => void }) {
  const [prompt, setPrompt] = createSignal<SignInPrompt | null>(null);
  const [startError, setStartError] = createSignal<string | null>(null);
  const [end, setEnd] = createSignal<{ kind: SignInEnd; error: string | null } | null>(null);
  const [code, setCode] = createSignal("");
  const [verifying, setVerifying] = createSignal(false);
  const [verifyError, setVerifyError] = createSignal<string | null>(null);
  let disposed = false;
  let finished = false;
  let requestId: string | null = null;
  let run = 0;

  async function begin(): Promise<void> {
    const mine = ++run;
    // "Try again" after a failed poll: the old request may still be open at the relay, so it is given up first. The new
    // attempt starts unfinished, so closing the dialog cancels it.
    if (requestId && !finished) {
      void remoteCall("polymind.remote.signIn.cancel", { requestId }).catch(() => undefined);
    }
    requestId = null;
    finished = false;
    setPrompt(null);
    setStartError(null);
    setEnd(null);
    setCode("");
    setVerifyError(null);
    let p: SignInPrompt;
    try {
      p = await remoteCall<SignInPrompt>("polymind.remote.signIn.start", {
        method: props.method,
        ...(props.method === "email" ? { email: props.email.trim() } : {}),
        acceptTerms: props.acceptTerms,
      });
    } catch (e) {
      if (mine === run && !disposed) {
        setStartError(remoteErrorCode(e) === "REMOTE_TERMS_REQUIRED" ? rs("siTerms") : rs("siStartFailed", { error: remoteErrorText(e) }));
      }
      return;
    }
    if (disposed || mine !== run) {
      void remoteCall("polymind.remote.signIn.cancel", { requestId: p.requestId }).catch(() => undefined);
      return;
    }
    requestId = p.requestId;
    setPrompt(p);
    void poll(p, mine);
  }

  async function poll(p: SignInPrompt, mine: number): Promise<void> {
    let interval: number | null = p.intervalSecs;
    let slow = false;
    while (!disposed && mine === run) {
      await sleep(nextPollDelayMs(interval, slow));
      if (disposed || mine !== run) {
        return;
      }
      let r: SignInPoll;
      try {
        r = await remoteCall<SignInPoll>("polymind.remote.signIn.poll", { requestId: p.requestId });
      } catch (e) {
        // Not `finished`: the request may still be open at the relay, and closing the dialog must cancel it.
        if (!disposed && mine === run) {
          setEnd({ kind: "failed", error: remoteErrorText(e) });
        }
        return;
      }
      if (disposed || mine !== run) {
        return;
      }
      slow = r.status === "slow_down";
      interval = r.intervalSecs ?? interval;
      if (r.status === "pending" || r.status === "slow_down") {
        continue;
      }
      finished = true;
      if (r.status === "approved") {
        await refreshAll();
        showToast({ message: rs("siApproved"), severity: "success" });
        props.onClose(true);
        return;
      }
      // `error` is a relay code (for example UPSTREAM_ERROR): shown as a sentence, never as the code.
      setEnd({ kind: r.status === "terms_required" ? "terms" : r.status, error: r.error ? remoteErrorText({ details: { relayCode: r.error } }) : null });
      return;
    }
  }

  // A plain flag, not `verifying()`: Enter and a click in the same tick both read the signal before its write lands.
  let verifyingNow = false;
  async function verify(): Promise<void> {
    if (verifyingNow) {
      return;
    }
    const digits = codeDigits(code());
    if (digits.length !== 8 || !requestId) {
      setVerifyError(rs("siCodeInvalid"));
      return;
    }
    verifyingNow = true;
    setVerifying(true);
    setVerifyError(null);
    try {
      await remoteCall("polymind.remote.signIn.verify", { requestId, code: digits });
    } catch (e) {
      setVerifyError(remoteErrorText(e));
    } finally {
      verifyingNow = false;
      setVerifying(false);
    }
  }

  const [copied, setCopied] = createSignal(false);
  async function copyCode(value: string | null): Promise<void> {
    if (value && (await copyToClipboard(value))) {
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    }
  }

  onSettled(() => {
    void begin();
    return () => {
      disposed = true;
      if (requestId && !finished) {
        void remoteCall("polymind.remote.signIn.cancel", { requestId }).catch(() => undefined);
      }
    };
  });

  const endText = () => {
    const e = end();
    if (!e) {
      return "";
    }
    switch (e.kind) {
      case "denied":
        return rs("siDenied");
      case "expired":
        return rs("siExpired");
      case "terms":
        return rs("siTerms");
      default:
        return e.error ? rs("siFailed", { error: e.error }) : rs("siFailedPlain");
    }
  };

  return (
    <RemoteDialog
      title={rs("siTitle")}
      width="480px"
      testId="remote-signin"
      onClose={() => props.onClose(false)}
      footer={
        <>
          <Show when={end() || startError()}>
            <button type="button" class="btn" onClick={() => void begin()}>
              {rs("tryAgain")}
            </button>
          </Show>
          <button type="button" class="btn" onClick={() => props.onClose(false)}>
            {end() || startError() ? rs("close") : rs("cancel")}
          </button>
        </>
      }
    >
      <Show when={startError()}>{(m) => <InlineAlert tone="danger">{m()}</InlineAlert>}</Show>
      <Show when={end()}>
        <InlineAlert tone="danger">{endText()}</InlineAlert>
      </Show>
      <Show when={!startError() && !end()}>
        <Show when={prompt()} fallback={<p class="pm-acc-hint">{rs("pairStarting")}</p>}>
          {(p) => (
            <Show
              when={p().method === "github"}
              fallback={
                <div class="pm-rm-stack">
                  <p class="pm-acc-hint pm-rm-wrap">{rs("siEmailSent", { email: props.email.trim() })}</p>
                  <p class="pm-acc-hint">{rs("siEmailStep")}</p>
                  <form
                    class="pm-rm-inline"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void verify();
                    }}
                  >
                    <input
                      class="input pm-rm-code-input"
                      type="text"
                      inputmode="numeric"
                      autocomplete="one-time-code"
                      aria-label={rs("siCodeInput")}
                      placeholder="00000000"
                      maxlength="12"
                      // The field the user needs next: focused as soon as it appears.
                      ref={(el) => queueMicrotask(() => el.focus())}
                      value={code()}
                      onInput={(e) => setCode(e.currentTarget.value)}
                    />
                    <button type="submit" class="btn primary" disabled={verifying() || codeDigits(code()).length !== 8}>
                      {verifying() ? rs("siVerifying") : rs("siVerify")}
                    </button>
                  </form>
                  <Show when={verifyError()}>{(m) => <InlineAlert tone="danger">{m()}</InlineAlert>}</Show>
                </div>
              }
            >
              <div class="pm-rm-stack">
                <p class="pm-acc-hint">{rs("siGithubStep")}</p>
                <div class="pm-rm-bigcode" role="group" aria-label={rs("siCodeLabel")}>
                  <span class="pm-rm-bigcode__label">{rs("siCodeLabel")}</span>
                  <span class="pm-rm-bigcode__value" data-testid="remote-signin-code">
                    {p().userCode}
                  </span>
                  <button type="button" class="btn btn--sm btn--ghost" onClick={() => void copyCode(p().userCode)}>
                    {copied() ? rs("copied") : rs("copy")}
                  </button>
                </div>
                <Show when={p().verificationUri}>
                  {(href) => (
                    <a class="btn primary pm-rm-linkbtn" href={href()} target="_blank" rel="noopener noreferrer">
                      {rs("siOpenGithub")}
                    </a>
                  )}
                </Show>
              </div>
            </Show>
          )}
        </Show>
        <p class="pm-rm-waiting" role="status" aria-live="polite">
          <span class="pm-rm-spinner" aria-hidden="true" />
          {props.method === "email" ? rs("siWaitingEmail") : rs("siWaiting")}
        </p>
      </Show>
    </RemoteDialog>
  );
}

// ------------------------------------------------------------------------------------------------ pairing

type PairMode = "qr" | "short_code";

export function PairDialog(props: { onClose: () => void }) {
  const [mode, setMode] = createSignal<PairMode>("qr");
  const [offer, setOffer] = createSignal<PairingOffer | null>(null);
  const [status, setStatus] = createSignal<PairingStatus | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  /** False when a new code cannot help (phone limit, computer offline): "Get a new code" is not offered then. */
  const [errorRetry, setErrorRetry] = createSignal(true);
  const [busy, setBusy] = createSignal(false);
  const [name, setName] = createSignal<string | null>(null);
  const [scope, setScope] = createSignal<RemoteScope>("chat");
  const [dangerous, setDangerous] = createSignal(false);
  const [expiredLocal, setExpiredLocal] = createSignal(false);
  let disposed = false;
  let run = 0;
  let currentPair: string | null = null;
  let terminal = false;
  let wake: (() => void) | undefined;
  /** The mode asked for last, read by the mode switch: a signal read right after `setMode` would still be the old one. */
  let currentMode: PairMode = "qr";
  /** Approve or Deny is on its way (plain flag: two clicks in one tick both see `busy()` as false). */
  let acting = false;

  const state = () => status()?.state ?? "waiting";
  const deadline = () => status()?.expiresAtMs ?? offer()?.expiresAtMs ?? 0;
  const ttlMs = () => {
    const secs = offer()?.ttlSecs;
    return secs ? secs * 1000 : PAIRING_TTL_MS;
  };
  // Never more than the code's lifetime: the 1 s clock can lag behind the moment the offer was made ("5:01").
  const left = createMemo(() => Math.min(msLeft(deadline(), remoteNow()), ttlMs()));
  // `expiredLocal` is set together with `terminal` (the desktop no longer knows the offer), so it must win over it:
  // otherwise the dead QR code stays up with no way to get a new one.
  const timedOut = () =>
    pairOfferDead({ hasOffer: offer() !== null, terminal, gone: expiredLocal(), deadlineMs: deadline(), leftMs: left(), state: state() });

  function cancelOffer(pairId: string | null): void {
    if (pairId) {
      void remoteCall("polymind.remote.pairing.cancel", { pairId }).catch(() => undefined);
    }
  }

  async function start(next: PairMode): Promise<void> {
    const mine = ++run;
    const previous = currentPair;
    const needCancel = previous !== null && !terminal;
    currentPair = null;
    terminal = false;
    currentMode = next;
    setMode(next);
    setOffer(null);
    setStatus(null);
    setError(null);
    setErrorRetry(true);
    setName(null);
    setScope("chat");
    setDangerous(false);
    setExpiredLocal(false);
    if (needCancel) {
      // One at a time: the old offer is gone before the new one is asked for.
      await remoteCall("polymind.remote.pairing.cancel", { pairId: previous }).catch(() => undefined);
      if (disposed || mine !== run) {
        return;
      }
    }
    let o: PairingOffer;
    try {
      o = (await remoteCall<{ offer: PairingOffer }>("polymind.remote.pairing.start", { mode: next })).offer;
    } catch (e) {
      if (mine === run && !disposed) {
        const code = remoteErrorCode(e);
        if (isDisconnectedError(e)) {
          // This window lost its own connection: a new code cannot help until it is back.
          setError(rs("errNotConnected"));
          setErrorRetry(false);
        } else if (code === "REMOTE_LIMIT_REACHED") {
          setError(rs("pairLimit"));
          setErrorRetry(false);
        } else if (code === "REMOTE_UNAVAILABLE" || code === "REMOTE_NOT_SIGNED_IN") {
          setError(code === "REMOTE_UNAVAILABLE" ? rs("pairOffline") : remoteErrorText(e));
          setErrorRetry(false);
        } else {
          setError(rs("pairStartFailed", { error: remoteErrorText(e) }));
        }
      }
      return;
    }
    if (disposed || mine !== run) {
      cancelOffer(o.pairId);
      return;
    }
    currentPair = o.pairId;
    setOffer(o);
    void poll(o, mine);
  }

  async function poll(o: PairingOffer, mine: number): Promise<void> {
    while (!disposed && mine === run && !terminal) {
      let s: PairingStatus;
      try {
        s = (await remoteCall<{ pairing: PairingStatus }>("polymind.remote.pairing.status", { pairId: o.pairId })).pairing;
      } catch (e) {
        if (!disposed && mine === run) {
          if (remoteErrorCode(e) === "REMOTE_PAIRING_NOT_FOUND") {
            terminal = true;
            setExpiredLocal(true);
          } else {
            setError(remoteErrorText(e));
          }
        }
        return;
      }
      if (disposed || mine !== run) {
        return;
      }
      setStatus(s);
      if (isTerminalPairState(s.state)) {
        terminal = true;
        await finish(s);
        return;
      }
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, s.state === "needs_approval" ? 4000 : 1500);
        wake = () => {
          clearTimeout(timer);
          resolve();
        };
      });
      wake = undefined;
    }
  }

  async function finish(s: PairingStatus): Promise<void> {
    if (s.state === "approved") {
      await refreshDevices();
      return;
    }
    // denied / expired / cancelled / failed: the dialog explains it and offers a new code
  }

  async function approve(): Promise<void> {
    const s = status();
    const o = offer();
    if (!s || !o || acting) {
      return;
    }
    const chosen = pairApproveName(name(), s.candidate?.name);
    // An emptied field means "keep the phone's own name"; anything else must be a name the desktop accepts.
    const problem = chosen === "" ? null : deviceNameProblem(chosen);
    if (problem !== null) {
      setError(problem === "long" ? rs("renameTooLong") : rs("renameInvalid"));
      return;
    }
    acting = true;
    setBusy(true);
    setError(null);
    try {
      const r = await remoteCall<{ device: RemoteDevice }>("polymind.remote.pairing.approve", {
        pairId: o.pairId,
        scope: scope(),
        // The flag means nothing below "approve"; never send it on for a lower scope.
        approveDangerous: dangerous() && dangerousFlagApplies(scope()),
        ...(chosen ? { name: chosen } : {}),
      });
      terminal = true;
      await refreshAll();
      showToast({ message: rs("pairApproved", { name: r.device.name }), severity: "success" });
      props.onClose();
    } catch (e) {
      setError(remoteErrorCode(e) === "REMOTE_LIMIT_REACHED" ? rs("pairLimitApprove") : remoteErrorText(e));
    } finally {
      acting = false;
      setBusy(false);
    }
  }

  async function deny(): Promise<void> {
    const o = offer();
    if (!o || acting) {
      return;
    }
    acting = true;
    setBusy(true);
    try {
      await remoteCall("polymind.remote.pairing.deny", { pairId: o.pairId });
      terminal = true;
      showToast({ message: rs("pairDenied"), severity: "info" });
      props.onClose();
    } catch (e) {
      setError(remoteErrorText(e));
    } finally {
      acting = false;
      setBusy(false);
    }
  }

  /** Turning the dangerous flag on asks first, the same way the phone list does. */
  async function changeDangerous(on: boolean): Promise<void> {
    if (!on) {
      setDangerous(false);
      return;
    }
    const ok = await showConfirmDialog({
      title: rs("pairDangerConfirmTitle"),
      message: rs("dangerousConfirmBody"),
      confirmLabel: rs("dangerousConfirmAction"),
      cancelLabel: rs("cancel"),
      danger: true,
    });
    // The scope may have been lowered while the question was open.
    setDangerous(ok === true && dangerousFlagApplies(scope()));
  }

  onSettled(() => {
    const release = acquireClock();
    void start("qr");
    // A reload or a closed window never unmounts the dialog: give the open offer up then too, so a phone holding the code
    // cannot still ask to pair (best effort, the request may not leave before the page is gone).
    const leave = () => {
      if (currentPair && !terminal) {
        terminal = true;
        cancelOffer(currentPair);
      }
    };
    window.addEventListener("pagehide", leave);
    return () => {
      disposed = true;
      window.removeEventListener("pagehide", leave);
      release();
      wake?.();
      if (currentPair && !terminal) {
        cancelOffer(currentPair);
      }
    };
  });

  // The desktop says something happened with this pairing: look now instead of waiting for the next tick.
  createEffect(
    () => pairingRevision(),
    () => wake?.(),
  );

  const needsApproval = () => state() === "needs_approval" && !terminal;
  // Approved in another window (the offer is shared): say so and stop, instead of showing the dead code again.
  const pairedName = () => status()?.device?.name ?? status()?.candidate?.name ?? null;
  const endMessage = () => {
    switch (state()) {
      case "approved": {
        const n = pairedName();
        return n ? rs("pairApproved", { name: n }) : rs("pairApprovedPlain");
      }
      case "denied":
        return rs("pairDenied");
      case "cancelled":
        return rs("pairCancelled");
      case "expired":
        return rs("pairExpired");
      case "failed":
        return rs("pairFailed");
      default:
        return null;
    }
  };

  return (
    <RemoteDialog
      title={needsApproval() ? rs("pairApproveTitle") : rs("pairTitle")}
      width={needsApproval() ? "560px" : "480px"}
      testId="remote-pair"
      onClose={props.onClose}
      footer={
        <Show
          when={needsApproval()}
          fallback={
            <>
              <Show when={state() !== "approved" && (timedOut() || endMessage() !== null || (error() !== null && errorRetry()))}>
                <button type="button" class="btn" onClick={() => void start(currentMode)}>
                  {rs("pairNewCode")}
                </button>
              </Show>
              <button type="button" class="btn" onClick={props.onClose}>
                {rs("close")}
              </button>
            </>
          }
        >
          <button type="button" class="btn" disabled={busy()} onClick={() => void deny()}>
            {rs("pairDeny")}
          </button>
          <button type="button" class="btn primary" disabled={busy()} onClick={() => void approve()}>
            {rs("pairApprove")}
          </button>
        </Show>
      }
    >
      <Show when={error()}>{(m) => <InlineAlert tone="danger">{m()}</InlineAlert>}</Show>
      <Show
        when={needsApproval()}
        fallback={
          <Show when={offer()} fallback={<Show when={!error()}><p class="pm-acc-hint">{rs("pairStarting")}</p></Show>}>
            {(o) => (
              <Show
                when={!timedOut() && endMessage() === null}
                fallback={<InlineAlert tone={state() === "approved" ? "success" : "warning"}>{endMessage() ?? rs("pairExpired")}</InlineAlert>}
              >
                <div class="pm-rm-stack">
                  <Show
                    when={mode() === "qr"}
                    fallback={
                      <>
                        <p class="pm-acc-hint">{rs("pairShortStep")}</p>
                        <div class="pm-rm-bigcode" role="group" aria-label={rs("pairShortCode")}>
                          <span class="pm-rm-bigcode__label">{rs("pairShortCode")}</span>
                          <span class="pm-rm-bigcode__value" data-testid="remote-pair-code">
                            {o().shortCode}
                          </span>
                        </div>
                      </>
                    }
                  >
                    <p class="pm-acc-hint">{rs("pairQrStep")}</p>
                    <div class="pm-rm-qr">
                      <QrCode value={o().url} label={rs("pairQrAlt")} size="min(240px, 60vw)" />
                    </div>
                  </Show>
                  <div class="pm-rm-countdown" role="timer" aria-label={rs("pairExpiresIn", { t: countdownText(left()) })}>
                    <div class="pm-rm-countdown__bar" aria-hidden="true">
                      <div class="pm-rm-countdown__fill" style={{ width: `${Math.round(remainingShare(deadline(), remoteNow(), ttlMs()) * 100)}%` }} />
                    </div>
                    <span class="pm-rm-countdown__text">{rs("pairExpiresIn", { t: countdownText(left()) })}</span>
                  </div>
                  <p class="pm-rm-waiting" role="status" aria-live="polite">
                    <span class="pm-rm-spinner" aria-hidden="true" />
                    {state() === "connecting" ? rs("pairConnecting") : rs("pairWaiting")}
                  </p>
                  <p class="pm-acc-hint">{mode() === "qr" ? rs("pairSecret") : rs("pairSecretShort")}</p>
                  <button type="button" class="btn btn--sm btn--ghost pm-rm-alt" onClick={() => void start(currentMode === "qr" ? "short_code" : "qr")}>
                    {mode() === "qr" ? rs("pairUseCode") : rs("pairUseQr")}
                  </button>
                </div>
              </Show>
            )}
          </Show>
        }
      >
        <div class="pm-rm-stack">
          {/* At the top: the time left must be in view while deciding, not below the scope cards. */}
          <div class="pm-rm-countdown" role="timer">
            <span class="pm-rm-countdown__text">{rs("pairExpiresIn", { t: countdownText(left()) })}</span>
          </div>
          <Show when={status()?.candidate}>
            {(c) => (
              <>
                <p class="pm-rm-candidate">{rs("pairCandidate", { name: c().name })}</p>
                <Show
                  when={c().comparisonNumber}
                  fallback={<InlineAlert tone="warning">{rs("pairQrNote")}</InlineAlert>}
                >
                  {(num) => (
                    <div class="pm-rm-compare" role="group" aria-label={rs("pairCompare")}>
                      <span>{mode() === "qr" ? rs("pairCompareQr") : rs("pairCompare")}</span>
                      <span class="pm-rm-bigcode__value" data-testid="remote-pair-number">
                        {num()}
                      </span>
                      <span class="pm-acc-hint">{rs("pairCompareHint")}</span>
                    </div>
                  )}
                </Show>
              </>
            )}
          </Show>
          <div class="pm-acc-field">
            <label for="pm-rm-pair-name">{rs("pairNameLabel")}</label>
            <input
              id="pm-rm-pair-name"
              class="input pm-rm-fullinput"
              type="text"
              // Not 64: the browser counts UTF-16 units (32 emoji) and would cut a pasted name silently. Approve checks
              // the length in characters and says so.
              maxlength="256"
              value={name() ?? status()?.candidate?.name ?? ""}
              onInput={(e) => setName(e.currentTarget.value)}
            />
          </div>
          <ScopeChooser
            name="pm-rm-pair-scope"
            value={scope()}
            onChange={(s) => {
              setScope(s);
              if (!dangerousFlagApplies(s)) {
                setDangerous(false);
              }
            }}
          />
          <DangerousToggle
            idPrefix="pm-rm-pair-danger"
            checked={dangerous()}
            scope={scope()}
            onChange={(on) => void changeDangerous(on)}
            label={rs("dangerousToggleNew")}
            help={rs("dangerousHelpNew")}
            helpOn={rs("dangerousHelpNewOn")}
          />
        </div>
      </Show>
    </RemoteDialog>
  );
}
