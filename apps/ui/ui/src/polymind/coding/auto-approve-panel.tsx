// Cline-style auto-approve matrix, bound to the session (`polymind.autoApprove.*` with sessionKey) or to the global
// default. Read / edit / commands / browser / web / MCP / YOLO; YOLO needs an explicit confirmation (also enforced
// by the server). Safe defaults: reads inside the project only; everything else asks.
import { createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsRow, SettingsSection, SettingsSegmented } from "../../components/solid/settings-ui.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { CodingDialog } from "./dialog.tsx";
import { pt, type CodingKey } from "./i18n.ts";
import { errorText, type CodingGateway } from "./rpc.ts";

type AutoApprove = {
  readProject: boolean;
  readAll: boolean;
  editProject: boolean;
  editAll: boolean;
  executeSafe: boolean;
  executeAll: boolean;
  browser: boolean;
  network: boolean;
  mcp: boolean;
  notify: boolean;
  yolo: boolean;
};
type Setting = keyof AutoApprove;
type Payload = {
  scope: "session" | "global";
  global: AutoApprove;
  session: AutoApprove | null;
  effective: AutoApprove;
  safeDefaults: AutoApprove;
  sessionGrants?: Grant[];
};
type Grant = { key: string; tool: string; label: string };

type Row = { key: Setting; requires?: Setting; group: "read" | "edit" | "run" | "other" };

const ROWS: readonly Row[] = [
  { key: "readProject", group: "read" },
  { key: "readAll", requires: "readProject", group: "read" },
  { key: "editProject", group: "edit" },
  { key: "editAll", requires: "editProject", group: "edit" },
  { key: "executeSafe", group: "run" },
  { key: "executeAll", requires: "executeSafe", group: "run" },
  { key: "browser", group: "other" },
  { key: "network", group: "other" },
  { key: "mcp", group: "other" },
  { key: "notify", group: "other" },
];

const GROUPS = ["read", "edit", "run", "other"] as const;

function label(key: Setting): string {
  return pt(`approve.${key}` as CodingKey);
}
function hint(key: Setting): string {
  return pt(`approve.${key}.hint` as CodingKey);
}

export function AutoApprovePanel(props: {
  gateway: CodingGateway;
  /** Present: the panel can edit this chat's own settings as well as the global default. */
  sessionKey?: string;
}) {
  const [data, setData] = createSignal<Payload | null>(null);
  const [scope, setScope] = createSignal<"session" | "global">(props.sessionKey ? "session" : "global");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [confirmYolo, setConfirmYolo] = createSignal(false);

  const [loaded, setLoaded] = createSignal(false);
  // Only the newest read may land: a slow answer from before a save or a scope switch must not put old values back.
  let readSeq = 0;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  const load = async () => {
    const mine = ++readSeq;
    try {
      const next = await props.gateway.call<Payload>("polymind.autoApprove.get", props.sessionKey ? { sessionKey: props.sessionKey } : {});
      if (disposed || mine !== readSeq) {
        return;
      }
      setData(next);
      setError(null);
    } catch (e) {
      if (!disposed && mine === readSeq) {
        setError(pt("approve.loadFailed", { error: errorText(e) }));
      }
    } finally {
      if (!disposed && mine === readSeq) {
        setLoaded(true);
      }
    }
  };
  onSettled(() => {
    void load();
  });

  const grants = (): Grant[] => (props.sessionKey ? (data()?.sessionGrants ?? []) : []);
  async function revokeGrant(grant: Grant) {
    setBusy(true);
    try {
      await props.gateway.call("polymind.autoApprove.revokeGrant", { sessionKey: props.sessionKey, key: grant.key });
      await load();
    } catch (e) {
      setError(pt("approve.grants.revokeFailed", { error: errorText(e) }));
    } finally {
      setBusy(false);
    }
  }

  const values = (): AutoApprove | null => {
    const d = data();
    if (!d) {
      return null;
    }
    return scope() === "session" ? (d.session ?? d.global) : d.global;
  };
  const overrides = () => scope() === "session" && data()?.session != null;

  async function send(params: Record<string, unknown>) {
    setBusy(true);
    setError(null);
    try {
      await props.gateway.call<Payload>("polymind.autoApprove.set", {
        scope: scope(),
        ...(props.sessionKey ? { sessionKey: props.sessionKey } : {}),
        ...params,
      });
      // re-read: a session panel shows both scopes and the server answers for the one that changed
      await load();
    } catch (e) {
      setError(pt("approve.saveFailed", { error: errorText(e) }));
      await load();
    } finally {
      setBusy(false);
    }
  }

  const toggle = (key: Setting, checked: boolean) => {
    if (key === "yolo" && checked) {
      // the switch stays off until the warning below is confirmed
      setConfirmYolo(true);
      return false;
    }
    void send({ patch: { [key]: checked } });
    return undefined;
  };

  const disabled = (row: Row) => {
    const v = values();
    return busy() || !v || Boolean(v.yolo) || (row.requires !== undefined && !v[row.requires]);
  };

  return (
    <div class="polymind-approve" data-polymind-approve>
      <Show when={error()}>
        {(message) => (
          <InlineAlert
            tone="danger"
            action={
              data() ? undefined : (
                <button type="button" class="btn btn--sm" disabled={busy()} onClick={() => void load()}>
                  {pt("approve.retry")}
                </button>
              )
            }
          >
            {message()}
          </InlineAlert>
        )}
      </Show>
      <Show when={!loaded() && !data()}>
        <div class="polymind-empty" role="status">
          {pt("approve.loading")}
        </div>
      </Show>
      <Show when={props.sessionKey}>
        <div class="polymind-approve__scope">
          <span class="polymind-field__label">{pt("approve.scopeLabel")}</span>
          <SettingsSegmented
            value={scope()}
            ariaLabel={pt("approve.scopeLabel")}
            options={[
              { value: "session", label: pt("approve.scope.session") },
              { value: "global", label: pt("approve.scope.global") },
            ]}
            onChange={(value) => {
              setScope(value);
              setConfirmYolo(false);
              void load();
            }}
          />
        </div>
        <Show when={scope() === "session"}>
          <p class="polymind-approve__note">
            {overrides() ? pt("approve.sessionOverrides") : pt("approve.sessionInherits")}
          </p>
        </Show>
      </Show>
      <Show when={values()}>
        {(current) => (
          <>
            <For each={GROUPS}>
              {(group) => (
                <SettingsSection title={pt(`approve.group.${group}` as CodingKey)}>
                  <For each={ROWS.filter((r) => r.group === group)}>
                    {(row) => (
                      <SettingsRow
                        nested={row.requires !== undefined}
                        title={label(row.key)}
                        description={
                          <>
                            {hint(row.key)}
                            <Show when={row.requires && !current()[row.requires]}>
                              {" "}
                              <span class="polymind-approve__needs">{pt("approve.dependsOn", { name: label(row.requires as Setting) })}</span>
                            </Show>
                          </>
                        }
                        control={
                          <Switch
                            checked={current()[row.key]}
                            disabled={disabled(row)}
                            ariaLabel={label(row.key)}
                            onChange={(checked) => toggle(row.key, checked)}
                          />
                        }
                      />
                    )}
                  </For>
                </SettingsSection>
              )}
            </For>
            <Show when={grants().length > 0}>
              <SettingsSection title={pt("approve.grants.title")}>
                <p class="polymind-approve__note">{pt("approve.grants.hint")}</p>
                <For each={grants()}>
                  {(grant) => (
                    <SettingsRow
                      title={grant.label}
                      description={grant.tool}
                      control={
                        <button type="button" class="btn btn--sm" disabled={busy()} data-polymind-revoke={grant.key} onClick={() => void revokeGrant(grant)}>
                          {pt("approve.grants.revoke")}
                        </button>
                      }
                    />
                  )}
                </For>
              </SettingsSection>
            </Show>
            <Show when={current().network}>
              <InlineAlert tone="warning" compact>
                {pt("approve.networkNote")}
              </InlineAlert>
            </Show>
            <SettingsSection title="YOLO">
              <SettingsRow
                title={pt("approve.yolo")}
                description={pt("approve.yolo.hint")}
                control={<Switch checked={current().yolo} disabled={busy()} ariaLabel={pt("approve.yolo")} onChange={(checked) => toggle("yolo", checked)} />}
              />
            </SettingsSection>
            <Show when={confirmYolo()}>
              <div ref={(el: HTMLElement) => queueMicrotask(() => el.scrollIntoView({ block: "nearest", behavior: "smooth" }))}>
              <InlineAlert
                tone="danger"
                title={pt("approve.yolo")}
                action={
                  <>
                    <button type="button" class="btn btn--sm" onClick={() => setConfirmYolo(false)}>
                      {pt("approve.yolo.cancel")}
                    </button>
                    <button
                      type="button"
                      class="btn btn--sm danger"
                      data-polymind-yolo-confirm
                      onClick={() => {
                        setConfirmYolo(false);
                        void send({ patch: { yolo: true }, acknowledgeYolo: true });
                      }}
                    >
                      {pt("approve.yolo.confirm")}
                    </button>
                  </>
                }
              >
                {pt("approve.yolo.warning")}
              </InlineAlert>
              </div>
            </Show>
            <p class="polymind-approve__note">{pt("approve.dangerAlways")}</p>
            <div class="polymind-approve__actions">
              <Show
                when={props.sessionKey && scope() === "session"}
                fallback={
                  <button type="button" class="btn btn--sm" disabled={busy()} onClick={() => void send({ reset: true })}>
                    {pt("approve.resetGlobal")}
                  </button>
                }
              >
                <button type="button" class="btn btn--sm" disabled={busy() || !overrides()} onClick={() => void send({ reset: true })}>
                  {pt("approve.resetSession")}
                </button>
              </Show>
            </div>
          </>
        )}
      </Show>
    </div>
  );
}

/** Dialog opened from the composer. */
export function AutoApproveDialog(props: { gateway: CodingGateway; sessionKey: string; onClose: () => void }) {
  return (
    <CodingDialog title={pt("approve.title")} description={pt("approve.description")} onClose={props.onClose} width="600px">
      <AutoApprovePanel gateway={props.gateway} sessionKey={props.sessionKey} />
    </CodingDialog>
  );
}
