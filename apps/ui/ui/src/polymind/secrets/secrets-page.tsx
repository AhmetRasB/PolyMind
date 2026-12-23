// POLYMIND: Secrets. NAMES and status of the API keys in the keychain (never values), with add / replace / delete through the
// same router path the Accounts page uses, and a test button per provider.
import { getLocale } from "../../lib/reactive/i18n.ts";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import {
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPage,
  SettingsSecretInput,
  SettingsSection,
  SettingsStatus,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { EXTERNAL_LINK_TARGET, buildExternalLinkRel } from "../../lib/external-link.ts";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { CodingDialog } from "../coding/dialog.tsx";
import { createLoader, errText, refreshOnEvents, useHubGateway } from "../common/rpc.ts";
import "../common/hub.css";
import { serverDetailCode } from "../common/server-errors.ts";
import { cleanSecretValue, hasKey, knownServerCode, knownServerError, LABEL_MAX_UNITS, secretSetParams, validateSecretForm, withoutResult } from "./logic.ts";
import { tsec } from "./strings.ts";

type KeyRow = {
  label: string;
  fromEnv: boolean;
  enabled: boolean;
  priority: number;
  status: "ok" | "disabled" | "cooldown" | "error";
  lastError: string | null;
  updatedAt: number | null;
};
type ProviderRow = {
  provider: string;
  providerName: string;
  tier: string;
  custom: boolean;
  enabled: boolean;
  envVar: string | null;
  signupUrl: string | null;
  status: "set" | "notSet";
  keys: KeyRow[];
};
type Listing = { ts: number; providers: ProviderRow[] };
type TestResult = { ok: boolean; latencyMs: number | null; error: string | null };

type Form = { mode: "add" | "replace"; provider: string; label: string; labelLocked: boolean };

const METHOD = "polymind.secrets.list";
const KEY_KIND = { ok: "ok", disabled: "muted", cooldown: "warn", error: "danger" } as const;
const FORM_ID = "pm-sec-form";

export function SecretsPage() {
  const { app, gw, advertised } = useHubGateway();
  const connected = () => app.gateway.snapshot.phase === "connected";
  /** Until the `hello` frame lands it is unknown whether the server has secrets: show the loading state, not
   * "not available" (that used to flash on every reload). */
  const helloKnown = () => {
    void advertised(METHOD); // tracks the gateway revision
    return isGatewayMethodAdvertised(app.gateway.snapshot, METHOD) !== null;
  };
  const L = createLoader(() => gw.call<Listing>(METHOD, {}));
  createEffect(
    () => advertised(METHOD) && connected(),
    (ok) => {
      if (ok) {
        void L.load();
      }
    },
  );
  refreshOnEvents(gw, ["polymind.accounts.changed"], () => void L.load(true), 600);

  type Notice = { tone: "success" | "danger"; text: string };
  const [notice, setNotice] = createSignal<Notice | null>(null);
  const [form, setForm] = createSignal<Form | null>(null);
  const [value, setValue] = createSignal("");
  const [visible, setVisible] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [formError, setFormError] = createSignal<string | null>(null);
  const [del, setDel] = createSignal<{ provider: ProviderRow; key: KeyRow } | null>(null);
  const [deleting, setDeleting] = createSignal(false);
  const [testing, setTesting] = createSignal<string | null>(null);
  const [results, setResults] = createSignal<Record<string, TestResult>>({});

  const stored = createMemo(() => (L.data()?.providers ?? []).filter((p) => p.status === "set"));
  const missing = createMemo(() => (L.data()?.providers ?? []).filter((p) => p.status === "notSet"));

  function say(tone: "success" | "danger", text: string) {
    const mine: Notice = { tone, text };
    setNotice(mine);
    if (tone === "success") {
      // Compare the notice itself: a second identical notice keeps its own full 4 s.
      setTimeout(() => setNotice((n) => (n === mine ? null : n)), 4000);
    }
  }

  /** A server or connection error in the reader's language where it is a known one. */
  function readable(e: unknown, mode: "add" | "replace" | null = null): string {
    const byCode = knownServerCode(serverDetailCode(e), mode);
    if (byCode) {
      return tsec(byCode);
    }
    const text = errText(e);
    const known = knownServerError(text);
    return known ? tsec(known) : text;
  }

  // Plain flags, not the signals: Solid batches signal writes, so a second click in the same tick would still read
  // `saving() === false` and send the call twice.
  let saveInFlight = false;
  let deleteInFlight = false;

  // Another window deleted the key this dialog is about: close a Delete dialog (nothing left to do) and tell a
  // Replace dialog (saving would silently create the key again).
  createEffect(
    () => {
      const listing = L.data();
      const d = del();
      const f = form();
      return {
        delGone: Boolean(d && !hasKey(listing, d.provider.provider, d.key.label)),
        replaceGone: Boolean(f && f.mode === "replace" && !hasKey(listing, f.provider, f.label)),
      };
    },
    ({ delGone, replaceGone }) => {
      if (delGone && !deleteInFlight) {
        setDel(null);
        say("success", tsec("keyGone"));
      }
      if (replaceGone && !saveInFlight) {
        setFormError(tsec("dlgReplaceGone"));
      }
    },
  );

  function openForm(next: Form) {
    setValue("");
    setVisible(false);
    setFormError(null);
    setForm(next);
  }

  function closeForm() {
    setValue(""); // the value never lingers in the page state
    setVisible(false);
    setForm(null);
  }

  /** Cancel, Esc and the close button: a save in flight finishes first, so its result cannot close a dialog opened
   * after it, and a refusal is not lost. */
  function dismissForm() {
    if (!saveInFlight) {
      closeForm();
    }
  }

  async function save() {
    const f = form();
    if (!f || saveInFlight) {
      return;
    }
    const key = cleanSecretValue(value());
    const existingLabels = (L.data()?.providers ?? []).find((p) => p.provider === f.provider)?.keys.map((k) => k.label) ?? [];
    const invalid = validateSecretForm({ mode: f.mode, provider: f.provider, label: f.label, value: key, existingLabels });
    if (invalid) {
      setFormError(tsec(invalid));
      return;
    }
    saveInFlight = true;
    setSaving(true);
    setFormError(null);
    try {
      await gw.call("polymind.secrets.set", secretSetParams(f.mode, f.provider, f.label, key));
      closeForm();
      say("success", tsec("saved"));
      setResults((r) => withoutResult(r, f.provider));
      await L.load(true);
    } catch (e) {
      setFormError(readable(e, f.mode));
    } finally {
      saveInFlight = false;
      setSaving(false);
    }
  }

  async function confirmDelete() {
    const d = del();
    if (!d || deleteInFlight) {
      return;
    }
    deleteInFlight = true;
    setDeleting(true);
    try {
      await gw.call("polymind.secrets.remove", { provider: d.provider.provider, label: d.key.label });
      setDel(null);
      setResults((r) => withoutResult(r, d.provider.provider)); // an old test result no longer describes the keys
      say("success", tsec("deleted"));
      await L.load(true);
    } catch (e) {
      setDel(null);
      if (serverDetailCode(e) === "not_found" || knownServerError(errText(e)) === "keyGone") {
        // Deleted in another window meanwhile: the outcome the user asked for.
        setResults((r) => withoutResult(r, d.provider.provider));
        say("success", tsec("keyGone"));
        void L.load(true);
      } else {
        say("danger", tsec("actionFailed", { e: readable(e) }));
      }
    } finally {
      deleteInFlight = false;
      setDeleting(false);
    }
  }

  let testInFlight = false;
  async function test(provider: string) {
    if (testInFlight) {
      return;
    }
    testInFlight = true;
    setTesting(provider);
    try {
      const r = await gw.call<TestResult>("polymind.secrets.test", { provider });
      setResults((all) => ({ ...all, [provider]: r }));
      void L.load(true);
    } catch (e) {
      setResults((all) => ({ ...all, [provider]: { ok: false, latencyMs: null, error: readable(e) } }));
    } finally {
      testInFlight = false;
      setTesting(null);
    }
  }

  const providerChoices = createMemo(() => [...(L.data()?.providers ?? [])].sort((a, b) => a.providerName.localeCompare(b.providerName, getLocale())));

  return (
    <div class="pm-sec-page">
      <HubPageHeader
        active="secrets"
        wide
        title={tsec("title")}
        subtitle={tsec("subtitle")}
        actions={
          <span class="pm-hub-actions">
            <button class="btn btn--sm" type="button" disabled={L.loading() || !connected() || !advertised(METHOD)} onClick={() => void L.load()}>
              <Icon name="repeat" /> {tsec("refresh")}
            </button>
            <button class="btn btn--sm primary" type="button" disabled={!L.data()} onClick={() => openForm({ mode: "add", provider: "", label: "", labelLocked: false })}>
              <Icon name="key" /> {tsec("addSecret")}
            </button>
          </span>
        }
      />
      <SettingsWorkspace>
        <SettingsPage wide>
          <div class="pm-hub">
            <Show
              when={advertised(METHOD)}
              fallback={
                <Show when={connected()} fallback={<SettingsEmpty message={tsec("reconnecting")} />}>
                  <Show when={helloKnown()} fallback={<SettingsLoadingSkeleton label={tsec("loading")} rows={4} />}>
                    <SettingsEmpty message={tsec("unavailable")} />
                  </Show>
                </Show>
              }
            >
              <p class="pm-hub-muted">{tsec("storeNote")}</p>
              <Show when={notice()}>
                {(n) => (
                  <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={tsec("close")}>
                    {n().text}
                  </InlineAlert>
                )}
              </Show>
              <Show when={L.error()}>
                {(e) => (
                  <InlineAlert tone="danger" role="alert" action={<button class="btn btn--sm" type="button" onClick={() => void L.load()}>{tsec("retry")}</button>}>
                    {tsec("loadFailed", { e: knownServerError(e()) === "offline" ? tsec("offline") : e() })}
                  </InlineAlert>
                )}
              </Show>
              <Show when={L.data()} fallback={<Show when={!L.error()}><SettingsLoadingSkeleton label={tsec("loading")} rows={4} /></Show>}>
                <SettingsSection title={tsec("storedTitle")} description={tsec("storedDesc")}>
                  <Show when={stored().length > 0} fallback={<SettingsEmpty message={tsec("storedEmpty")} />}>
                    <For each={stored()}>
                      {(p) => (
                        <>
                          <div class="pm-hub-item">
                            <span class="pm-hub-item__main">
                              <span class="pm-hub-item__title">{p.providerName}</span>
                              <span class="pm-hub-item__meta">
                                <span class="pm-hub-mono">{p.provider}</span>
                                <Show when={p.custom}>
                                  <span class="pm-hub-badge">{tsec("custom")}</span>
                                </Show>
                                <Show when={!p.enabled}>
                                  <span>{tsec("providerOff")}</span>
                                </Show>
                              </span>
                              <Show when={results()[p.provider]}>
                                {(r) => (
                                  <span class="pm-hub-item__meta" role="status">
                                    <SettingsStatus
                                      kind={r().ok ? "ok" : "danger"}
                                      label={r().ok ? tsec("testOk", { ms: r().latencyMs ?? 0 }) : r().error ? tsec("testFail", { e: r().error ?? "" }) : tsec("testFailNoText")}
                                    />
                                  </span>
                                )}
                              </Show>
                            </span>
                            <span class="pm-hub-item__side">
                              <SettingsStatus kind="ok" label={tsec("statusSet")} />
                              <button
                                class="btn btn--sm"
                                type="button"
                                aria-label={tsec("testFor", { provider: p.providerName })}
                                disabled={testing() !== null}
                                onClick={() => void test(p.provider)}
                              >
                                {testing() === p.provider ? tsec("testing") : tsec("test")}
                              </button>
                              <button
                                class="btn btn--sm"
                                type="button"
                                aria-label={tsec("addFor", { provider: p.providerName })}
                                onClick={() => openForm({ mode: "add", provider: p.provider, label: "", labelLocked: false })}
                              >
                                {tsec("add")}
                              </button>
                            </span>
                          </div>
                          <For each={p.keys}>
                            {(k) => (
                              <div class="pm-hub-sub">
                                <div class="pm-hub-item" style={{ padding: 0 }}>
                                  <span class="pm-hub-item__main">
                                    <span class="pm-hub-item__title pm-hub-mono">{k.fromEnv ? (p.envVar ?? "env") : k.label}</span>
                                    <span class="pm-hub-item__meta">
                                      <Show when={k.fromEnv} fallback={<span>{k.updatedAt ? tsec("updated", { t: formatRelativeTimestamp(k.updatedAt) }) : tsec("updatedUnknown")}</span>}>
                                        <span>{p.envVar ? tsec("fromEnv", { name: p.envVar }) : tsec("fromEnvUnnamed")}</span>
                                      </Show>
                                      <Show when={k.status === "error" && k.lastError}>
                                        <span>{k.lastError}</span>
                                      </Show>
                                    </span>
                                  </span>
                                  <span class="pm-hub-item__side">
                                    <SettingsStatus
                                      kind={KEY_KIND[k.status]}
                                      label={k.status === "ok" ? tsec("keyOk") : k.status === "disabled" ? tsec("keyDisabled") : k.status === "cooldown" ? tsec("keyCooldown") : tsec("keyError")}
                                    />
                                    <Show when={!k.fromEnv}>
                                      <button
                                        class="btn btn--sm"
                                        type="button"
                                        aria-label={tsec("replaceFor", { label: k.label, provider: p.providerName })}
                                        onClick={() => openForm({ mode: "replace", provider: p.provider, label: k.label, labelLocked: true })}
                                      >
                                        {tsec("replace")}
                                      </button>
                                      <button
                                        class="btn btn--sm danger"
                                        type="button"
                                        aria-label={tsec("removeFor", { label: k.label, provider: p.providerName })}
                                        onClick={() => setDel({ provider: p, key: k })}
                                      >
                                        {tsec("remove")}
                                      </button>
                                    </Show>
                                  </span>
                                </div>
                              </div>
                            )}
                          </For>
                        </>
                      )}
                    </For>
                  </Show>
                </SettingsSection>

                <Show when={missing().length > 0}>
                  <SettingsSection title={tsec("missingTitle")} description={tsec("missingDesc")}>
                    <For each={missing()}>
                      {(p) => (
                        <div class="pm-hub-item">
                          <span class="pm-hub-item__main">
                            <span class="pm-hub-item__title">{p.providerName}</span>
                            <span class="pm-hub-item__meta">
                              <span class="pm-hub-mono">{p.provider}</span>
                              <Show when={p.signupUrl}>
                                {(u) => (
                                  <a href={u()} target={EXTERNAL_LINK_TARGET} rel={buildExternalLinkRel()} aria-label={tsec("getKeyFor", { provider: p.providerName })}>
                                    {tsec("getKey")}
                                  </a>
                                )}
                              </Show>
                            </span>
                          </span>
                          <span class="pm-hub-item__side">
                            <SettingsStatus kind="muted" label={tsec("statusNotSet")} />
                            <button
                              class="btn btn--sm"
                              type="button"
                              aria-label={tsec("addFor", { provider: p.providerName })}
                              onClick={() => openForm({ mode: "add", provider: p.provider, label: "", labelLocked: false })}
                            >
                              {tsec("add")}
                            </button>
                          </span>
                        </div>
                      )}
                    </For>
                  </SettingsSection>
                </Show>
              </Show>
            </Show>
          </div>
        </SettingsPage>
      </SettingsWorkspace>

      <Show when={form()}>
        {(f) => (
          <CodingDialog
            title={f().mode === "replace" ? tsec("dlgReplaceTitle") : tsec("dlgAddTitle")}
            description={f().mode === "replace" ? tsec("dlgReplaceNote") : undefined}
            width="480px"
            onClose={dismissForm}
            footer={
              <>
                <button class="btn" type="button" disabled={saving()} onClick={dismissForm}>{tsec("cancel")}</button>
                {/* A submit of the form below (through `form=`), so Enter in a field saves too. */}
                <button class="btn primary" type="submit" form={FORM_ID} disabled={saving() || !cleanSecretValue(value()) || !f().provider}>
                  {saving() ? tsec("dlgSaving") : tsec("dlgSave")}
                </button>
              </>
            }
          >
            <form
              id={FORM_ID}
              class="pm-hub-form"
              onSubmit={(e) => {
                e.preventDefault();
                void save();
              }}
            >
              <Show when={formError()}>
                {(e) => <InlineAlert tone="danger" role="alert">{e()}</InlineAlert>}
              </Show>
              <label class="pm-hub-field">
                <span>{tsec("dlgProvider")}</span>
                <select
                  class="settings-input"
                  disabled={f().mode === "replace" || Boolean(f().provider && f().labelLocked)}
                  value={f().provider}
                  onChange={(e) => setForm({ ...f(), provider: e.currentTarget.value })}
                >
                  <option value="" selected={!f().provider}>{tsec("dlgPickProvider")}</option>
                  <For each={providerChoices()}>{(p) => <option value={p.provider} selected={p.provider === f().provider}>{p.providerName}</option>}</For>
                </select>
              </label>
              <label class="pm-hub-field">
                <span>{tsec("dlgLabel")}</span>
                <input
                  class="settings-input"
                  type="text"
                  maxlength={LABEL_MAX_UNITS}
                  disabled={f().labelLocked}
                  value={f().label}
                  autocomplete="off"
                  spellcheck={false}
                  onInput={(e) => setForm({ ...f(), label: e.currentTarget.value })}
                />
                <Show when={!f().labelLocked}>
                  <span class="pm-hub-muted">{tsec("dlgLabelHint")}</span>
                </Show>
              </label>
              <div class="pm-hub-field">
                <span>{tsec("dlgValue")}</span>
                <SettingsSecretInput
                  ariaLabel={tsec("dlgValue")}
                  value={value()}
                  placeholder={tsec("dlgValuePh")}
                  visible={visible()}
                  toggleLabel={tsec("dlgShow")}
                  onInput={setValue}
                  onToggle={() => setVisible(!visible())}
                />
              </div>
            </form>
          </CodingDialog>
        )}
      </Show>

      <Show when={del()}>
        {(d) => (
          <CodingDialog
            title={tsec("delTitle")}
            width="460px"
            onClose={() => !deleteInFlight && setDel(null)}
            footer={
              <>
                <button class="btn" type="button" disabled={deleting()} onClick={() => setDel(null)}>{tsec("cancel")}</button>
                <button class="btn danger" type="button" disabled={deleting()} onClick={() => void confirmDelete()}>
                  {tsec("delConfirm")}
                </button>
              </>
            }
          >
            <p>{tsec("delText", { label: d().key.label, provider: d().provider.providerName })}</p>
          </CodingDialog>
        )}
      </Show>
    </div>
  );
}
