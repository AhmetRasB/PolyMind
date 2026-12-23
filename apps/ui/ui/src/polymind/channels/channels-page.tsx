// POLYMIND: Channels. Telegram, Discord, Slack and webhook channels that let people talk to Polymind agents: add, edit,
// turn on/off, test, delete, pairing approvals, allowed senders, which agent/model answers. Tokens never come back from
// the gateway; only "set" and the last four characters.
import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { CopyButton } from "../../components/solid/copy-button.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import {
  RetryAction,
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPageHeader,
  SettingsRow,
  SettingsSecretInput,
  SettingsSection,
  SettingsStatus,
  SettingsToggleRow,
  SettingsUnavailable,
} from "../../components/solid/settings-ui.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { registerRouteSubtitlesEnglish } from "../../i18n/locales/en-route-subtitles.ts";
import { registerEnglishCatalog, t } from "../../lib/reactive/i18n.ts";
import {
  allowListText,
  allowsEveryone,
  MODEL_PRESETS,
  modelPresetKey,
  channelFormChanged,
  parseAllowList,
  revealSecretPanel,
  saveWarnings,
  secretFields,
  stateKey,
  subscriptionModelPublic,
  stateTone,
  testLine,
  type ChannelRow,
  type TestOutcome,
} from "./logic.ts";
import {
  activate,
  advertised,
  bindApp,
  data,
  errorText,
  fail,
  load,
  loadError,
  loading,
  loadModels,
  METHOD,
  models,
  notice,
  pairings,
  removeChannel,
  resolvePairing,
  saveChannel,
  say,
  secretOnce,
  setChannelEnabled,
  setNotice,
  setSecretOnce,
  testChannel,
  tests,
  type KindView,
  type PairingView,
} from "./store.ts";
import { agentLabel, kindReason, tc, type ChannelStringKey } from "./strings.ts";
import "./channels.css";

type Editor = { mode: "add"; kind: KindView } | { mode: "edit"; id: string };

const STATE_LABEL: Record<ReturnType<typeof stateKey>, ChannelStringKey> = {
  running: "stateRunning",
  connecting: "stateConnecting",
  error: "stateError",
  disabled: "stateDisabled",
  detached: "stateDetached",
  webhookReady: "stateWebhookReady",
};

const HELP: Record<string, ChannelStringKey> = {
  telegram: "helpTelegram",
  discord: "helpDiscord",
  slack: "helpSlack",
  webhook: "helpWebhook",
};

export function ChannelsPage() {
  registerEnglishCatalog(registerRouteSubtitlesEnglish);
  const app = useApplication();
  bindApp(app);
  const connected = () => app.gateway.snapshot.phase === "connected";
  const [editor, setEditor] = createSignal<Editor | null>(null);
  onSettled(() => {
    // Change events only reload while this page is open.
    const release = activate();
    const timer = setInterval(() => {
      // a hidden tab does not poll; it catches up on the next tick once visible
      if (advertised(METHOD.list) && connected() && (typeof document === "undefined" || document.visibilityState === "visible")) {
        void load(true);
      }
    }, 5000);
    return () => {
      clearInterval(timer);
      release();
    };
  });
  // Re-run when the gateway `hello` lands: a deep link / reload renders before it arrives. The load runs in the
  // effect's apply phase: writing signals from a memo is refused by Solid (REACTIVE_WRITE_IN_OWNED_SCOPE).
  const ready = createMemo(() => advertised(METHOD.list) && connected());
  createEffect(ready, (ok) => {
    if (ok) {
      void load();
      void loadModels();
    }
  });
  return (
    <div class="pm-ch-page">
      <SettingsPageHeader title={t("tabs.channels")} subtitle={t("subtitles.channels")} />
      <SettingsWorkspace>
        <Show when={advertised(METHOD.list)} fallback={<SettingsUnavailable message={connected() ? tc("unavailable") : tc("reconnecting")} />}>
          <div class="pm-ch-stack" data-started={ready() ? "1" : "0"}>
            <p class="pm-ch-hint">{tc("intro")}</p>
            <Show when={notice()}>
              {(n) => (
                <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={tc("close")}>
                  {n().text}
                </InlineAlert>
              )}
            </Show>
            <Show when={loadError()}>
              {(e) => (
                <InlineAlert tone="danger" action={<RetryAction onRetry={() => void load()} label={tc("retry")} />}>
                  {e()}
                </InlineAlert>
              )}
            </Show>
            <Show
              when={data()}
              fallback={
                <Show when={!loadError() && connected()} fallback={<SettingsEmpty message={connected() ? tc("loading") : tc("reconnecting")} />}>
                  <SettingsLoadingSkeleton rows={4} />
                </Show>
              }
            >
              {(d) => (
                <>
                  <Show when={d().runtime === "detached"}>
                    <InlineAlert tone="info" title={tc("detachedTitle")}>
                      {tc("detachedBody")}
                    </InlineAlert>
                  </Show>
                  {/* The one-time secret shows inside its channel's row; here only while that row is not listed yet. */}
                  <Show when={secretOnce() && !d().channels.some((c) => c.id === secretOnce()?.channelId) ? secretOnce() : null}>
                    {(s) => <SecretOnce channelId={s().channelId} name={s().name} secret={s().secret} />}
                  </Show>
                  <ListSection editor={editor()} setEditor={setEditor} />
                  <PairingSection />
                  <AddSection editor={editor()} setEditor={setEditor} />
                </>
              )}
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}

// ------------------------------------------------------------------ one-time secret

function WebhookAddress(props: { channel: ChannelRow }) {
  const address = () => props.channel.webhookUrl ?? props.channel.webhookPath ?? "";
  return (
    <>
      <span class="pm-ch-hint">{tc("hookUrl")}</span>
      <span class="pm-ch-code">
        <code data-testid="channel-webhook-address">{address()}</code>
        <CopyButton text={address()} idleLabel={tc("copy")} />
      </span>
      <Show when={!props.channel.webhookUrl || !data()?.apiServerRunning}>
        <span class="pm-ch-hint">{data()?.runtime === "detached" ? tc("hookDetached") : tc("hookApiOff")}</span>
      </Show>
    </>
  );
}

function SecretOnce(props: { channelId: string; name: string; secret: string }) {
  const channel = () => data()?.channels.find((c) => c.id === props.channelId);
  // Shown only this once: bring it to where the user is (the add form may be far below) and focus its Copy button.
  let copyButton: HTMLButtonElement | undefined;
  const reveal = (el: HTMLDivElement) => queueMicrotask(() => revealSecretPanel(el, copyButton));
  return (
    <div class="pm-ch-secret-wrap" tabindex={-1} ref={reveal} data-testid="channel-secret-panel">
    <InlineAlert tone="warning" title={`${tc("secretOnceTitle")} (${props.name})`} onDismiss={() => setSecretOnce(null)} dismissLabel={tc("close")}>
      <div class="pm-ch-secret-once">
        <span>{tc("secretOnceBody")}</span>
        <span class="pm-ch-code">
          <code data-testid="channel-secret-once">{props.secret}</code>
          <CopyButton text={props.secret} idleLabel={tc("copy")} ref={(el) => (copyButton = el)} />
        </span>
        <Show when={channel()}>{(c) => <WebhookAddress channel={c()} />}</Show>
      </div>
    </InlineAlert>
    </div>
  );
}

// ------------------------------------------------------------------ list

function ListSection(props: { editor: Editor | null; setEditor: (e: Editor | null) => void }) {
  const rows = () => data()?.channels ?? [];
  return (
    <SettingsSection
      title={tc("listTitle")}
      description={tc("listDesc")}
      actions={
        <button type="button" class="btn btn--sm" disabled={loading()} onClick={() => void load()}>
          {tc("refresh")}
        </button>
      }
    >
      <Show when={rows().length > 0} fallback={<SettingsEmpty message={tc("listEmpty")} />}>
        <For each={rows()} keyed={(c) => c.id}>
          {(c) => <ChannelItem row={c} editor={props.editor} setEditor={props.setEditor} />}
        </For>
      </Show>
    </SettingsSection>
  );
}

function ChannelItem(props: { row: () => ChannelRow; editor: Editor | null; setEditor: (e: Editor | null) => void }) {
  const row = props.row;
  const [busy, setBusy] = createSignal(false);
  // An error of this row's own switch, shown next to it (the page notice may be scrolled out of view).
  const [rowError, setRowError] = createSignal<string | null>(null);
  // Plain flag, not the signal: a second click in the same tick must already see it.
  let toggling = false;
  const key = () => stateKey(row());
  const test = () => tests()[row().id];
  const testResult = () => {
    const v = test();
    return v && v !== "running" ? v : undefined;
  };
  const agentName = () => {
    const id = row().agentProfileId;
    const agent = id ? data()?.agents.find((a) => a.id === id) : undefined;
    return agent ? agentLabel(agent) : undefined;
  };
  const editing = () => props.editor?.mode === "edit" && props.editor.id === row().id;
  const facts = () => {
    const r = row();
    const parts: string[] = [];
    parts.push(r.messagesHandled > 0 ? tc("factMessages", { n: r.messagesHandled }) : tc("factNoMessages"));
    if (r.lastActivityAt) {
      parts[0] = `${parts[0]}, ${tc("factLast", { ago: formatRelativeTimestamp(r.lastActivityAt) })}`;
    }
    if (r.kind !== "webhook") {
      parts.push(r.allowFrom.includes("*") ? tc("factAllSenders") : r.allowFrom.length > 0 ? tc("factSenders", { n: r.allowFrom.length }) : tc("factNoSenders"));
    }
    if (agentName()) {
      parts.push(tc("factAgent", { name: agentName() ?? "" }));
    } else if (r.agentProfileId && data()?.agents) {
      parts.push(tc("factAgentMissing"));
    }
    const preset = modelPresetKey(r.model);
    parts.push(r.model ? tc("factModel", { model: preset ? tc(preset) : r.model }) : tc("factAutoModel"));
    if (r.kind === "webhook") {
      parts.push(r.tokenSet ? tc("hookSecretSet", { hint: r.tokenHint ?? "" }) : tc("hookSecretMissing"));
    } else {
      parts.push(r.tokenSet ? tc("tokenSet", { hint: r.tokenHint ?? "" }) : tc("tokenMissing"));
    }
    if (r.pendingPairings > 0) {
      parts.push(tc("factPending", { n: r.pendingPairings }));
    }
    return parts.filter(Boolean).join(" · ");
  };
  const toggle = async (on: boolean) => {
    if (toggling) {
      return;
    }
    toggling = true;
    setBusy(true);
    setRowError(null);
    try {
      await setChannelEnabled(row().id, on);
    } catch (e) {
      setRowError(errorText(e));
    } finally {
      toggling = false;
      setBusy(false);
    }
  };
  const remove = async () => {
    const confirmed = await showConfirmDialog({
      title: tc("removeTitle"),
      message: tc("removeConfirm", { name: row().name }),
      confirmLabel: tc("remove"),
      danger: true,
    });
    if (!confirmed) {
      return;
    }
    setBusy(true);
    try {
      const name = row().name;
      await removeChannel(row().id);
      if (editing()) {
        props.setEditor(null);
      }
      say("success", tc("removed", { name }));
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="pm-ch-item" data-channel-id={row().id}>
      <SettingsRow
        title={
          <span class="pm-ch-title">
            <span>{row().name}</span>
            <span class="pm-ch-badge">{row().kindLabel}</span>
            <SettingsStatus kind={stateTone(row().state)} label={tc(STATE_LABEL[key()])} />
          </span>
        }
        description={
          <>
            <span class="pm-ch-facts">{facts()}</span>
            <Show when={row().error && row().enabled}>
              <span class="pm-ch-error" role="alert">
                {row().error}
              </span>
            </Show>
            <Show when={rowError()}>
              {(e) => (
                <span class="pm-ch-error" role="alert" data-testid="channel-row-error">
                  {e()}
                </span>
              )}
            </Show>
          </>
        }
        control={
          <span class="pm-ch-actions">
            <button type="button" class="btn btn--sm" disabled={busy() || test() === "running"} onClick={() => void testChannel(row().id)}>
              {test() === "running" ? tc("testing") : tc("test")}
            </button>
            <button type="button" class="btn btn--sm" aria-expanded={editing() ? "true" : "false"} onClick={() => {
                setRowError(null);
                props.setEditor(editing() ? null : { mode: "edit", id: row().id });
              }}>
              {editing() ? tc("close") : tc("edit")}
            </button>
            <button type="button" class="btn btn--sm danger" disabled={busy()} onClick={() => void remove()}>
              {tc("remove")}
            </button>
            <Switch checked={row().enabled} saving={busy()} ariaLabel={tc("toggleLabel", { name: row().name })} onChange={(v) => void toggle(v)} />
          </span>
        }
      />
      <Show when={row().kind === "webhook"}>
        <div class="pm-ch-test pm-ch-hook">
          <WebhookAddress channel={row()} />
        </div>
      </Show>
      <Show when={secretOnce()?.channelId === row().id ? secretOnce() : null}>
        {(s) => <SecretOnce channelId={s().channelId} name={s().name} secret={s().secret} />}
      </Show>
      <Show when={testResult()}>{(r) => <TestLine r={r} />}</Show>
      <Show when={editing()}>
        <ChannelForm channel={row()} kindId={row().kind} onDone={() => props.setEditor(null)} />
      </Show>
    </div>
  );
}

function TestLine(props: { r: () => TestOutcome & { testedAt: number } }) {
  const r = props.r;
  // A failed simulated check (no token, Slack without its app token) shows why, not the generic "simulated" line.
  const text = () => {
    const line = testLine(r());
    return tc(line.key, line.params);
  };
  return (
    <div class={["pm-ch-test", r().ok ? "pm-ch-test--ok" : "pm-ch-test--bad"]} role="status">
      <span>{text()}</span>
      <span class="pm-ch-hint">{tc("testAt", { ago: formatRelativeTimestamp(r().testedAt) })}</span>
    </div>
  );
}

// ------------------------------------------------------------------ pairing

function PairingSection() {
  const limits = () => data()?.limits;
  return (
    <SettingsSection title={tc("pairTitle")} description={tc("pairDesc", { min: Math.round((limits()?.ttlMs ?? 600000) / 60000) })}>
      <Show when={pairings().length > 0} fallback={<SettingsEmpty message={data()?.runtime === "detached" ? tc("pairEmptyDetached") : tc("pairEmpty")} />}>
        <For each={pairings()} keyed={(p) => `${p.channelId}:${p.code}`}>
          {(p) => <PairingItem p={p} />}
        </For>
        <p class="pm-ch-hint pm-ch-pad">{tc("pairLimit", { n: limits()?.pendingPerChannel ?? 20 })}</p>
      </Show>
    </SettingsSection>
  );
}

function PairingItem(props: { p: () => PairingView }) {
  const p = props.p;
  const [busy, setBusy] = createSignal(false);
  const act = async (approve: boolean) => {
    setBusy(true);
    const sender = p().sender;
    try {
      await resolvePairing(p(), approve);
      say("success", tc(approve ? "pairApproved" : "pairDenied", { sender }));
    } catch (e) {
      fail(e);
      void load(true);
    } finally {
      setBusy(false);
    }
  };
  return (
    <SettingsRow
      title={tc("pairFrom", { sender: p().sender, channel: p().channelName })}
      description={
        <span class="pm-ch-facts">
          {p().kindLabel} · <span class="pm-ch-mono">{tc("pairCode", { code: p().code })}</span> · {tc("pairExpires", { ago: formatRelativeTimestamp(p().expiresAt) })}
        </span>
      }
      control={
        <span class="pm-ch-actions">
          <button type="button" class="btn btn--sm primary" disabled={busy()} onClick={() => void act(true)}>
            {tc("pairApprove")}
          </button>
          <button type="button" class="btn btn--sm" disabled={busy()} onClick={() => void act(false)}>
            {tc("pairDeny")}
          </button>
        </span>
      }
    />
  );
}

// ------------------------------------------------------------------ add

function AddSection(props: { editor: Editor | null; setEditor: (e: Editor | null) => void }) {
  const adding = () => (props.editor?.mode === "add" ? props.editor.kind : null);
  return (
    <SettingsSection title={tc("addTitle")} description={tc("addDesc")}>
      <For each={data()?.kinds ?? []} keyed={(k) => k.id}>
        {(k) => (
          <div class="pm-ch-item">
          <SettingsRow
            title={
              <span class="pm-ch-title">
                <span>{k().label}</span>
                <Show when={!k().available}>
                  <span class="pm-ch-badge">{tc("notAvailable")}</span>
                </Show>
              </span>
            }
            description={<span class="pm-ch-facts">{k().available ? tc(HELP[k().id] ?? "helpWebhook") : kindReason(k().id, k().reason ?? null)}</span>}
            control={
              <Show when={k().available}>
                <button
                  type="button"
                  class="btn btn--sm"
                  aria-expanded={adding()?.id === k().id ? "true" : "false"}
                  onClick={() => props.setEditor(adding()?.id === k().id ? null : { mode: "add", kind: k() })}
                >
                  {adding()?.id === k().id ? tc("close") : tc("add")}
                </button>
              </Show>
            }
          />
          <Show when={adding()?.id === k().id}>
            <ChannelForm kindId={k().id} kindLabel={k().label} onDone={() => props.setEditor(null)} />
          </Show>
          </div>
        )}
      </For>
    </SettingsSection>
  );
}

// ------------------------------------------------------------------ form

function ChannelForm(props: { channel?: ChannelRow; kindId: string; kindLabel?: string; onDone: () => void }) {
  const init = props.channel;
  const kind = props.kindId;
  const fields = secretFields(kind);
  const [name, setName] = createSignal(init?.name ?? "");
  const [token, setToken] = createSignal("");
  const [appToken, setAppToken] = createSignal("");
  const [showToken, setShowToken] = createSignal(false);
  const [showApp, setShowApp] = createSignal(false);
  const [agent, setAgent] = createSignal(init?.agentProfileId ?? "");
  const [model, setModel] = createSignal(init?.model ?? "");
  const [allow, setAllow] = createSignal(allowListText(init?.allowFrom ?? []));
  const [mention, setMention] = createSignal(init?.requireMention ?? true);
  const [enabled, setEnabled] = createSignal(init ? init.enabled : true);
  const [defaultTo, setDefaultTo] = createSignal(init?.settings.default_to ?? "");
  const [url, setUrl] = createSignal(init?.settings.url ?? "");
  const [rotate, setRotate] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  // Plain flag, not the `busy` signal: Solid batches the write, so a second submit in the same tick would read it stale.
  let submitting = false;
  const values = () => ({
    name: name(),
    token: token(),
    appToken: appToken(),
    agent: agent(),
    model: model(),
    allow: allow(),
    mention: mention(),
    enabled: enabled(),
    defaultTo: defaultTo(),
    url: url(),
    rotate: rotate(),
  });
  // what the form showed when it opened (the same values the signals start with)
  const opened = {
    name: init?.name ?? "",
    token: "",
    appToken: "",
    agent: init?.agentProfileId ?? "",
    model: init?.model ?? "",
    allow: allowListText(init?.allowFrom ?? []),
    mention: init?.requireMention ?? true,
    enabled: init ? init.enabled : true,
    defaultTo: init?.settings.default_to ?? "",
    url: init?.settings.url ?? "",
    rotate: false,
  };
  // Cancel and Esc ask before throwing edits away (S2-21). A plain flag stops a second Esc from opening a second dialog.
  let asking = false;
  const leave = async () => {
    if (asking || busy()) {
      return;
    }
    if (channelFormChanged(opened, values())) {
      asking = true;
      try {
        const discard = await showConfirmDialog({
          title: tc("discardTitle"),
          message: tc("discardBody"),
          confirmLabel: tc("discardConfirm"),
          cancelLabel: tc("keepEditing"),
          danger: true,
        });
        if (!discard) {
          return;
        }
      } finally {
        asking = false;
      }
    }
    props.onDone();
  };
  const kindLabel = () => props.channel?.kindLabel ?? props.kindLabel ?? kind;
  const modelOptions = createMemo(() => {
    const list: { value: string; label: string }[] = [
      { value: "", label: tc("fModelAuto") },
      { value: "polymind/free", label: tc("fModelFree") },
      { value: "polymind/auto", label: tc("fModelAny") },
    ];
    for (const m of models()) {
      if (!(MODEL_PRESETS as readonly string[]).includes(m.ref)) {
        list.push({ value: m.ref, label: `${m.providerName} · ${m.name}` });
      }
    }
    const cur = model();
    if (cur && !list.some((o) => o.value === cur)) {
      list.push({ value: cur, label: cur });
    }
    return list;
  });
  const agentOptions = createMemo(() => {
    const list = [{ value: "", label: tc("fAgentDefault") }, ...(data()?.agents ?? []).map((a) => ({ value: a.id, label: `${agentLabel(a)} (@${a.handle})` }))];
    // A deleted agent stays selected (and visible as such) until the user picks another one.
    const cur = agent();
    if (cur && !list.some((o) => o.value === cur)) {
      list.push({ value: cur, label: tc("fAgentMissing") });
    }
    return list;
  });
  const secretPlaceholder = (set: boolean, hint: string | null) => (set ? tc("fSecretSet", { hint: hint ?? "" }) : tc("fSecretEmpty"));
  const submit = async (event: Event) => {
    event.preventDefault();
    if (submitting) {
      return;
    }
    if (!name().trim()) {
      setError(tc("needName"));
      return;
    }
    submitting = true;
    setBusy(true);
    setError(null);
    try {
      const settings: { default_to?: string; url?: string } = {};
      if (kind !== "webhook") {
        settings.default_to = defaultTo().trim();
      } else {
        settings.url = url().trim();
      }
      const r = await saveChannel({
        ...(init ? { id: init.id } : { kind }),
        name: name().trim(),
        enabled: enabled(),
        agentProfileId: agent(),
        model: model(),
        allowFrom: parseAllowList(allow()),
        requireMention: mention(),
        settings,
        ...(token().trim() ? { token: token().trim() } : {}),
        ...(appToken().trim() ? { appToken: appToken().trim() } : {}),
        ...(rotate() ? { rotateSecret: true } : {}),
      });
      setToken("");
      setAppToken("");
      if (saveWarnings(r).includes("subscription_model_public")) {
        say("warning", tc("savedSubscriptionPublic"));
      } else {
        say("success", init ? tc("saved") : tc("added", { name: r.channel.name }));
      }
      props.onDone();
    } catch (e) {
      setError(errorText(e));
    } finally {
      submitting = false;
      setBusy(false);
    }
  };
  return (
    <form
      class="pm-ch-panel pm-ch-form"
      ref={(el) => queueMicrotask(() => el.scrollIntoView?.({ block: "nearest", behavior: "smooth" }))}
      onSubmit={(e) => void submit(e)}
      // a changed field makes the last error stale
      onInput={() => setError(null)}
      onChange={() => setError(null)}
      onKeyDown={(e) => {
        // Esc closes the form (a native select or the browser may already have used the key), asking first when
        // something was edited
        if (e.key === "Escape" && !e.defaultPrevented && !busy()) {
          e.preventDefault();
          e.stopPropagation();
          void leave();
        }
      }}
      autocomplete="off"
      data-testid="channel-form">
      <h3 class="pm-ch-form-title pm-ch-span">{init ? tc("formEditTitle", { name: init.name }) : tc("formAddTitle", { kind: kindLabel() })}</h3>
      <label class="pm-ch-field">
        <span>{tc("fName")}</span>
        <input class="settings-input" required maxlength={80} value={name()} disabled={busy()} onInput={(e) => setName(e.currentTarget.value)} />
        <span class="pm-ch-hint">{tc("fNameHint")}</span>
      </label>
      <Show when={fields.token}>
        <label class="pm-ch-field">
          <span>{tc("fToken")}</span>
          <SettingsSecretInput
            ariaLabel={tc("fToken")}
            value={token()}
            placeholder={secretPlaceholder(init?.tokenSet === true, init?.tokenHint ?? null)}
            visible={showToken()}
            disabled={busy()}
            toggleLabel={showToken() ? tc("hide") : tc("show")}
            onInput={setToken}
            onToggle={() => setShowToken(!showToken())}
          />
        </label>
      </Show>
      <Show when={fields.appToken}>
        <label class="pm-ch-field">
          <span>{tc("fAppToken")}</span>
          <SettingsSecretInput
            ariaLabel={tc("fAppToken")}
            value={appToken()}
            placeholder={secretPlaceholder(init?.appTokenSet === true, init?.appTokenHint ?? null)}
            visible={showApp()}
            disabled={busy()}
            toggleLabel={showApp() ? tc("hide") : tc("show")}
            onInput={setAppToken}
            onToggle={() => setShowApp(!showApp())}
          />
        </label>
      </Show>
      <Show when={fields.tokenIsHookSecret}>
        <div class="pm-ch-field pm-ch-span">
          <span>{tc("fTokenSecret")}</span>
          <span class="pm-ch-hint">{init?.tokenSet ? tc("fHookSecretSet", { hint: init.tokenHint ?? "" }) : tc("fSecretNone")}</span>
          <Show when={init}>
            {(c) => (
              <>
                <WebhookAddress channel={c()} />
                <span class="pm-ch-hint">{tc("hookHeader")}</span>
              </>
            )}
          </Show>
        </div>
        <Show when={init}>
          <label class="pm-ch-check pm-ch-span">
            <input type="checkbox" checked={rotate()} disabled={busy()} onChange={(e) => setRotate(e.currentTarget.checked)} />
            <span>
              {tc("fRotate")} <span class="pm-ch-hint">{tc("fRotateHint")}</span>
            </span>
          </label>
        </Show>
      </Show>
      <label class="pm-ch-field">
        <span>{tc("fAgent")}</span>
        <SettingsSelect aria-label={tc("fAgent")} value={agent()} options={agentOptions()} disabled={busy()} onChange={(e) => setAgent(e.currentTarget.value)} />
      </label>
      <label class="pm-ch-field">
        <span>{tc("fModel")}</span>
        <SettingsSelect aria-label={tc("fModel")} value={model()} options={modelOptions()} disabled={busy()} onChange={(e) => setModel(e.currentTarget.value)} />
        <Show when={kind !== "webhook" && subscriptionModelPublic(model(), parseAllowList(allow()), models())}>
          <span class="pm-ch-error" role="status" data-testid="channel-subscription-public">
            {tc("fSubscriptionPublic")}
          </span>
        </Show>
      </label>
      <Show when={kind !== "webhook"}>
        <label class="pm-ch-field pm-ch-span">
          <span>{tc("fAllow")}</span>
          <textarea class="settings-input" spellcheck={false} rows={3} value={allow()} disabled={busy()} onInput={(e) => setAllow(e.currentTarget.value)} />
          <span class="pm-ch-hint">{tc("fAllowHint")}</span>
          <Show when={allowsEveryone(parseAllowList(allow()))}>
            <span class="pm-ch-error" role="status" data-testid="channel-allow-everyone">
              {tc("fAllowEveryone")}
            </span>
          </Show>
        </label>
        <label class="pm-ch-field pm-ch-span">
          <span>{tc("fDefaultTo")}</span>
          <input class="settings-input" maxlength={128} value={defaultTo()} disabled={busy()} onInput={(e) => setDefaultTo(e.currentTarget.value)} />
          <span class="pm-ch-hint">{tc("fDefaultToHint")}</span>
        </label>
        <div class="pm-ch-span">
          <SettingsToggleRow title={tc("fMention")} description={tc("fMentionDesc")} checked={mention()} disabled={busy()} onChange={(v) => void setMention(v)} />
        </div>
      </Show>
      <Show when={kind === "webhook"}>
        <label class="pm-ch-field pm-ch-span">
          <span>{tc("fUrl")}</span>
          <input class="settings-input" type="url" maxlength={2048} placeholder="https://" value={url()} disabled={busy()} onInput={(e) => setUrl(e.currentTarget.value)} />
          <span class="pm-ch-hint">{tc("fUrlHint")}</span>
        </label>
      </Show>
      <div class="pm-ch-span">
        <SettingsToggleRow title={tc("fEnabled")} checked={enabled()} disabled={busy()} onChange={(v) => void setEnabled(v)} />
      </div>
      <div class="pm-ch-actions pm-ch-span">
        <button type="submit" class="btn primary" disabled={busy() || !name().trim()}>
          {init ? tc("save") : tc("saveAdd")}
        </button>
        <button type="button" class="btn" disabled={busy()} onClick={() => void leave()}>
          {tc("cancel")}
        </button>
        <Show when={error()}>
          {(e) => (
            <span class="pm-ch-error" role="alert">
              {e()}
            </span>
          )}
        </Show>
      </div>
    </form>
  );
}
