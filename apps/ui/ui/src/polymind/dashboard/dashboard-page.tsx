// POLYMIND: Dashboard. An overview built from real data: recent sessions, runs in progress, provider and key health,
// today's token totals (never costs), council and studio activity, and quick actions.
import { For, onCleanup, Show } from "solid-js";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { Icon, type IconName } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import {
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPage,
  SettingsSection,
  SettingsStatus,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { formatCount as formatCountIn, localDayStart } from "../common/format.ts";
import { openChatSession } from "../common/open-session.ts";
import { createLoader, loadWhenReady, useHubGateway } from "../common/rpc.ts";
import "../common/hub.css";
import "./dashboard.css";
import {
  councilStatusKind,
  councilWhen,
  createRefreshThrottle,
  healthView,
  jobStatusKind,
  needsSetupNudge,
  jobTitle,
  kindKey,
  msUntilNextLocalDay,
  statusKey,
} from "./logic.ts";
import { td, tdn, type DashKey } from "./strings.ts";

type Health = "unknown" | "ok" | "no_key" | "auth_error" | "rate_limited" | "down" | "not_installed";

type Overview = {
  ts: number;
  sessions: { total: number; recent: SessionRow[] };
  running: { runId: string; sessionKey: string | null; title: string | null }[];
  providers: { enabled: number; healthy: number; attention: number; keys: number; freeModels: number; rows: ProviderRow[] };
  today: { requests: number; errors: number; inputTokens: number; outputTokens: number };
  council: { id: string; title: string; status: string; project: string; timestamp: string; rounds: number }[];
  studio: { id: string; kind: string; status: string; prompt: string; model: string; createdAt: number; assets: number }[];
};
type SessionRow = { key: string; title: string; updatedAt: number; provider: string; model: string; totalTokens: number; running: boolean };
type ProviderRow = {
  id: string;
  name: string;
  tier: string;
  health: Health;
  enabled: boolean;
  keyCount: number;
  requestsToday: number;
  tokensToday: number;
  lastError: string | null;
};

const METHOD = "polymind.dashboard.overview";
const REFRESH_EVENTS = ["sessions.changed", "chat", "polymind.accounts.changed", "polymind.council.event", "polymind.media.job"];

const QUICK: { route: string; icon: IconName; label: DashKey }[] = [
  { route: "new-session", icon: "messageSquarePlus", label: "qNewChat" },
  { route: "council", icon: "users", label: "qCouncil" },
  { route: "studio", icon: "wandSparkles", label: "qStudio" },
  { route: "accounts", icon: "keyRound", label: "qAccounts" },
  { route: "local-models", icon: "server", label: "qLocal" },
  { route: "templates", icon: "fileText", label: "qTemplates" },
  { route: "worktrees", icon: "folder", label: "qWorktrees" },
  { route: "systems", icon: "monitor", label: "qSystems" },
];

const formatCount = (n: number | null | undefined) => formatCountIn(n, getLocale() === "tr" ? "tr" : "en");

function statusLabel(status: string): string {
  const key = statusKey(status);
  return key ? td(key) : status;
}

function kindLabel(kind: string): string {
  const key = kindKey(kind);
  return key ? td(key) : kind;
}

export function DashboardPage() {
  const { app, gw, advertised } = useHubGateway();
  const connected = () => app.gateway.snapshot.phase === "connected";
  const L = createLoader(() => gw.call<Overview>(METHOD, { sinceMs: localDayStart() }));
  loadWhenReady(() => advertised(METHOD) && connected(), L);
  // Events come in bursts (a chat streams one event per token): refresh at most every few seconds, and still while a long
  // answer streams, so "Running now" shows runs that are in progress.
  const throttle = createRefreshThrottle(() => void L.load(true));
  const offEvents = gw.onEvent((event) => {
    if (REFRESH_EVENTS.includes(event)) {
      throttle.poke();
    }
  });
  // "Today" starts at local midnight: reload then, so a page left open overnight does not keep showing yesterday.
  let dayTimer: ReturnType<typeof setTimeout> | undefined;
  const scheduleDayRollover = () => {
    clearTimeout(dayTimer);
    dayTimer = setTimeout(() => {
      void L.load(true);
      scheduleDayRollover();
    }, msUntilNextLocalDay() + 1_000);
  };
  scheduleDayRollover();
  onCleanup(() => {
    throttle.dispose();
    offEvents();
    clearTimeout(dayTimer);
  });
  const go = (route: string) => app.navigate(route as Parameters<typeof app.navigate>[0]);
  const open = (key: string) => openChatSession(app, key);
  return (
    <div class="pm-dash-page">
      <HubPageHeader
        active="dashboards"
        wide
        title={td("title")}
        subtitle={td("subtitle")}
        actions={
          <button class="btn btn--sm" type="button" disabled={L.loading()} onClick={() => void L.load()}>
            <Icon name="repeat" /> {L.loading() ? (L.data() ? td("refreshing") : td("loading")) : td("refresh")}
          </button>
        }
      />
      <SettingsWorkspace>
        <SettingsPage wide>
          <div class="pm-hub">
            <Show when={advertised(METHOD)} fallback={<SettingsEmpty message={td("unavailable")} />}>
              <Show when={L.error()}>
                {(e) => (
                  <InlineAlert tone="danger" role="alert" action={<button class="btn btn--sm" type="button" onClick={() => void L.load()}>{td("retry")}</button>}>
                    {td("loadFailed", { e: e() })}
                  </InlineAlert>
                )}
              </Show>
              <Show when={L.data()} fallback={<Show when={!L.error()}><SettingsLoadingSkeleton label={td("loading")} rows={4} /></Show>}>
                {(d) => (
                  <>
                    <Show when={needsSetupNudge(d().providers)}>
                      <InlineAlert tone="info" title={td("noModelsTitle")} action={<button class="btn btn--sm primary" type="button" onClick={() => go("setup")}>{td("setupGuide")}</button>}>
                        {td("noModelsText")}
                      </InlineAlert>
                    </Show>
                    <div class="pm-hub-grid">
                      <div class="pm-hub-tile">
                        <span class="pm-hub-tile__label">{td("tileModels")}</span>
                        <span class="pm-hub-tile__value">{formatCount(d().providers.freeModels)}</span>
                        <span class="pm-hub-tile__hint">{tdn("tileModelsHint", d().providers.keys)}</span>
                      </div>
                      <div class="pm-hub-tile">
                        <span class="pm-hub-tile__label">{td("tileProviders")}</span>
                        <span class="pm-hub-tile__value">{d().providers.healthy}</span>
                        <span class="pm-hub-tile__hint">
                          {d().providers.attention > 0 ? tdn("tileProvidersAttention", d().providers.attention) : td("tileProvidersHint", { n: d().providers.enabled })}
                        </span>
                      </div>
                      <div class="pm-hub-tile">
                        <span class="pm-hub-tile__label">{td("tileRequests")}</span>
                        <span class="pm-hub-tile__value">{formatCount(d().today.requests)}</span>
                        <span class="pm-hub-tile__hint">{td("tileErrors", { n: d().today.errors })}</span>
                      </div>
                      <div class="pm-hub-tile">
                        <span class="pm-hub-tile__label">{td("tileTokens")}</span>
                        <span class="pm-hub-tile__value">{formatCount(d().today.inputTokens + d().today.outputTokens)}</span>
                        <span class="pm-hub-tile__hint">{td("tileTokensHint", { in: formatCount(d().today.inputTokens), out: formatCount(d().today.outputTokens) })}</span>
                      </div>
                      <div class="pm-hub-tile">
                        <span class="pm-hub-tile__label">{td("tileRunning")}</span>
                        <span class="pm-hub-tile__value">{d().running.length}</span>
                        <span class="pm-hub-tile__hint">{d().sessions.total === 1 ? td("tileSessionOne") : td("tileSessions", { n: d().sessions.total })}</span>
                      </div>
                    </div>

                    <SettingsSection title={td("quickTitle")}>
                      <div class="pm-hub-item">
                        <div class="pm-hub-actions">
                          <For each={QUICK}>
                            {(q) => (
                              <button class="btn btn--sm" type="button" onClick={() => go(q.route)}>
                                <Icon name={q.icon} /> {td(q.label)}
                              </button>
                            )}
                          </For>
                        </div>
                      </div>
                    </SettingsSection>

                    <div class="pm-hub-grid pm-hub-grid--wide">
                      <SettingsSection title={td("runningTitle")} description={td("runningDesc")}>
                        <Show when={d().running.length > 0} fallback={<SettingsEmpty message={td("runningEmpty")} />}>
                          <For each={d().running}>
                            {(r) => (
                              <button class="pm-hub-item" type="button" disabled={!r.sessionKey} onClick={() => r.sessionKey && open(r.sessionKey)}>
                                <span class="pm-hub-item__main">
                                  <span class="pm-hub-item__title" title={r.title || undefined}>{r.title || td("untitled")}</span>
                                </span>
                                <span class="pm-hub-item__side">
                                  <SettingsStatus kind="running" label={td("runningBadge")} />
                                </span>
                              </button>
                            )}
                          </For>
                        </Show>
                      </SettingsSection>

                      <SettingsSection title={td("recentTitle")} description={td("recentDesc")}>
                        <Show when={d().sessions.recent.length > 0} fallback={<SettingsEmpty message={td("recentEmpty")} />}>
                          <For each={d().sessions.recent}>
                            {(s) => (
                              <button class="pm-hub-item" type="button" onClick={() => open(s.key)}>
                                <span class="pm-hub-item__main">
                                  <span class="pm-hub-item__title" title={s.title || undefined}>{s.title || td("untitled")}</span>
                                  <span class="pm-hub-item__meta">
                                    <span>{formatRelativeTimestamp(s.updatedAt)}</span>
                                    <span class="pm-hub-mono">{s.provider}/{s.model}</span>
                                    <Show when={s.totalTokens > 0}>
                                      <span>{tdn("tokensN", s.totalTokens, { n: formatCount(s.totalTokens) })}</span>
                                    </Show>
                                  </span>
                                </span>
                                <Show when={s.running}>
                                  <span class="pm-hub-item__side">
                                    <SettingsStatus kind="running" label={td("runningBadge")} />
                                  </span>
                                </Show>
                              </button>
                            )}
                          </For>
                        </Show>
                      </SettingsSection>
                    </div>

                    <SettingsSection
                      title={td("provTitle")}
                      description={td("provDesc")}
                      actions={<button class="btn btn--sm" type="button" onClick={() => go("accounts")}>{td("provManage")}</button>}
                    >
                      <Show when={d().providers.rows.length > 0} fallback={<SettingsEmpty message={td("provEmpty")} />}>
                        <For each={d().providers.rows}>
                          {(p) => (
                            <div class="pm-hub-item">
                              <span class="pm-hub-item__main">
                                <span class="pm-hub-item__title">{p.name}</span>
                                <span class="pm-hub-item__meta">
                                  <span>{p.keyCount === 1 ? td("keyOne") : td("keysN", { n: p.keyCount })}</span>
                                  <Show when={p.requestsToday > 0}>
                                    <span>{tdn("reqToday", p.requestsToday, { n: formatCount(p.requestsToday) })}</span>
                                  </Show>
                                  <Show when={p.lastError && p.health !== "ok"}>
                                    <span>{p.lastError}</span>
                                  </Show>
                                </span>
                              </span>
                              <span class="pm-hub-item__side">
                                <Show when={p.enabled} fallback={<SettingsStatus kind="muted" label={td("disabled")} />}>
                                  <SettingsStatus kind={healthView(p.health).kind} label={td(healthView(p.health).label)} />
                                </Show>
                              </span>
                            </div>
                          )}
                        </For>
                      </Show>
                    </SettingsSection>

                    <div class="pm-hub-grid pm-hub-grid--wide">
                      <SettingsSection
                        title={td("councilTitle")}
                        description={td("councilDesc")}
                        actions={<button class="btn btn--sm" type="button" onClick={() => go("council")}>{td("open")}</button>}
                      >
                        <Show when={d().council.length > 0} fallback={<SettingsEmpty message={td("councilEmpty")} />}>
                          <For each={d().council}>
                            {(c) => (
                              <button class="pm-hub-item" type="button" onClick={() => go("council")}>
                                <span class="pm-hub-item__main">
                                  <span class="pm-hub-item__title">{c.title || c.project}</span>
                                  <span class="pm-hub-item__meta">
                                    <span>{c.project}</span>
                                    <Show when={councilWhen(c.timestamp)}>
                                      <span>{councilWhen(c.timestamp)}</span>
                                    </Show>
                                    <Show when={c.rounds > 0}>
                                      <span>{tdn("roundsN", c.rounds)}</span>
                                    </Show>
                                  </span>
                                </span>
                                <Show when={c.status}>
                                  <span class="pm-hub-item__side">
                                    <SettingsStatus kind={councilStatusKind(c.status)} label={statusLabel(c.status)} />
                                  </span>
                                </Show>
                              </button>
                            )}
                          </For>
                        </Show>
                      </SettingsSection>

                      <SettingsSection
                        title={td("studioTitle")}
                        description={td("studioDesc")}
                        actions={<button class="btn btn--sm" type="button" onClick={() => go("studio")}>{td("open")}</button>}
                      >
                        <Show when={d().studio.length > 0} fallback={<SettingsEmpty message={td("studioEmpty")} />}>
                          <For each={d().studio}>
                            {(j) => (
                              <button class="pm-hub-item" type="button" onClick={() => go("studio")}>
                                <span class="pm-hub-item__main">
                                  <span class="pm-hub-item__title" title={j.prompt || undefined}>{jobTitle(j.kind, j.prompt) ?? kindLabel(j.kind)}</span>
                                  <span class="pm-hub-item__meta">
                                    <span>{kindLabel(j.kind)}</span>
                                    <span class="pm-hub-mono">{j.model}</span>
                                    <span>{formatRelativeTimestamp(j.createdAt)}</span>
                                  </span>
                                </span>
                                <span class="pm-hub-item__side">
                                  <SettingsStatus kind={jobStatusKind(j.status)} label={statusLabel(j.status)} />
                                </span>
                              </button>
                            )}
                          </For>
                        </Show>
                      </SettingsSection>
                    </div>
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
