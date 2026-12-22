// POLYMIND: Remote access card of the Access page. Four states: not signed in, signed in (link on/off, settings), pairing
// (dialog) and the list of paired phones. All data comes from `polymind.remote.*` through remote-store.ts.
import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { showInputDialog } from "../../components/input-dialog.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsRow, SettingsSection, SettingsStatus, SettingsToggleRow } from "../../components/solid/settings-ui.tsx";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { showToast } from "../../lib/toast.ts";
import { ConfirmationsBanner } from "./remote-confirm.tsx";
import { PairDialog, SignInDialog } from "./remote-dialogs.tsx";
import {
  type RemoteDevice,
  type RemoteScope,
  TERMS_URL,
  accountLabel,
  deviceNameProblem,
  distinctDeviceNames,
  exportFileName,
  linkTone,
  looksLikeEmail,
  PHONE_LIMIT,
  scopePatch,
} from "./remote-logic.ts";
import {
  refreshAll,
  refreshAllIfStale,
  remoteAcceptTerms,
  remoteAvailable,
  remoteDeleteAccount,
  remoteDevices,
  remoteExport,
  remoteLoadError,
  remoteLocalUp,
  remoteOffered,
  remoteSettings,
  remoteSignOut,
  remoteStatus,
  renameRemoteDevice,
  revokeRemoteDevice,
  setRemoteScope,
  setRemoteSettings,
  startRemoteStore,
} from "./remote-store.ts";
import { dateText, dayText, linkErrorText, remoteErrorText, rs, sinceText } from "./remote-strings.ts";
import { DangerousToggle, ScopeSelect, scopeLabel } from "./remote-ui.tsx";

type Notice = { tone: "success" | "danger" | "info"; text: string };

function downloadJson(name: string, data: unknown): void {
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

function providerWord(provider: string): string {
  return provider === "github" ? rs("providerGithub") : rs("providerEmail");
}

/** "me@example.com · Signed in with GitHub." (only the second half when the desktop has no email to show). */
function accountText(account: { label: string; provider: string } | null): string {
  if (!account) {
    return "";
  }
  const desc = rs("accountDesc", { provider: providerWord(account.provider) });
  const label = accountLabel(account);
  return label ? `${label} · ${desc}` : desc;
}

export function RemoteSection() {
  const app = useApplication();
  startRemoteStore(app);
  onSettled(() => {
    // The store reads everything when it connects; a second full read right after that only doubles the traffic.
    void refreshAllIfStale();
  });
  const [notice, setNotice] = createSignal<Notice | null>(null);
  const [signIn, setSignIn] = createSignal<{ method: "github" | "email"; email: string } | null>(null);
  const [pairing, setPairing] = createSignal(false);
  const fail = (e: unknown) => setNotice({ tone: "danger", text: remoteErrorText(e) });

  return (
    <Show when={remoteOffered()}>
      <SettingsSection title={rs("title")} description={rs("desc")}>
        <Show when={notice()}>
          {(n) => (
            <div class="pm-rm-notice">
              <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={rs("close")}>
                {n().text}
              </InlineAlert>
            </div>
          )}
        </Show>
        <ConfirmationsBanner />
        <Show
          when={remoteStatus()}
          fallback={
            <Show
              when={remoteLoadError()}
              fallback={
                <p class="pm-rm-waiting" role="status" aria-live="polite" data-testid="remote-loading">
                  <span class="pm-rm-spinner" aria-hidden="true" />
                  {rs("loading")}
                </p>
              }
            >
              {(err) => (
                <SettingsRow
                  role="alert"
                  title={rs("loadFailed", { error: err() })}
                  control={
                    <button type="button" class="btn btn--sm" aria-label={`${rs("tryAgain")}: ${rs("title")}`} onClick={() => void refreshAll()}>
                      {rs("tryAgain")}
                    </button>
                  }
                />
              )}
            </Show>
          }
        >
          {(st) => (
            <Show when={remoteAvailable()} fallback={<SettingsRow title={rs("unavailable")} />}>
              <Show when={st().signedIn} fallback={<SignedOut st={st()} onSignIn={(method, email) => setSignIn({ method, email })} />}>
                <SignedIn st={st()} onNotice={setNotice} onFail={fail} onPair={() => setPairing(true)} />
              </Show>
            </Show>
          )}
        </Show>
      </SettingsSection>
      <Show when={signIn()}>
        {(s) => (
          <SignInDialog
            method={s().method}
            email={s().email}
            acceptTerms={true}
            onClose={(signedIn) => {
              setSignIn(null);
              void refreshAll().then(() => {
                const st = remoteStatus();
                if (signedIn && st?.signedIn && !st.enabled) {
                  setNotice({ tone: "info", text: rs("signedInLinkOff") });
                }
              });
            }}
          />
        )}
      </Show>
      <Show when={pairing()}>
        <PairDialog
          onClose={() => {
            setPairing(false);
            void refreshAll();
          }}
        />
      </Show>
    </Show>
  );
}

// ------------------------------------------------------------------------------------------------ state 1

function SignedOut(props: { st: NonNullable<ReturnType<typeof remoteStatus>>; onSignIn: (method: "github" | "email", email: string) => void }) {
  const [accepted, setAccepted] = createSignal(false);
  const [emailMode, setEmailMode] = createSignal(false);
  const [email, setEmail] = createSignal("");
  const [touched, setTouched] = createSignal(false);
  const emailOk = () => looksLikeEmail(email());
  const version = () => props.st.termsVersion;
  return (
    <>
      <SettingsRow title={rs("localOnlyTitle")} description={rs("localOnlyDesc")} />
      <SettingsRow title={rs("cloudTitle")} description={rs("cloudDesc")} />
      <div class="pm-rm-signin" data-testid="remote-signed-out">
        <label class="pm-acc-check pm-rm-terms">
          <input type="checkbox" class="oc-checkbox" checked={accepted()} onChange={(e) => setAccepted(e.currentTarget.checked)} />
          <span>{version() ? rs("termsAccept", { version: version() ?? "" }) : rs("termsAcceptNoVersion")}</span>
        </label>
        <a class="pm-rm-link" href={TERMS_URL} target="_blank" rel="noopener noreferrer">
          {rs("termsLink")}
        </a>
        <div class="pm-acc-actions">
          <button type="button" class="btn primary" disabled={!accepted()} onClick={() => props.onSignIn("github", "")}>
            {rs("signInGithub")}
          </button>
          <button type="button" class="btn" disabled={!accepted()} aria-expanded={emailMode() ? "true" : "false"} onClick={() => setEmailMode(!emailMode())}>
            {rs("signInEmail")}
          </button>
        </div>
        <Show when={!accepted()}>
          <span class="pm-acc-hint">{rs("termsNeeded")}</span>
        </Show>
        <Show when={emailMode() && accepted()}>
          <form
            class="pm-rm-inline"
            novalidate
            onSubmit={(e) => {
              e.preventDefault();
              setTouched(true);
              if (emailOk()) {
                props.onSignIn("email", email().trim());
              }
            }}
          >
            <input
              class="input pm-rm-email"
              type="email"
              autocomplete="email"
              aria-label={rs("emailLabel")}
              aria-invalid={touched() && !emailOk() ? "true" : undefined}
              placeholder={rs("emailPlaceholder")}
              value={email()}
              onInput={(e) => setEmail(e.currentTarget.value)}
            />
            <button type="submit" class="btn primary">
              {rs("emailSend")}
            </button>
          </form>
          <Show when={touched() && !emailOk()}>
            <span class="pm-rm-error" role="alert">
              {rs("emailInvalid")}
            </span>
          </Show>
        </Show>
      </div>
    </>
  );
}

// ------------------------------------------------------------------------------------------------ state 2

function SignedIn(props: {
  st: NonNullable<ReturnType<typeof remoteStatus>>;
  onNotice: (n: Notice | null) => void;
  onFail: (e: unknown) => void;
  onPair: () => void;
}) {
  const [busy, setBusy] = createSignal<string | null>(null);
  const [nameDraft, setNameDraft] = createSignal<string | null>(null);
  const [nameError, setNameError] = createSignal<string | null>(null);
  /**
   * One action at a time. A plain variable, not `busy()`: two clicks (or a click and Enter) in the same tick would both
   * read the signal before its write lands.
   */
  let acting = false;
  const begin = (key: string): boolean => {
    if (acting) {
      return false;
    }
    acting = true;
    setBusy(key);
    return true;
  };
  const end = () => {
    acting = false;
    setBusy(null);
  };
  const settings = () => remoteSettings();
  const name = () => nameDraft() ?? settings()?.deviceName ?? props.st.deviceName;
  const nameChanged = () => name().trim() !== "" && name().trim() !== (settings()?.deviceName ?? props.st.deviceName);

  /** True when the change was saved. */
  const save = async (patch: Parameters<typeof setRemoteSettings>[0], key: string, done?: string): Promise<boolean> => {
    if (!begin(key)) {
      return false;
    }
    try {
      await setRemoteSettings(patch);
      if (done) {
        showToast({ message: done, severity: "success" });
      }
      return true;
    } catch (e) {
      props.onFail(e);
      return false;
    } finally {
      end();
    }
  };

  const signOut = async () => {
    const ok = await showConfirmDialog({ title: rs("signOutTitle"), message: rs("signOutBody"), confirmLabel: rs("signOutConfirm"), cancelLabel: rs("cancel") });
    if (!ok) {
      return;
    }
    if (!begin("signout")) {
      return;
    }
    try {
      await remoteSignOut();
      showToast({ message: rs("signedOutDone"), severity: "info" });
    } catch (e) {
      props.onFail(e);
    } finally {
      end();
    }
  };

  const exportData = async () => {
    if (!begin("export")) {
      return;
    }
    try {
      const data = await remoteExport();
      const file = exportFileName(Date.now());
      downloadJson(file, data);
      props.onNotice({ tone: "success", text: rs("exportDone", { file }) });
    } catch (e) {
      props.onFail(e);
    } finally {
      end();
    }
  };

  const deleteAccount = async () => {
    const ok = await showConfirmDialog({ title: rs("deleteTitle"), message: rs("deleteBody"), confirmLabel: rs("deleteConfirm"), cancelLabel: rs("cancel"), danger: true });
    if (!ok) {
      return;
    }
    if (!begin("delete")) {
      return;
    }
    try {
      await remoteDeleteAccount();
      showToast({ message: rs("deleteDone"), severity: "info" });
    } catch (e) {
      props.onFail(e);
    } finally {
      end();
    }
  };

  const acceptTerms = async () => {
    if (!begin("terms")) {
      return;
    }
    try {
      await remoteAcceptTerms();
      showToast({ message: rs("termsAcceptedNow"), severity: "success" });
    } catch (e) {
      props.onFail(e);
    } finally {
      end();
    }
  };

  const linkLabel = () => {
    if (!props.st.enabled || props.st.link === "off") {
      return rs("linkOffline");
    }
    return props.st.link === "connected" ? rs("linkOnline") : props.st.link === "connecting" ? rs("linkConnecting") : rs("linkError");
  };
  const linkOn = () => props.st.enabled;

  return (
    <>
      <SettingsRow
        title={rs("accountTitle")}
        description={
          <span data-testid="remote-account">
            {accountText(props.st.account)}
          </span>
        }
        control={
          <span class="pm-acc-actions">
            <button type="button" class="btn btn--sm btn--ghost" disabled={busy() !== null} onClick={() => void signOut()}>
              {rs("signOut")}
            </button>
          </span>
        }
      />
      <Show
        when={props.st.termsRequired}
        fallback={
          <SettingsRow
            title={rs("termsTitle")}
            description={
              <span>
                {props.st.termsVersion ? rs("termsAccepted", { version: props.st.termsVersion }) : rs("termsAcceptedPlain")}{" "}
                <a class="pm-rm-link" href={TERMS_URL} target="_blank" rel="noopener noreferrer">
                  {rs("termsLink")}
                </a>
              </span>
            }
          />
        }
      >
        <SettingsRow
          role="alert"
          title={rs("termsTitle")}
          description={
            <span>
              {props.st.termsVersion ? rs("termsUpdated", { version: props.st.termsVersion }) : rs("termsUpdatedPlain")}{" "}
              <a class="pm-rm-link" href={TERMS_URL} target="_blank" rel="noopener noreferrer">
                {rs("termsLink")}
              </a>
            </span>
          }
          control={
            <button type="button" class="btn btn--sm primary" disabled={busy() !== null} onClick={() => void acceptTerms()}>
              {rs("termsAcceptNow")}
            </button>
          }
        />
      </Show>
      <SettingsRow
        title={rs("deviceNameTitle")}
        description={rs("deviceNameDesc")}
        control={
          <form
            class="pm-acc-actions"
            onSubmit={(e) => {
              e.preventDefault();
              const problem = deviceNameProblem(name());
              if (problem !== null) {
                // Said next to the field, not at the top of the card (it may be scrolled out of view).
                setNameError(problem === "long" ? rs("renameTooLong") : problem === "empty" ? rs("renameEmpty") : rs("renameInvalid"));
                return;
              }
              if (!nameChanged()) {
                return;
              }
              setNameError(null);
              // A failed save keeps what was typed.
              void save({ deviceName: name().trim() }, "name", rs("deviceNameSaved")).then((ok) => {
                if (ok) {
                  setNameDraft(null);
                }
              });
            }}
          >
            <input
              class="input pm-rm-name"
              type="text"
              // Not 64: the browser counts UTF-16 units and would cut a long paste silently; the check says so instead.
              maxlength="256"
              aria-label={rs("deviceNameTitle")}
              aria-invalid={nameError() ? "true" : undefined}
              aria-describedby={nameError() ? "pm-rm-name-error" : undefined}
              value={name()}
              onInput={(e) => {
                setNameDraft(e.currentTarget.value);
                setNameError(null);
              }}
            />
            <button type="submit" class="btn btn--sm" disabled={busy() !== null || name() === (settings()?.deviceName ?? props.st.deviceName)}>
              {rs("save")}
            </button>
            <Show when={nameError()}>
              {(m) => (
                <span id="pm-rm-name-error" class="pm-rm-error pm-rm-name-error" role="alert">
                  {m()}
                </span>
              )}
            </Show>
          </form>
        }
      />
      <SettingsToggleRow
        title={rs("linkTitle")}
        description={
          <span>
            {linkOn() ? rs("linkOnDesc") : rs("linkOffDesc")}
            <Show when={linkOn() && props.st.link === "error" && props.st.linkError}>
              {(code) => (
                <span class="pm-rm-error" data-testid="remote-link-error">
                  {" "}
                  {linkErrorText(code())}
                </span>
              )}
            </Show>
            <Show when={linkOn() && props.st.lastConnectedMs}>
              {(ms) => (
                <span data-testid="remote-link-when">
                  {" "}
                  {props.st.link === "connected" ? rs("linkSince", { t: sinceText(ms()) }) : rs("linkLast", { t: formatRelativeTimestamp(ms()) })}
                </span>
              )}
            </Show>
          </span>
        }
        checked={linkOn()}
        disabled={busy() !== null}
        saving={busy() === "enabled"}
        onChange={(on) => void save({ enabled: on }, "enabled")}
        actions={<SettingsStatus kind={linkTone(props.st)} label={<span data-testid="remote-link-state">{linkLabel()}</span>} />}
      />
      <SettingsToggleRow
        title={rs("trayTitle")}
        description={rs("trayDesc")}
        checked={settings()?.closeToTray === true}
        disabled={busy() !== null || !settings()}
        saving={busy() === "tray"}
        onChange={(on) => void save({ closeToTray: on }, "tray")}
      />
      <SettingsToggleRow
        title={rs("awakeTitle")}
        description={rs("awakeDesc")}
        checked={settings()?.keepAwake === true}
        disabled={busy() !== null || !settings()}
        saving={busy() === "awake"}
        onChange={(on) => void save({ keepAwake: on }, "awake")}
      />
      <Phones st={props.st} onFail={props.onFail} onNotice={props.onNotice} onPair={props.onPair} />
      <SettingsRow
        title={rs("exportTitle")}
        description={rs("exportDesc")}
        stacked
        control={
          <span class="pm-acc-actions">
            <button type="button" class="btn btn--sm" disabled={busy() !== null} onClick={() => void exportData()}>
              {rs("exportAction")}
            </button>
            <button type="button" class="btn btn--sm btn--ghost pm-rm-delete" disabled={busy() !== null} onClick={() => void deleteAccount()}>
              {rs("deleteAccount")}
            </button>
          </span>
        }
      />
    </>
  );
}

// ------------------------------------------------------------------------------------------------ phones

function Phones(props: {
  st: NonNullable<ReturnType<typeof remoteStatus>>;
  onFail: (e: unknown) => void;
  onNotice: (n: Notice | null) => void;
  onPair: () => void;
}) {
  // No phone can be online while the link is down, whatever the last list said.
  const linkUp = () => props.st.enabled && props.st.link === "connected";
  const online = () => (linkUp() ? remoteDevices().filter((d) => d.online).length : 0);
  const atLimit = () => remoteDevices().length >= PHONE_LIMIT;
  // Pairing needs a live link, room for one more phone and this window's own connection: otherwise the dialog could
  // only say "could not start".
  const canPair = () => linkUp() && !atLimit() && remoteLocalUp();
  const pairHint = () => {
    if (!props.st.enabled) {
      return rs("pairNeedsLink");
    }
    if (!remoteLocalUp()) {
      return rs("pairNeedsLocal");
    }
    if (props.st.link !== "connected") {
      return rs("pairNeedsOnline");
    }
    return atLimit() ? rs("phonesAtLimit", { limit: PHONE_LIMIT }) : "";
  };
  const names = createMemo(() => distinctDeviceNames(remoteDevices(), dayText));
  return (
    <>
      <SettingsRow
        title={rs("phonesTitle")}
        description={
          <span data-testid="remote-phones-count">
            {remoteDevices().length > 0 ? rs("phonesCount", { online: online(), total: remoteDevices().length }) : rs("phonesNone")}
            <Show when={!canPair() && pairHint()}> {pairHint()}</Show>
          </span>
        }
        control={
          <button type="button" id="pm-rm-pair-btn" class="btn btn--sm primary" disabled={!canPair()} onClick={props.onPair}>
            {rs("pairAction")}
          </button>
        }
      />
      <For each={remoteDevices()} keyed={(d) => d.id}>
        {(d) => <PhoneRow device={d()} label={names().get(d().id) ?? d().name} linkUp={linkUp()} onFail={props.onFail} />}
      </For>
    </>
  );
}

function PhoneRow(props: { device: RemoteDevice; label: string; linkUp: boolean; onFail: (e: unknown) => void }) {
  const [busy, setBusy] = createSignal(false);
  const d = () => props.device;
  /** Shown as online only while the link is up (a stale list must not show a green dot with the link off). */
  const online = () => d().online && props.linkUp;
  // Plain flag: a second change in the same tick must not start a second request (`busy()` is still false then).
  let running = false;
  const run = async (task: () => Promise<void>) => {
    if (running) {
      return;
    }
    running = true;
    setBusy(true);
    try {
      await task();
    } catch (e) {
      props.onFail(e);
    } finally {
      running = false;
      setBusy(false);
    }
  };

  const changeScope = (scope: RemoteScope) =>
    run(async () => {
      if (scope === d().scope) {
        return;
      }
      await setRemoteScope(scopePatch(d().id, scope, d()));
      showToast({ message: rs("scopeSaved", { name: d().name, scope: scopeLabel(scope) }), severity: "success" });
    });

  const changeDangerous = (on: boolean) =>
    run(async () => {
      if (on) {
        const ok = await showConfirmDialog({
          title: rs("dangerousConfirmTitle", { name: d().name }),
          message: rs("dangerousConfirmBody"),
          confirmLabel: rs("dangerousConfirmAction"),
          cancelLabel: rs("cancel"),
          danger: true,
        });
        if (!ok) {
          return;
        }
      }
      await setRemoteScope({ id: d().id, scope: d().scope, approveDangerous: on });
      showToast({ message: on ? rs("dangerousOnSaved", { name: d().name }) : rs("dangerousOffSaved", { name: d().name }), severity: on ? "info" : "success" });
    }).then(() => {
      // Back to the box after the confirmation dialog took the focus away.
      queueMicrotask(() => document.getElementById(`pm-rm-danger-${d().id}-box`)?.focus());
    });

  const rename = async () => {
    // Checked and saved inside the dialog: a problem is shown next to the field and the typed name is kept.
    await showInputDialog({
      title: rs("renameTitle"),
      label: rs("renameLabel"),
      defaultValue: d().name,
      submitLabel: rs("save"),
      cancelLabel: rs("cancel"),
      requireValue: true,
      requireChange: true,
      // Not 64: the browser counts UTF-16 units and would cut a long paste silently; the check below says so instead.
      maxLength: 256,
      submit: async (raw) => {
        const problem = deviceNameProblem(raw);
        if (problem === "long") {
          return rs("renameTooLong");
        }
        if (problem !== null) {
          return rs("renameInvalid");
        }
        setBusy(true);
        try {
          const r = await renameRemoteDevice(d().id, raw.trim());
          showToast({ message: rs("renamed", { name: r.name }), severity: "success" });
          return null;
        } catch (e) {
          return remoteErrorText(e, { REMOTE_BAD_REQUEST: "renameInvalid" });
        } finally {
          setBusy(false);
        }
      },
    });
  };

  const revoke = async () => {
    const ok = await showConfirmDialog({ title: rs("revokeTitle", { name: d().name }), message: rs("revokeBody"), confirmLabel: rs("revokeConfirm"), cancelLabel: rs("cancel"), danger: true });
    if (!ok) {
      return;
    }
    const name = d().name;
    await run(async () => {
      const declined = await revokeRemoteDevice(d().id);
      showToast({ message: declined > 0 ? rs("revokedWithRequest", { name }) : rs("revoked", { name }), severity: "success" });
    });
    // The row is gone: keep the keyboard on the card instead of dropping it to the page start.
    queueMicrotask(() => document.getElementById("pm-rm-pair-btn")?.focus());
  };

  const seen = () => (online() ? rs("phoneOnline") : d().lastSeenMs ? rs("phoneLastSeen", { t: formatRelativeTimestamp(d().lastSeenMs) }) : rs("phoneNeverSeen"));

  return (
    <div class="pm-rm-phone" data-testid="remote-phone" data-device={d().id} data-online={online() ? "" : undefined} aria-busy={busy() ? "true" : undefined}>
      <div class="pm-rm-phone__head">
        <span class={["pm-rm-dot", { "pm-rm-dot--on": online() }]} role="img" aria-label={online() ? rs("phoneOnline") : seen()} />
        <span class="pm-rm-phone__name">{props.label}</span>
        <span class="pm-acc-chip">{rs("devViaRelay")}</span>
        <Show when={d().approveDangerous}>
          <span class="pm-rm-badge pm-rm-badge--warn" title={rs("dangerousBadge")}>
            {rs("dangerousBadge")}
          </span>
        </Show>
      </div>
      <div class="pm-rm-phone__meta">
        {seen()} · {rs("phonePairedAt", { t: dateText(d().createdMs) })}
      </div>
      <div class="pm-rm-phone__controls">
        <label class="pm-rm-phone__scope">
          <span class="pm-acc-hint">{rs("scopeLabel")}</span>
          <ScopeSelect label={`${d().name}: ${rs("scopeLabel")}`} value={d().scope} disabled={busy()} onChange={(s) => void changeScope(s)} />
        </label>
        <span class="pm-acc-actions">
          <button type="button" class="btn btn--sm btn--ghost" disabled={busy()} onClick={() => void rename()}>
            {rs("rename")}
          </button>
          <button type="button" class="btn btn--sm btn--ghost pm-rm-delete" disabled={busy()} onClick={() => void revoke()}>
            {rs("revoke")}
          </button>
        </span>
      </div>
      <DangerousToggle
        idPrefix={`pm-rm-danger-${d().id}`}
        checked={d().approveDangerous}
        scope={d().scope}
        disabled={busy()}
        onChange={(on) => void changeDangerous(on)}
        label={rs("dangerousToggle")}
        help={rs("dangerousHelp")}
        helpOn={rs("dangerousHelpOn")}
      />
    </div>
  );
}
