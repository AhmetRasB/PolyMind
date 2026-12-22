// POLYMIND: Systems. This computer and the Polymind server: versions, data folder and database sizes, MCP servers,
// CLI agents found on the machine, local model services and the updater, with a refresh button.
import { createSignal, For, onCleanup, onSettled, Show } from "solid-js";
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
import { getLocale } from "../../lib/reactive/i18n.ts";
import { formatBytes, type NumLang } from "../common/format.ts";
import { createLoader, loadWhenReady, useHubGateway } from "../common/rpc.ts";
import "../common/hub.css";
import { checkNow, startUpdateWatcher, updateBusy, updateCallError, updateState } from "../update/store.ts";
import { errorWords } from "../update/strings.ts";
import { archName, cpuText, diskText, gbText, mcpStateView, osName, updateLine, updateNeedsCard, uptimeParts } from "./logic.ts";
import { ts, tsn } from "./strings.ts";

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

const METHOD = "polymind.system.info";
/** Last answer of this app session (module level, so it survives leaving and reopening the page). */
let lastInfo: Info | null = null;

const lang = (): NumLang => (getLocale() === "tr" ? "tr" : "en");
const bytes = (n: number | null | undefined) => formatBytes(n, lang());

function ramText(totalMb: number | null, freeMb: number | null): string {
  const total = gbText(totalMb, lang());
  if (!total || !totalMb) {
    return ts("unknown");
  }
  const free = gbText(freeMb, lang());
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
  // system.info takes seconds (it asks every CLI for its version): show the last answer at once on a revisit, with its
  // "Updated ..." time, and refresh it in the background.
  const L = createLoader(() =>
    gw.call<Info>(METHOD, {}).then((info) => {
      lastInfo = info;
      return info;
    }),
  );
  if (lastInfo) {
    const cached = lastInfo;
    L.setData(() => cached);
  }
  loadWhenReady(() => advertised(METHOD) && connected(), L);
  const [copied, setCopied] = createSignal<"idle" | "copied" | "failed">("idle");
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;
  // "Updated 2 minutes ago" is computed from the clock: re-read it every 30 s so it does not stay at "just now".
  const [tick, setTick] = createSignal(0);
  const tickTimer = setInterval(() => setTick((n) => n + 1), 30_000);
  onCleanup(() => {
    clearTimeout(copiedTimer);
    clearInterval(tickTimer);
  });
  // The update check goes through the shared update store, so the corner popup, the Settings dot and the Updates card
  // see the same answer (and a failed check shows as failed instead of "latest version").
  onSettled(() => startUpdateWatcher(app));
  const updText = (): string | undefined => {
    const line = updateLine(updateState());
    if (line.kind === "text") {
      return ts(line.key, line.params);
    }
    if (line.kind === "error") {
      return `${ts(line.install ? "updInstallFailed" : "updCheckFailed")} ${errorWords(line.code)}`;
    }
    return undefined;
  };
  const updWorking = () => updateBusy() !== null || updateState()?.phase === "downloading" || updateState()?.phase === "restarting";
  async function copyPath(path: string) {
    const ok = await copyToClipboard(path);
    setCopied(ok ? "copied" : "failed");
    clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => setCopied("idle"), 1800);
  }
  const updatedText = (at: number) => {
    tick();
    return ts("updatedAt", { t: formatRelativeTimestamp(at) });
  };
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
            <Icon name="repeat" /> {L.loading() ? (L.data() ? ts("refreshing") : ts("loadingShort")) : ts("refresh")}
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
                    <p class="pm-hub-muted">{updatedText(d().ts)}</p>
                    <SettingsSection title={ts("pcTitle")} description={ts("pcDesc")}>
                      <SettingsRow title={ts("os")} control={<SettingsValue value={[osName(d().app.os), archName(d().app.arch, d().app.os)].filter(Boolean).join(" · ") || ts("unknown")} />} />
                      <Show when={d().hardware} fallback={<SettingsRow title={ts("hwUnavailable")} />}>
                        {(h) => (
                          <>
                            <SettingsRow
                              title={ts("cpu")}
                              control={<SettingsValue value={ts(cpuText(h().cpu, h().cores).key, cpuText(h().cpu, h().cores).params)} />}
                            />
                            <SettingsRow
                              title={ts("ram")}
                              control={<SettingsValue value={ramText(h().ramMb, h().ramFreeMb)} />}
                            />
                            <SettingsRow title={ts("gpu")} control={<SettingsValue value={gpuNames(h().gpus).length > 0 ? gpuNames(h().gpus).join(", ") : ts("noGpu")} />} />
                            <SettingsRow
                              title={ts("disk")}
                              control={<SettingsValue value={ts(diskText(h().diskFreeGb, h().diskTotalGb).key, diskText(h().diskFreeGb, h().diskTotalGb).params)} />}
                            />
                          </>
                        )}
                      </Show>
                    </SettingsSection>

                    <SettingsSection title={ts("appTitle")} description={ts("appDesc")}>
                      <SettingsRow title={ts("version")} control={<SettingsValue mono value={d().app.version || ts("unknown")} />} />
                      <SettingsRow title={ts("uptime")} control={<SettingsValue value={uptimeText(d().app.uptimeMs)} />} />
                      <SettingsRow title={ts("activeRuns")} control={<SettingsValue value={String(d().app.activeRuns)} />} />
                      <SettingsRow
                        title={ts("dataDir")}
                        description={d().data ? <span class="pm-hub-mono">{d().data?.path}</span> : ts("noDataDir")}
                        control={
                          <Show when={d().data}>
                            {(f) => (
                              <button class="btn btn--sm" type="button" onClick={() => void copyPath(f().path)}>
                                {copied() === "copied" ? ts("copied") : copied() === "failed" ? ts("copyFailed") : ts("copy")}
                              </button>
                            )}
                          </Show>
                        }
                      />
                      <Show when={d().data}>
                        {(f) => (
                          <>
                            <SettingsRow title={ts("dbSize")} control={<SettingsValue value={bytes(f().dbBytes)} />} />
                            <SettingsRow title={ts("libSize")} control={<SettingsValue value={bytes(f().knowledgeBytes)} />} />
                            <SettingsRow
                              title={ts("totalSize")}
                              control={<SettingsValue value={f().totalTruncated ? ts("totalTrunc", { size: bytes(f().totalBytes) }) : bytes(f().totalBytes)} />}
                            />
                          </>
                        )}
                      </Show>
                    </SettingsSection>

                    <SettingsSection title={ts("updTitle")} description={d().updater.supported ? ts("updSupported") : ts("updBrowser")}>
                      <Show when={d().updater.supported}>
                        <SettingsRow
                          title={ts("updStatus")}
                          description={updText()}
                          control={
                            <span class="pm-hub-actions">
                              <Show when={updateNeedsCard(updateState())}>
                                <button class="btn btn--sm primary" type="button" onClick={() => go("updates")}>
                                  {ts("updOpenAccounts")}
                                </button>
                              </Show>
                              <button class="btn btn--sm" type="button" disabled={updWorking()} onClick={() => void checkNow(false)}>
                                {updateBusy() === "check" ? ts("updChecking") : ts("updCheck")}
                              </button>
                            </span>
                          }
                        />
                        <Show when={updateCallError()}>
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
                      actions={<button class="btn btn--sm" type="button" onClick={() => go("mcp")}>{ts("mcpManage")}</button>}
                    >
                      <Show when={d().mcp.servers.length > 0} fallback={<SettingsEmpty message={ts("mcpEmpty")} />}>
                        <For each={d().mcp.servers}>
                          {(s) => (
                            <div class="pm-hub-item">
                              <span class="pm-hub-item__main">
                                <span class="pm-hub-item__title">{s.name}</span>
                                <span class="pm-hub-item__meta">
                                  <span>{tsn("toolsN", s.toolCount)}</span>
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
                                    <span>{tsn("modelsN", r.modelCount)}</span>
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
