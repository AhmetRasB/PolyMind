// POLYMIND: Systems. This computer and the Polymind server: versions, data folder and database sizes, MCP servers,
// CLI agents found on the machine, local model services and the updater, with a refresh button.
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import {
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPage,
  SettingsRow,
  SettingsSection,
  SettingsStatus,
  SettingsValue,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { copyToClipboard } from "../../lib/clipboard.ts";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { formatBytes } from "../common/format.ts";
import { createLoader, errText, useHubGateway } from "../common/rpc.ts";
import "../common/hub.css";
import { gbText, mcpStateView, uptimeParts } from "./logic.ts";
import { ts } from "./strings.ts";

type Info = {
  ts: number;
  app: { name: string; version: string; os: string; arch: string; uptimeMs: number; activeRuns: number };
  data: null | { path: string; exists: boolean; dbBytes: number; knowledgeBytes: number; totalBytes: number; totalTruncated: boolean };
  hardware: null | { cpu: string | null; cores: number | null; ramMb: number | null; ramFreeMb: number | null; gpus: string[]; diskFreeGb: number | null; diskTotalGb: number | null };
  mcp: { servers: { name: string; enabled: boolean; state: string; toolCount: number; error: string | null }[] };
  clis: { provider: string; displayName: string; command: string; installed: boolean; loggedIn: boolean | null; version: string | null }[];
  local: { runtimes: { id: string; name: string; installed: boolean; running: boolean; version: string | null; modelCount: number; baseUrl: string }[]; error?: string };
  updater: { supported: boolean };
};

type UpdateCheck = { unsupported?: boolean; current?: string; available?: boolean; version?: string | null };

const METHOD = "polymind.system.info";
const OS_NAME: Record<string, string> = { macos: "macOS", windows: "Windows", linux: "Linux" };

function ramText(totalMb: number | null, freeMb: number | null): string {
  const total = gbText(totalMb);
  if (!total || !totalMb) {
    return ts("unknown");
  }
  const free = gbText(freeMb);
  return free ? ts("ramValue", { total, free }) : ts("ramValueTotal", { total });
}

function gpuNames(gpus: unknown): string[] {
  return Array.isArray(gpus) ? gpus.filter((g): g is string => typeof g === "string" && g.trim() !== "") : [];
}

function uptimeText(ms: number): string {
  const u = uptimeParts(ms);
  return ts(u.key, u.params);
}

export function SystemsPage() {
  const { app, gw, advertised } = useHubGateway();
  const connected = () => app.gateway.snapshot.phase === "connected";
  const L = createLoader(() => gw.call<Info>(METHOD, {}));
  createEffect(
    () => advertised(METHOD) && connected(),
    (ok) => {
      if (ok) {
        void L.load();
      }
    },
  );
  const [copied, setCopied] = createSignal(false);
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(copiedTimer));
  const [upd, setUpd] = createSignal<{ busy: boolean; result: UpdateCheck | null; error: string | null }>({ busy: false, result: null, error: null });
  async function checkUpdates() {
    setUpd({ busy: true, result: null, error: null });
    try {
      setUpd({ busy: false, result: await gw.call<UpdateCheck>("polymind.update.check", {}), error: null });
    } catch (e) {
      setUpd({ busy: false, result: null, error: errText(e) });
    }
  }
  async function copyPath(path: string) {
    if (await copyToClipboard(path)) {
      setCopied(true);
      clearTimeout(copiedTimer);
      copiedTimer = setTimeout(() => setCopied(false), 1800);
    }
  }
  const go = (route: string) => app.navigate(route as Parameters<typeof app.navigate>[0]);
  return (
    <div class="pm-sys-page">
      <HubPageHeader
        active="systems"
        wide
        title={ts("title")}
        subtitle={ts("subtitle")}
        actions={
          <button class="btn btn--sm" type="button" disabled={L.loading()} onClick={() => void L.load()}>
            <Icon name="repeat" /> {L.loading() ? ts("refreshing") : ts("refresh")}
          </button>
        }
      />
      <SettingsWorkspace>
        <SettingsPage wide>
          <div class="pm-hub">
            <Show when={advertised(METHOD)} fallback={<SettingsEmpty message={ts("unavailable")} />}>
              <Show when={L.error()}>
                {(e) => (
                  <InlineAlert tone="danger" role="alert" action={<button class="btn btn--sm" type="button" onClick={() => void L.load()}>{ts("retry")}</button>}>
                    {ts("loadFailed", { e: e() })}
                  </InlineAlert>
                )}
              </Show>
              <Show when={L.data()} fallback={<Show when={!L.error()}><SettingsLoadingSkeleton label={ts("loading")} rows={5} /></Show>}>
                {(d) => (
                  <>
                    <p class="pm-hub-muted">{ts("updatedAt", { t: formatRelativeTimestamp(d().ts) })}</p>
                    <SettingsSection title={ts("pcTitle")} description={ts("pcDesc")}>
                      <SettingsRow title={ts("os")} control={<SettingsValue value={`${OS_NAME[d().app.os] ?? d().app.os} · ${d().app.arch}`} />} />
                      <Show when={d().hardware}>
                        {(h) => (
                          <>
                            <SettingsRow
                              title={ts("cpu")}
                              control={<SettingsValue value={h().cpu ? ts("cpuValue", { name: h().cpu ?? "", n: h().cores ?? 0 }) : ts("unknown")} />}
                            />
                            <SettingsRow
                              title={ts("ram")}
                              control={<SettingsValue value={ramText(h().ramMb, h().ramFreeMb)} />}
                            />
                            <SettingsRow title={ts("gpu")} control={<SettingsValue value={gpuNames(h().gpus).length > 0 ? gpuNames(h().gpus).join(", ") : ts("noGpu")} />} />
                            <SettingsRow
                              title={ts("disk")}
                              control={<SettingsValue value={h().diskTotalGb ? ts("diskValue", { free: Math.round(h().diskFreeGb ?? 0), total: Math.round(h().diskTotalGb ?? 0) }) : ts("unknown")} />}
                            />
                          </>
                        )}
                      </Show>
                    </SettingsSection>

                    <SettingsSection title={ts("appTitle")} description={ts("appDesc")}>
                      <SettingsRow title={ts("version")} control={<SettingsValue mono value={d().app.version} />} />
                      <SettingsRow title={ts("uptime")} control={<SettingsValue value={uptimeText(d().app.uptimeMs)} />} />
                      <SettingsRow title={ts("activeRuns")} control={<SettingsValue value={String(d().app.activeRuns)} />} />
                      <SettingsRow
                        title={ts("dataDir")}
                        description={d().data ? <span class="pm-hub-mono">{d().data?.path}</span> : ts("noDataDir")}
                        control={
                          <Show when={d().data}>
                            {(f) => (
                              <button class="btn btn--sm" type="button" onClick={() => void copyPath(f().path)}>
                                {copied() ? ts("copied") : ts("copy")}
                              </button>
                            )}
                          </Show>
                        }
                      />
                      <Show when={d().data}>
                        {(f) => (
                          <>
                            <SettingsRow title={ts("dbSize")} control={<SettingsValue value={formatBytes(f().dbBytes)} />} />
                            <SettingsRow title={ts("libSize")} control={<SettingsValue value={formatBytes(f().knowledgeBytes)} />} />
                            <SettingsRow
                              title={ts("totalSize")}
                              control={<SettingsValue value={f().totalTruncated ? ts("totalTrunc", { size: formatBytes(f().totalBytes) }) : formatBytes(f().totalBytes)} />}
                            />
                          </>
                        )}
                      </Show>
                    </SettingsSection>

                    <SettingsSection title={ts("updTitle")} description={d().updater.supported ? ts("updSupported") : ts("updBrowser")}>
                      <Show when={d().updater.supported}>
                        <SettingsRow
                          title={ts("updCheck")}
                          description={
                            <Show when={upd().result}>
                              {(r) => (
                                <Show when={!r().unsupported} fallback={ts("updBrowser")}>
                                  <Show when={r().available} fallback={ts("updUpToDate", { v: r().current ?? d().app.version })}>
                                    {r().version ? ts("updAvailable", { v: r().version ?? "" }) : ts("updAvailableNoVersion")}
                                  </Show>
                                </Show>
                              )}
                            </Show>
                          }
                          control={
                            <span class="pm-hub-actions">
                              <Show when={upd().result?.available}>
                                <button class="btn btn--sm primary" type="button" onClick={() => go("accounts")}>
                                  {ts("updOpenAccounts")}
                                </button>
                              </Show>
                              <button class="btn btn--sm" type="button" disabled={upd().busy} onClick={() => void checkUpdates()}>
                                {upd().busy ? ts("updChecking") : ts("updCheck")}
                              </button>
                            </span>
                          }
                        />
                        <Show when={upd().error}>
                          {(e) => <SettingsRow role="alert" title={ts("updFailed", { e: e() })} />}
                        </Show>
                      </Show>
                    </SettingsSection>

                    <SettingsSection
                      title={ts("mcpTitle")}
                      description={`${ts("mcpDesc")} ${
                        d().mcp.servers.some((s) => s.enabled)
                          ? ts("mcpSummary", { r: d().mcp.servers.filter((s) => s.state === "running").length, e: d().mcp.servers.filter((s) => s.enabled).length })
                          : ""
                      }`.trim()}
                      actions={<button class="btn btn--sm" type="button" onClick={() => go("studio")}>{ts("mcpManage")}</button>}
                    >
                      <Show when={d().mcp.servers.length > 0} fallback={<SettingsEmpty message={ts("mcpEmpty")} />}>
                        <For each={d().mcp.servers}>
                          {(s) => (
                            <div class="pm-hub-item">
                              <span class="pm-hub-item__main">
                                <span class="pm-hub-item__title">{s.name}</span>
                                <span class="pm-hub-item__meta">
                                  <span>{ts("toolsN", { n: s.toolCount })}</span>
                                  <Show when={s.error}>
                                    <span>{s.error}</span>
                                  </Show>
                                </span>
                              </span>
                              <span class="pm-hub-item__side">
                                <SettingsStatus kind={mcpStateView(s.state).kind} label={ts(mcpStateView(s.state).label)} />
                              </span>
                            </div>
                          )}
                        </For>
                      </Show>
                    </SettingsSection>

                    <SettingsSection
                      title={ts("cliTitle")}
                      description={ts("cliDesc")}
                      actions={<button class="btn btn--sm" type="button" onClick={() => go("accounts")}>{ts("cliManage")}</button>}
                    >
                      <Show when={d().clis.length > 0} fallback={<SettingsEmpty message={ts("cliEmpty")} />}>
                        <For each={d().clis}>
                          {(c) => (
                            <div class="pm-hub-item">
                              <span class="pm-hub-item__main">
                                <span class="pm-hub-item__title">{c.displayName}</span>
                                <span class="pm-hub-item__meta">
                                  <span class="pm-hub-mono">{c.command}</span>
                                  <Show when={c.version}>
                                    <span>{ts("versionN", { v: c.version ?? "" })}</span>
                                  </Show>
                                </span>
                              </span>
                              <span class="pm-hub-item__side">
                                <Show when={c.installed && c.loggedIn != null}>
                                  <SettingsStatus kind={c.loggedIn ? "ok" : "warn"} label={c.loggedIn ? ts("cliSignedIn") : ts("cliSignedOut")} />
                                </Show>
                                <SettingsStatus kind={c.installed ? "ok" : "muted"} label={c.installed ? ts("cliInstalled") : ts("cliMissing")} />
                              </span>
                            </div>
                          )}
                        </For>
                      </Show>
                    </SettingsSection>

                    <SettingsSection
                      title={ts("localTitle")}
                      description={ts("localDesc")}
                      actions={<button class="btn btn--sm" type="button" onClick={() => go("local-models")}>{ts("localManage")}</button>}
                    >
                      <Show when={d().local.runtimes.length > 0} fallback={<SettingsEmpty message={d().local.error === "timeout" ? ts("localTimeout") : ts("localEmpty")} />}>
                        <For each={d().local.runtimes}>
                          {(r) => (
                            <div class="pm-hub-item">
                              <span class="pm-hub-item__main">
                                <span class="pm-hub-item__title">{r.name}</span>
                                <span class="pm-hub-item__meta">
                                  <Show when={r.version}>
                                    <span>{ts("versionN", { v: r.version ?? "" })}</span>
                                  </Show>
                                  <Show when={r.running}>
                                    <span>{ts("modelsN", { n: r.modelCount })}</span>
                                  </Show>
                                  <span class="pm-hub-mono">{r.baseUrl}</span>
                                </span>
                              </span>
                              <span class="pm-hub-item__side">
                                <SettingsStatus
                                  kind={r.running ? "ok" : r.installed ? "warn" : "muted"}
                                  label={r.running ? ts("localRunning") : r.installed ? ts("localStopped") : ts("localMissing")}
                                />
                              </span>
                            </div>
                          )}
                        </For>
                      </Show>
                    </SettingsSection>
                  </>
                )}
              </Show>
            </Show>
          </div>
        </SettingsPage>
      </SettingsWorkspace>
    </div>
  );
}
