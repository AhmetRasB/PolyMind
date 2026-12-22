// POLYMIND: Access. How this Polymind can be reached: the window connection (address, masked token, allowed origins, open
// windows) and the local API server (on/off, port, MCP endpoint, API keys).
import { createSignal, For, Show } from "solid-js";
import { SettingsRow, SettingsSection, SettingsStatus, SettingsToggleRow } from "../../components/solid/settings-ui.tsx";
import { copyToClipboard } from "../../lib/clipboard.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { copyPendingText } from "./clipboard.ts";
import { parsePort } from "./logic.ts";
import { advertised, call, createNotice, loadOnce } from "./rpc.ts";
import { RemoteSection } from "./remote-section.tsx"; // POLYMIND: remote access
import { ta, type AccessStringKey } from "./strings.ts";
import { ConfirmButton, PageShell } from "./ui.tsx";

type Api = {
  available: boolean;
  enabled?: boolean;
  host?: string;
  port?: number;
  mcpServer?: boolean;
  running?: boolean;
  url?: string | null;
  requestsServed?: number;
  error?: string | null;
  keys?: { id: string; masked: string }[];
  endpoints?: { id: string; path: string }[];
};
type Overview = {
  ui: { url: string | null; port: number | null; bind: string; tokenMasked: string; tokenPersistent: boolean; windows: number };
  origins: { builtin: string[]; extra: string[] };
  api: Api;
};

const ENDPOINT_LABEL: Record<string, AccessStringKey> = {
  openai: "accApiEndpointOpenai",
  anthropic: "accApiEndpointAnthropic",
  models: "accApiEndpointModels",
  mcp: "accApiEndpointMcp",
};

export function AccessPage() {
  const app = useApplication();
  const o = loadOnce<Overview>("polymind.access.get");
  const n = createNotice();
  const [newKey, setNewKey] = createSignal<string | null>(null);
  const [port, setPort] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const api = () => o.data()?.api;

  const setApi = async (patch: Record<string, unknown>) => {
    setBusy(true);
    try {
      const r = await call<{ api: Api }>("polymind.access.api.set", patch);
      const cur = o.data();
      if (cur) {
        o.set({ ...cur, api: r.api });
      }
      setPort("");
      n.say("success", ta("accApiSaved"));
    } catch (e) {
      n.fail(e);
      void o.reload(true);
    } finally {
      setBusy(false);
    }
  };

  const revealToken = async () => {
    try {
      // Started in the click itself: the macOS window refuses a clipboard write that only happens after the server answers.
      const ok = await copyPendingText(call<{ token: string }>("polymind.access.token.reveal").then((r) => r.token));
      n.say(ok ? "success" : "danger", ok ? ta("accTokenCopied") : ta("copyFailed"));
    } catch (e) {
      n.fail(e);
    }
  };

  // Plain flag, not the signal: two clicks in one tick must create one key.
  let creating = false;
  const createKey = async () => {
    if (creating) {
      return;
    }
    creating = true;
    setBusy(true);
    try {
      const r = await call<{ key: string; api: Api }>("polymind.access.api.keys.create");
      setNewKey(r.key);
      const cur = o.data();
      if (cur) {
        o.set({ ...cur, api: r.api });
      }
    } catch (e) {
      n.fail(e);
    } finally {
      creating = false;
      setBusy(false);
    }
  };

  const removeKey = async (id: string) => {
    try {
      const r = await call<{ api: Api }>("polymind.access.api.keys.remove", { id });
      const cur = o.data();
      if (cur) {
        o.set({ ...cur, api: r.api });
      }
      setNewKey(null);
      n.say("success", ta("accApiKeyRemoved"));
    } catch (e) {
      n.fail(e);
    }
  };

  const portValue = () => port() || String(api()?.port ?? "");
  const portOk = () => parsePort(portValue()) !== null;

  return (
    <PageShell
      name="access"
      top
      method="polymind.access.get"
      intro={ta("accIntro")}
      notice={n.notice()}
      onClearNotice={n.clear}
      error={o.error()}
      onRetry={() => void o.reload()}
      ready={o.data() !== null}
    >
      <Show when={o.data()}>
        {(d) => (
          <>
            <RemoteSection /> {/* POLYMIND: remote access (phone link, pairing, paired phones) */}
            <SettingsSection title={ta("accUiTitle")} description={ta("accUiDesc")}>
              <SettingsRow
                title={ta("accAddress")}
                description={ta("accAddressDesc")}
                control={<span class="pm-acc-mono">{d().ui.url ?? "-"}</span>}
              />
              <SettingsRow
                title={ta("accWindows")}
                description={ta("accWindowsDesc")}
                control={
                  <span class="pm-acc-actions">
                    <span>{ta("accWindowsValue", { n: d().ui.windows })}</span>
                    <Show when={advertised("polymind.access.get")}>
                      <button type="button" class="btn btn--sm" onClick={() => app.navigate("devices")}>
                        {ta("accOpenDevices")}
                      </button>
                    </Show>
                  </span>
                }
              />
              <SettingsRow
                title={ta("accToken")}
                description={ta("accTokenDesc")}
                control={
                  <span class="pm-acc-actions">
                    <span class="pm-acc-mono">{d().ui.tokenMasked}</span>
                    <ConfirmButton label={ta("accTokenReveal")} message={ta("accTokenConfirm")} confirmLabel={ta("copy")} onConfirm={revealToken} />
                  </span>
                }
              />
              <SettingsRow title={ta("accTokenRotate")} description={d().ui.tokenPersistent ? ta("accTokenRotateFixed") : ta("accTokenRotateEach")} />
              <SettingsRow
                title={ta("accOrigins")}
                description={ta("accOriginsDesc")}
                stacked
                control={
                  <div class="pm-acc-meta">
                    <For each={d().origins.builtin} keyed={(x) => x}>
                      {(origin) => <span class="pm-acc-chip pm-acc-mono">{origin()}</span>}
                    </For>
                    <Show when={d().origins.extra.length > 0}>
                      <span class="pm-acc-hint">{ta("accOriginsExtra", { list: d().origins.extra.join(", ") })}</span>
                    </Show>
                  </div>
                }
              />
            </SettingsSection>

            <SettingsSection title={ta("accApiTitle")} description={ta("accApiDesc")}>
              <Show when={api()?.available} fallback={<SettingsRow title={ta("accApiMissing")} />}>
                <SettingsToggleRow
                  title={ta("accApiEnable")}
                  description={ta("accApiEnableDesc", { host: api()?.host ?? "127.0.0.1", port: api()?.port ?? 4141 })}
                  checked={api()?.enabled === true}
                  disabled={busy()}
                  saving={busy()}
                  onChange={(on) => void setApi({ enabled: on })}
                  actions={
                    <Show when={api()?.enabled}>
                      <SettingsStatus
                        kind={api()?.running ? "ok" : api()?.error ? "danger" : "warn"}
                        label={api()?.running ? ta("accApiRunning") : api()?.error ? ta("accApiError") : ta("accApiStopped")}
                      />
                    </Show>
                  }
                />
                <Show when={api()?.error && api()?.enabled}>
                  <SettingsRow title={ta("accApiError")} description={<span class="pm-acc-meta pm-acc-meta--error">{api()?.error}</span>} />
                </Show>
                <SettingsRow
                  title={ta("accApiPort")}
                  description={`${ta("accApiPortDesc")} ${ta("accApiNoHostChange")}`}
                  control={
                    <form
                      class="pm-acc-actions"
                      onSubmit={(e) => {
                        // Enter in the field saves, like the button.
                        e.preventDefault();
                        const p = parsePort(portValue());
                        if (!busy() && p !== null && p !== api()?.port) {
                          void setApi({ port: p });
                        }
                      }}
                    >
                      <input
                        class="pm-acc-input pm-acc-input--short"
                        type="text"
                        inputmode="numeric"
                        aria-label={ta("accApiPort")}
                        aria-invalid={portOk() ? undefined : "true"}
                        value={portValue()}
                        onInput={(e) => setPort(e.currentTarget.value)}
                      />
                      <button type="submit" class="btn btn--sm" disabled={busy() || !portOk() || parsePort(portValue()) === api()?.port}>
                        {ta("accApiPortSave")}
                      </button>
                    </form>
                  }
                />
                <SettingsToggleRow
                  title={ta("accApiMcp")}
                  description={ta("accApiMcpDesc")}
                  checked={api()?.mcpServer === true}
                  disabled={busy()}
                  saving={busy()}
                  onChange={(on) => void setApi({ mcpServer: on })}
                />
                <Show when={api()?.enabled && api()?.running} fallback={<SettingsRow title={ta("accApiEndpoints")} description={ta("accApiOffNote")} />}>
                  <SettingsRow
                    title={ta("accApiEndpoints")}
                    description={`${ta("accApiUrl")}: ${api()?.url ?? ""} · ${ta("accApiServed", { n: api()?.requestsServed ?? 0 })}`}
                    stacked
                    control={
                      <div class="pm-acc-meta">
                        <For each={api()?.endpoints ?? []} keyed={(x) => x.id}>
                          {(e) => (
                            <span class="pm-acc-chip">
                              {ta(ENDPOINT_LABEL[e().id] ?? "accApiEndpoints")} · <span class="pm-acc-mono">{e().path}</span>
                            </span>
                          )}
                        </For>
                      </div>
                    }
                  />
                </Show>
              </Show>
            </SettingsSection>

            <Show when={api()?.available}>
              <SettingsSection
                title={ta("accApiKeys")}
                description={ta("accApiKeysDesc")}
                actions={
                  <button type="button" class="btn btn--sm primary" disabled={busy()} onClick={() => void createKey()}>
                    {ta("accApiKeyCreate")}
                  </button>
                }
              >
                <Show when={newKey()}>
                  {(k) => (
                    <div class="pm-acc-panel">
                      <p class="pm-acc-hint">{ta("accApiKeyShown")}</p>
                      <div class="pm-acc-key">
                        <span class="pm-acc-mono">{k()}</span>
                        <button
                          type="button"
                          class="btn btn--sm"
                          onClick={async () => {
                            const ok = await copyToClipboard(k());
                            n.say(ok ? "success" : "danger", ok ? ta("copied") : ta("copyFailed"));
                          }}
                        >
                          {ta("copy")}
                        </button>
                        <button type="button" class="btn btn--sm btn--ghost" onClick={() => setNewKey(null)}>
                          {ta("close")}
                        </button>
                      </div>
                    </div>
                  )}
                </Show>
                <Show when={(api()?.keys ?? []).length > 0} fallback={<SettingsRow title={ta("accApiKeysNone")} />}>
                  <For each={api()?.keys ?? []} keyed={(k) => k.id}>
                    {(k) => (
                      <SettingsRow
                        title={<span class="pm-acc-mono">{k().masked}</span>}
                        control={<ConfirmButton label={ta("accApiKeyRemove")} message={ta("accApiKeyRemoveConfirm")} danger onConfirm={() => removeKey(k().id)} />}
                      />
                    )}
                  </For>
                </Show>
              </SettingsSection>
            </Show>
          </>
        )}
      </Show>
    </PageShell>
  );
}
