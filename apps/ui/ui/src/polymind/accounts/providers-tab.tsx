// POLYMIND: Providers tab: all catalog providers grouped Free / Local / CLI sign-in / Paid, with key pools.
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { SettingsSection, SettingsEmpty, SettingsSecretInput, SettingsStatus } from "../../components/solid/settings-ui.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { EXTERNAL_LINK_TARGET, buildExternalLinkRel } from "../../lib/external-link.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { handleNavigationClick } from "../../lib/navigation-click.ts";
import {
  addKey,
  advertised,
  aliases,
  clis,
  defaults,
  deleteCustom,
  errorText,
  fail,
  formatCount,
  loadClis,
  METHOD,
  models,
  providers,
  removeKey,
  reorderKeys,
  saveCustom,
  say,
  setEnabled,
  testProvider,
  type CliView,
  type KeyView,
  type ProviderView,
  type Tier,
} from "./store.ts";
import {
  cleanFreeTierNote,
  coolingUntil,
  customEndpointProblem,
  delistedSummary,
  keyUnreadable,
  keyFormProblem,
  movedKeyOrder,
  needsKey,
  nextCooldownEnd,
  providerAllowance,
  providerExperimental,
  providerMediaOnly,
  providerStatus,
  providerUsers,
  sanitizeDescription,
  searchMatches,
  testFailureText,
  type StatusKey,
} from "./logic.ts";
import { LABEL_MAX_UNITS } from "../secrets/logic.ts";
import { localizeName, providerDescription, providerFreeNote } from "./provider-text.ts";
import { askConfirm } from "./confirm.ts";
import { aliasesQuestion } from "./delete-result.ts";
import { ta } from "./strings.ts";

type Group = Tier | "trial";
const GROUPS: { tier: Group; title: "groupFree" | "groupLocal" | "groupSubscription" | "groupTrial" | "groupPaid"; desc: "groupFreeDesc" | "groupLocalDesc" | "groupSubscriptionDesc" | "groupTrialDesc" | "groupPaidDesc" }[] = [
  { tier: "free", title: "groupFree", desc: "groupFreeDesc" },
  { tier: "local", title: "groupLocal", desc: "groupLocalDesc" },
  { tier: "subscription", title: "groupSubscription", desc: "groupSubscriptionDesc" },
  { tier: "trial", title: "groupTrial", desc: "groupTrialDesc" },
  { tier: "paid", title: "groupPaid", desc: "groupPaidDesc" },
];

/** A trial allowance is its own group: it is not a lasting free tier. */
function groupOf(p: ProviderView): Group {
  return providerAllowance(p, models()) === "trial" ? "trial" : p.tier;
}

function timeLabel(ms: number): string {
  return new Date(ms).toLocaleTimeString(getLocale() === "tr" ? "tr-TR" : "en-US", { hour: "2-digit", minute: "2-digit" });
}

const STATUS: Record<StatusKey, { kind: "ok" | "warn" | "danger" | "muted" | "accent"; label: Parameters<typeof ta>[0] }> = {
  off: { kind: "muted", label: "statusOff" },
  cooling: { kind: "warn", label: "statusCooling" },
  working: { kind: "ok", label: "statusWorking" },
  rejected: { kind: "danger", label: "statusRejected" },
  rate_limited: { kind: "warn", label: "statusRateLimited" },
  down: { kind: "danger", label: "statusDown" },
  no_key: { kind: "muted", label: "statusNoKey" },
  key_unreadable: { kind: "warn", label: "statusKeyUnreadable" },
  not_installed: { kind: "muted", label: "statusNotInstalled" },
  key_saved: { kind: "accent", label: "statusKeySaved" },
  needs_sign_in: { kind: "warn", label: "statusNeedsSignIn" },
  sign_in_again: { kind: "warn", label: "statusSignInAgain" },
  check_timed_out: { kind: "muted", label: "statusCheckTimedOut" },
  not_eligible: { kind: "danger", label: "statusNotEligible" },
  signed_in: { kind: "ok", label: "statusSignedIn" },
  sign_in_unknown: { kind: "muted", label: "statusSignInUnknown" },
  ready: { kind: "accent", label: "statusReady" },
};

function statusOf(p: ProviderView, cli: CliView | undefined, now: number): { kind: "ok" | "warn" | "danger" | "muted" | "accent"; label: string } {
  const key = providerStatus(p, cli, now);
  const s = STATUS[key];
  const cool = key === "cooling" ? coolingUntil(p, now) : null;
  return { kind: s.kind, label: cool ? ta("statusCooling", { time: timeLabel(cool) }) : ta(s.label) };
}

function limitsText(p: ProviderView): string[] {
  const f = p.freeTier;
  if (!f) {
    return [];
  }
  const out: string[] = [];
  if (f.rpm) out.push(ta("perMin", { n: formatCount(f.rpm) }));
  if (f.rpd) out.push(ta("perDay", { n: formatCount(f.rpd) }));
  if (f.tpm) out.push(ta("tokPerMin", { n: formatCount(f.tpm) }));
  if (f.tpd) out.push(ta("tokPerDay", { n: formatCount(f.tpd) }));
  return out;
}

function ExternalLink(props: { href: string; class?: string; children: string }) {
  return (
    <a class={props.class} href={props.href} target={EXTERNAL_LINK_TARGET} rel={buildExternalLinkRel()}>
      {props.children}
    </a>
  );
}

function CopyLine(props: { text: string }) {
  const [done, setDone] = createSignal(false);
  return (
    <div class="pm-acc-code">
      <code>{props.text}</code>
      <button
        type="button"
        class="btn btn--sm btn--ghost"
        onClick={() => {
          // No clipboard (insecure context) or a refused write: leave the button as is, the text stays selectable.
          void navigator.clipboard
            ?.writeText(props.text)
            .then(() => {
              setDone(true);
              setTimeout(() => setDone(false), 1500);
            })
            .catch(() => undefined);
        }}
      >
        {done() ? ta("copied") : ta("copy")}
      </button>
    </div>
  );
}

function CliPanel(props: { p: ProviderView; cli: CliView | undefined }) {
  const [busy, setBusy] = createSignal(false);
  // Plain flag, not the signal: two clicks in one tick must start one check.
  let checking = false;
  const steps = () => props.cli?.loginSteps ?? props.p.cli?.loginSteps ?? [];
  const recheck = async () => {
    if (checking) {
      return;
    }
    checking = true;
    setBusy(true);
    try {
      await loadClis();
    } catch (e) {
      fail(e);
    } finally {
      checking = false;
      setBusy(false);
    }
  };
  return (
    <div class="pm-acc-panel">
      <h3>{ta("cliTitle")}</h3>
      <div class="pm-acc-actions">
        <Show when={props.cli}>
          {(c) => (
            <>
              <Show when={!(c().checkTimedOut && c().loggedIn === null)} fallback={<SettingsStatus kind="muted" label={ta("statusCheckTimedOut")} />}>
                <SettingsStatus kind={c().installed ? "ok" : "muted"} label={c().installed ? ta("cliInstalled") : ta("statusNotInstalled")} />
              </Show>
              <Show when={c().installed && !(c().checkTimedOut && c().loggedIn === null)}>
                <SettingsStatus
                  kind={c().problem === "not_eligible" ? "danger" : c().loggedIn === true ? "ok" : c().loggedIn === false ? "warn" : "muted"}
                  label={
                    c().problem === "sign_in_again"
                      ? ta("statusSignInAgain")
                      : c().problem === "not_eligible"
                        ? ta("statusNotEligible")
                        : c().loggedIn === true
                          ? ta("cliLoggedIn")
                          : c().loggedIn === false
                            ? ta("cliLoggedOut")
                            : ta("cliUnknown")
                  }
                />
              </Show>
              <Show when={c().version}>{(v) => <span class="pm-acc-hint">{ta("cliVersion", { v: v() })}</span>}</Show>
            </>
          )}
        </Show>
        <button type="button" class="btn btn--sm" disabled={busy()} onClick={() => void recheck()}>
          {ta("cliRecheck")}
        </button>
      </div>
      <Show when={props.cli && !props.cli.installed && !props.cli.checkTimedOut}>
        <p class="pm-acc-hint">{ta("cliMissing")}</p>
      </Show>
      <Show when={props.cli?.checkTimedOut && props.cli.loggedIn === null}>
        <p class="pm-acc-hint">{ta("cliTimedOutHint")}</p>
      </Show>
      <Show when={props.cli?.installed && props.cli.problem === "sign_in_again"}>
        <p class="pm-acc-hint">{ta("cliSignInAgainHint")}</p>
      </Show>
      <Show when={props.cli?.installed && props.cli.problem === "not_eligible"}>
        <p class="pm-acc-hint">{ta("cliNotEligibleHint")}</p>
      </Show>
      <Show when={steps().length > 0}>
        <p class="pm-acc-hint">{ta("cliRun")}</p>
        <CopyLine text={steps()[0]!} />
        <Show when={steps().length > 1}>
          <p class="pm-acc-hint">{ta("cliThen")}</p>
          <For each={steps().slice(1)} keyed={(s) => s}>
            {(s) => <CopyLine text={s()} />}
          </For>
        </Show>
      </Show>
      <p class="pm-acc-hint">{ta("cliNote")}</p>
    </div>
  );
}

function KeyRow(props: { p: ProviderView; k: KeyView; index: number; count: number; busy: boolean; now: number; onMove: (dir: -1 | 1) => void; onRemove: () => void }) {
  const cooling = () => (props.k.cooldownUntil && props.k.cooldownUntil > props.now ? props.k.cooldownUntil : null);
  return (
    <div class="pm-acc-key">
      <span class="pm-acc-key__name">{props.k.label}</span>
      <span class="pm-acc-key__mask">{props.k.masked}</span>
      <Show when={props.k.fromEnv}>
        <span class="pm-acc-hint">{ta("keyFromEnv")}</span>
      </Show>
      <Show when={cooling()}>{(c) => <span class="pm-acc-key__note">{ta("keyCooldown", { time: timeLabel(c()) })}</span>}</Show>
      <Show when={props.k.lastError && !cooling()}>
        <span class="pm-acc-key__note" title={props.k.lastError ?? ""}>
          {(props.k.lastError ?? "").slice(0, 60)}
        </span>
      </Show>
      <span class="pm-acc-key__spacer" />
      <Show when={!props.k.fromEnv}>
        <button type="button" class="btn btn--xs btn--ghost" aria-label={ta("moveUp")} title={ta("moveUp")} disabled={props.busy || props.index === 0} onClick={() => props.onMove(-1)}>
          <Icon name="arrowUp" />
        </button>
        <button type="button" class="btn btn--xs btn--ghost" aria-label={ta("moveDown")} title={ta("moveDown")} disabled={props.busy || props.index >= props.count - 1} onClick={() => props.onMove(1)}>
          <Icon name="arrowDown" />
        </button>
        <button type="button" class="btn btn--xs btn--ghost danger" aria-label={ta("removeKey")} title={ta("removeKey")} disabled={props.busy} onClick={props.onRemove}>
          <Icon name="x" />
        </button>
      </Show>
    </div>
  );
}

function KeyPanel(props: { p: ProviderView; now: number }) {
  const [label, setLabel] = createSignal("");
  const [value, setValue] = createSignal("");
  const [visible, setVisible] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  // One key action at a time. A plain flag, not the signal: two clicks in one tick must send one request.
  let working = false;

  const submit = async (event: Event) => {
    event.preventDefault();
    const key = value().trim();
    if (!key || working) {
      return;
    }
    // Checked here first, so the message is translated and "Add" never silently replaces a key with the same name.
    const problem = keyFormProblem({ value: key, label: label(), existingLabels: props.p.keys.map((k) => k.label) });
    if (problem) {
      setError(ta(problem, { name: label().trim() }));
      return;
    }
    working = true;
    setBusy(true);
    setError(null);
    try {
      await addKey(props.p.id, key, label());
      setValue("");
      setLabel("");
      setVisible(false);
      say("success", ta("keyAdded"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      working = false;
      setBusy(false);
    }
  };
  // Only stored keys move; an environment key keeps its place, so positions are counted among stored keys.
  const movable = createMemo(() => props.p.keys.filter((k) => !k.fromEnv).map((k) => k.label));
  const move = async (label: string, dir: -1 | 1) => {
    const order = movedKeyOrder(props.p.keys, label, dir);
    if (!order || working) {
      return;
    }
    working = true;
    setBusy(true);
    try {
      await reorderKeys(props.p.id, order);
    } catch (e) {
      fail(e);
    } finally {
      working = false;
      setBusy(false);
    }
  };
  const remove = async (k: KeyView) => {
    if (working) {
      return;
    }
    working = true;
    try {
      if (!(await askConfirm(ta("removeKeyConfirm", { name: k.label }), ta("removeKey")))) {
        return;
      }
      setBusy(true);
      await removeKey(props.p.id, k.label);
      say("success", ta("keyRemoved"));
    } catch (e) {
      fail(e);
    } finally {
      working = false;
      setBusy(false);
    }
  };
  return (
    <div class="pm-acc-panel">
      <h3>{ta("keyPool")}</h3>
      <p class="pm-acc-hint">{ta("keyPoolDesc")}</p>
      <div class="pm-acc-keys">
        <Show when={props.p.keys.length > 0} fallback={<p class="pm-acc-hint">{ta("keyNone")}</p>}>
          <For each={props.p.keys} keyed={(k) => k.label}>
            {(k) => (
              <KeyRow
                p={props.p}
                k={k()}
                index={movable().indexOf(k().label)}
                count={movable().length}
                busy={busy()}
                now={props.now}
                onMove={(d) => void move(k().label, d)}
                onRemove={() => void remove(k())}
              />
            )}
          </For>
        </Show>
      </div>
      <form class="pm-acc-form" onSubmit={(e) => void submit(e)} autocomplete="off">
        <label class="pm-acc-field">
          <span>{ta("keyLabel")}</span>
          <input
            class="settings-input"
            type="text"
            maxlength={LABEL_MAX_UNITS}
            placeholder={ta("keyLabelPlaceholder")}
            value={label()}
            disabled={busy()}
            onInput={(e) => {
              setLabel(e.currentTarget.value);
              setError(null);
            }}
          />
        </label>
        <label class="pm-acc-field">
          <span>{ta("keyValue")}</span>
          <SettingsSecretInput
            ariaLabel={ta("keyValue")}
            value={value()}
            placeholder={ta("keyPlaceholder")}
            visible={visible()}
            disabled={busy()}
            toggleLabel={visible() ? ta("keyHide") : ta("keyShow")}
            onInput={(v) => {
              setValue(v);
              setError(null);
            }}
            onToggle={() => setVisible(!visible())}
          />
        </label>
        <button type="submit" class="btn primary" disabled={busy() || value().trim().length === 0}>
          {busy() ? ta("adding") : ta("addKey")}
        </button>
      </form>
      <Show when={error()}>{(e) => <p class="pm-acc-hint pm-acc-meta--error" role="alert">{e()}</p>}</Show>
    </div>
  );
}

function ProviderRow(props: { p: ProviderView }) {
  const [open, setOpen] = createSignal(false);
  const [testing, setTesting] = createSignal(false);
  const [result, setResult] = createSignal<{ ok: boolean; text: string } | null>(null);
  const [deleting, setDeleting] = createSignal(false);
  // "Cooling down until 14:05" must turn back into the real status when that moment passes, without a reload.
  const [now, setNow] = createSignal(Date.now());
  createEffect(
    () => nextCooldownEnd(props.p.keys, now()),
    (end) => {
      if (end === null) {
        return;
      }
      const t = setTimeout(() => setNow(Date.now()), Math.min(Math.max(0, end - Date.now()) + 250, 2_147_000_000));
      return () => clearTimeout(t);
    },
  );
  const cli = createMemo(() => clis()?.find((c) => c.provider === props.p.id));
  const status = createMemo(() => statusOf(props.p, cli(), now()));
  const limits = createMemo(() => limitsText(props.p));
  const isCli = () => props.p.auth === "cli_login";
  const usesKeys = () => needsKey(props.p);
  const description = createMemo(() => providerDescription(props.p.id, props.p.description, sanitizeDescription));
  const freeNote = createMemo(() => providerFreeNote(props.p.id, props.p.freeTier?.notes, cleanFreeTierNote));

  // Plain flags, not the signals: two clicks in one tick must send one request.
  let testRunning = false;
  let deleteRunning = false;
  const test = async () => {
    if (testRunning) {
      return;
    }
    testRunning = true;
    setTesting(true);
    setResult(null);
    try {
      const r = await testProvider(props.p.id);
      setResult(r.ok ? { ok: true, text: ta("testOk", { ms: r.latencyMs }) } : { ok: false, text: ta("testFail", { error: testFailureText(r.error, ta("testFailGeneric")) }) });
    } catch (e) {
      setResult({ ok: false, text: ta("testFail", { error: testFailureText(formatUiError(e), ta("testFailGeneric")) }) });
    } finally {
      testRunning = false;
      setTesting(false);
    }
  };
  const del = async () => {
    if (deleteRunning) {
      return;
    }
    deleteRunning = true;
    try {
      // read now: the row is gone when the delete is done
      const { id } = props.p;
      const name = localizeName(props.p.displayName);
      const users = providerUsers(id, aliases(), defaults());
      const question = [
        ta("customDeleteConfirm", { name }),
        ...(users.defaultModel ? [ta("customDeleteDefault")] : []),
        ...(users.planModel ? [ta("customDeletePlan")] : []),
        ...(users.aliases.length > 0 ? [aliasesQuestion(users.aliases)] : []),
      ].join(" ");
      if (!(await askConfirm(question, ta("customDelete")))) {
        return;
      }
      setDeleting(true);
      await deleteCustom(id, name);
    } catch (e) {
      fail(e);
    } finally {
      deleteRunning = false;
      setDeleting(false);
    }
  };

  return (
    <div class="pm-acc-item" role="listitem">
      <div class="settings-row">
        <div class="settings-row__text">
          <span class="settings-row__title pm-acc-title">
            {localizeName(props.p.displayName)}
            <SettingsStatus kind={status().kind} label={status().label} />
            <Show when={!props.p.builtin}>
              <span class="pm-acc-badge">{ta("customBadge")}</span>
            </Show>
            <Show when={providerAllowance(props.p, models()) === "trial"}>
              <span class="pm-acc-badge pm-acc-badge--trial" title={ta("trialNote")}>{ta("badgeTrial")}</span>
            </Show>
            <Show when={providerExperimental(props.p, models())}>
              <span class="pm-acc-badge pm-acc-badge--experimental" title={ta("experimentalNote")}>{ta("badgeExperimental")}</span>
            </Show>
            <Show when={providerMediaOnly(props.p)}>
              <span class="pm-acc-badge" title={ta("studioOnlyNote")}>{ta("badgeStudioOnly")}</span>
            </Show>
            <Show when={props.p.auth === "none" && props.p.tier !== "local" && props.p.keys.length === 0}>
              <span class="pm-acc-badge pm-acc-badge--best-effort" title={ta("bestEffortNote")}>{ta("badgeBestEffort")}</span>
            </Show>
          </span>
          <Show when={description()}>{(d) => <span class="settings-row__desc">{d()}</span>}</Show>
          <Show when={providerAllowance(props.p, models()) === "trial"}>
            <span class="settings-row__desc">{ta("trialNote")}</span>
          </Show>
          <Show when={providerExperimental(props.p, models())}>
            <span class="settings-row__desc">{ta("experimentalNote")}</span>
          </Show>
          <Show when={delistedSummary(props.p)}>
            {(d) => (
              <span class="settings-row__desc pm-acc-meta">
                {ta("delistedModels", {
                  models: d().more > 0 ? `${d().names.join(", ")}, ${ta("delistedMore", { n: d().more })}` : d().names.join(", "),
                })}
              </span>
            )}
          </Show>
          <span class="settings-row__desc pm-acc-meta">
            <Show when={usesKeys()}>
              <span>{props.p.keys.length === 0 ? ta("keysNone") : props.p.keys.length === 1 ? ta("keyOne") : ta("keysCount", { n: props.p.keys.length })}</span>
            </Show>
            <Show when={props.p.modelCount > 0}>
              <span>{props.p.modelCount === 1 ? ta("modelOne") : ta("models", { n: props.p.modelCount })}</span>
            </Show>
            <Show when={limits().length > 0}>
              <span>
                {ta("freeLimits")}: {limits().join(" · ")}
              </span>
            </Show>
          </span>
          <Show when={props.p.lastError && props.p.health !== "ok" && props.p.health !== "unknown"}>
            <span class="settings-row__desc pm-acc-meta pm-acc-meta--error">
              {ta("lastError")}: {keyUnreadable(props.p) ? ta("keyUnreadableDetail") : (props.p.lastError ?? "").slice(0, 200)}
            </span>
          </Show>
        </div>
        <div class="settings-row__control">
          <Show when={props.p.signupUrl && (usesKeys() || isCli() || props.p.tier === "local")} fallback={<Show when={props.p.auth === "none" && props.p.tier !== "local"}><span class="pm-acc-hint">{ta("noKeyNeeded")}</span></Show>}>
            <ExternalLink class="btn btn--sm" href={props.p.signupUrl as string}>
              {isCli() ? ta("getKeyCli") : props.p.tier === "local" ? ta("getLocal") : ta("getKey")}
            </ExternalLink>
          </Show>
          <button
            type="button"
            class="btn btn--sm btn--ghost"
            aria-expanded={open() ? "true" : "false"}
            title={open() ? ta("hide") : ta("manage")}
            aria-label={`${localizeName(props.p.displayName)}: ${open() ? ta("hide") : ta("manage")}`}
            onClick={() => setOpen(!open())}
          >
            <Icon name={open() ? "chevronUp" : "chevronsUpDown"} />
          </button>
          <Switch size="sm" ariaLabel={ta("enabledAria", { name: localizeName(props.p.displayName) })} checked={props.p.enabled} onChange={(v) => void setEnabled(props.p.id, v)} />
        </div>
      </div>
      <Show when={open()}>
        <Show when={isCli()}>
          <CliPanel p={props.p} cli={cli()} />
        </Show>
        <Show when={usesKeys()}>
          <KeyPanel p={props.p} now={now()} />
        </Show>
        <div class="pm-acc-panel">
          <div class="pm-acc-actions">
            <button type="button" class="btn btn--sm" disabled={testing()} onClick={() => void test()}>
              {testing() ? ta("testing") : ta("testConnection")}
            </button>
            <Show when={props.p.docsUrl}>
              {(url) => (
                <ExternalLink class="btn btn--sm btn--ghost" href={url()}>
                  {ta("docs")}
                </ExternalLink>
              )}
            </Show>
            <Show when={!props.p.builtin}>
              <button type="button" class="btn btn--sm danger" disabled={deleting()} onClick={() => void del()}>
                {ta("customDelete")}
              </button>
            </Show>
            <Show when={result()}>
              {(r) => (
                <span class={r().ok ? "pm-acc-hint" : "pm-acc-hint pm-acc-meta--error"} role="status">
                  {r().text}
                </span>
              )}
            </Show>
          </div>
          <Show when={freeNote()}>{(n) => <p class="pm-acc-hint">{ta("freeLimits")}: {n()}</p>}</Show>
          <Show when={props.p.baseUrl}>{(u) => <p class="pm-acc-hint">{ta("baseUrl")}: <code>{u()}</code></p>}</Show>
          <Show when={props.p.apiKeyEnv}>{(e) => <p class="pm-acc-hint">{ta("envKey", { env: e() })}</p>}</Show>
          <Show when={props.p.requestsToday > 0}>
            <p class="pm-acc-hint">{ta("usageToday", { req: formatCount(props.p.requestsToday), tok: formatCount(props.p.tokensToday) })}</p>
          </Show>
        </div>
      </Show>
    </div>
  );
}

function CustomEndpoint() {
  const [open, setOpen] = createSignal(false);
  const [id, setId] = createSignal("");
  const [name, setName] = createSignal("");
  const [url, setUrl] = createSignal("");
  const [key, setKey] = createSignal("");
  const [visible, setVisible] = createSignal(false);
  const [modelIds, setModelIds] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  // Plain flag, not the signal: two submits in one tick must save once.
  let saving = false;
  const submit = async (event: Event) => {
    event.preventDefault();
    if (saving) {
      return;
    }
    // The server would quietly replace an endpoint saved under the same id; built-in ids are refused there in English.
    const problem = customEndpointProblem({ id: id(), baseUrl: url(), existingIds: (providers() ?? []).map((p) => p.id) });
    if (problem) {
      setError(ta(problem, { id: id().trim().toLowerCase() }));
      return;
    }
    saving = true;
    setBusy(true);
    setError(null);
    try {
      await saveCustom({
        id: id().trim(),
        displayName: name().trim() || id().trim(),
        baseUrl: url().trim(),
        apiKey: key().trim(),
        models: modelIds().split("\n").map((s) => s.trim()).filter(Boolean),
      });
      setId("");
      setName("");
      setUrl("");
      setKey("");
      setModelIds("");
      setOpen(false);
      say("success", ta("saved"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      saving = false;
      setBusy(false);
    }
  };
  return (
    <SettingsSection
      title={ta("customTitle")}
      description={ta("customDesc")}
      actions={
        <button type="button" class="btn btn--sm" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
          {open() ? ta("close") : ta("customAdd")}
        </button>
      }
    >
      <Show when={open()}>
        <form
          class="pm-acc-panel pm-acc-form pm-acc-form--wide"
          onSubmit={(e) => void submit(e)}
          onInput={() => setError(null)}
          novalidate
          onKeyDown={(e) => {
            // Esc closes the form; what was typed stays for the next time it opens.
            if (e.key === "Escape" && !busy()) {
              e.preventDefault();
              e.stopPropagation();
              setOpen(false);
            }
          }}
          autocomplete="off"
        >
          <label class="pm-acc-field">
            <span>{ta("customId")}</span>
            <input class="settings-input" required maxlength={48} pattern="[A-Za-z0-9._\-]+" placeholder="my-server" value={id()} disabled={busy()} onInput={(e) => setId(e.currentTarget.value)} />
            <span class="pm-acc-hint">{ta("customIdHint")}</span>
          </label>
          <label class="pm-acc-field">
            <span>{ta("customName")}</span>
            <input class="settings-input" value={name()} disabled={busy()} onInput={(e) => setName(e.currentTarget.value)} />
          </label>
          <label class="pm-acc-field">
            <span>{ta("customUrl")}</span>
            <input class="settings-input" required type="url" placeholder={ta("customUrlHint")} value={url()} disabled={busy()} onInput={(e) => setUrl(e.currentTarget.value)} />
          </label>
          <label class="pm-acc-field">
            <span>{ta("customKey")}</span>
            <SettingsSecretInput ariaLabel={ta("customKey")} value={key()} visible={visible()} disabled={busy()} toggleLabel={visible() ? ta("keyHide") : ta("keyShow")} onInput={setKey} onToggle={() => setVisible(!visible())} />
          </label>
          <label class="pm-acc-field pm-acc-span">
            <span>{ta("customModels")}</span>
            <textarea class="settings-input" spellcheck={false} value={modelIds()} disabled={busy()} onInput={(e) => setModelIds(e.currentTarget.value)} />
          </label>
          <div class="pm-acc-actions pm-acc-span">
            <button type="submit" class="btn primary" disabled={busy() || !id().trim() || !url().trim()}>
              {busy() ? ta("saving") : ta("customSave")}
            </button>
            <Show when={error()}>{(e) => <span class="pm-acc-hint pm-acc-meta--error" role="alert">{e()}</span>}</Show>
          </div>
        </form>
      </Show>
    </SettingsSection>
  );
}

export function ProvidersTab() {
  const app = useApplication();
  const [query, setQuery] = createSignal("");
  const filtered = createMemo(() => {
    const q = query();
    const all = providers() ?? [];
    // Search what the reader sees (the Turkish name and description too), not only the English catalog text.
    return all.filter((p) =>
      searchMatches(
        `${localizeName(p.displayName)} ${p.displayName} ${p.id} ${providerDescription(p.id, p.description, sanitizeDescription) ?? ""} ${sanitizeDescription(p.description) ?? ""}`,
        q,
      ),
    );
  });
  const grouped = createMemo(() => GROUPS.map((g) => ({ ...g, items: filtered().filter((p) => groupOf(p) === g.tier) })).filter((g) => g.items.length > 0));
  return (
    <div class="pm-acc-stack">
      <p class="pm-acc-hint">{ta("providersIntro")}</p>
      <div class="pm-acc-toolbar">
        <input class="settings-input" type="search" aria-label={ta("searchProviders")} placeholder={ta("searchProviders")} value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
      </div>
      <Show when={grouped().length > 0} fallback={<SettingsEmpty message={ta("noProviderMatch")} />}>
        <For each={grouped()} keyed={(g) => g.tier}>
          {(g) => (
            <SettingsSection title={ta(g().title)} description={ta(g().desc)} count={g().items.length}>
              <Show when={g().tier === "local" && advertised(METHOD.localRecommend)}>
                <div class="pm-acc-item">
                  <div class="settings-row">
                    <div class="settings-row__text">
                      <span class="settings-row__title">{ta("localLink")}</span>
                      <span class="settings-row__desc">{ta("localLinkDesc")}</span>
                    </div>
                    <div class="settings-row__control">
                      <a
                        class="btn btn--sm primary"
                        href={new URL("polymind/local", document.baseURI).toString()}
                        onClick={(e) => handleNavigationClick(e, () => app.navigate("local-models"))}
                      >
                        {ta("localOpen")}
                      </a>
                    </div>
                  </div>
                </div>
              </Show>
              <div role="list">
                <For each={g().items} keyed={(p) => p.id}>
                  {(p) => <ProviderRow p={p()} />}
                </For>
              </div>
            </SettingsSection>
          )}
        </For>
      </Show>
      <CustomEndpoint />
    </div>
  );
}
