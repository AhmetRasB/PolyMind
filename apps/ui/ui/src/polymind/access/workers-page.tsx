// POLYMIND: Background runs (route `cloud-workers`). Polymind has no remote machines; what exists locally is agent runs
// without a window (automations, channel replies, webhooks, local API) and council runs. List them, stop them.
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { toSanitizedMarkdownHtml } from "../../components/markdown.ts";
import { SanitizedHtml } from "../../components/solid/sanitized-html.tsx";
import { SettingsRow, SettingsSection, SettingsStatus } from "../../components/solid/settings-ui.tsx";
import { useApplication } from "../../lib/reactive/context.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { openChatSession } from "../common/open-session.ts";
import { formatDuration } from "./logic.ts";
import { advertised, call, createNotice, loadOnce } from "./rpc.ts";
import { ta, type AccessStringKey } from "./strings.ts";
import { ConfirmButton, PageShell, when } from "./ui.tsx";

type Running = {
  kind: "run" | "council";
  id: string;
  title: string | null;
  sessionId?: string | null;
  sessionKey?: string | null;
  depth?: number;
  startedAt: number | null;
  waitingApproval?: boolean | null;
  /** Set when the run was started by an automation; the title is then the automation's name. */
  automationId?: string | null;
};
type Recent = {
  kind: "automation" | "council";
  id: string;
  title: string | null;
  status: string | null;
  trigger?: string | null;
  startedAt: number | null;
  finishedAt: number | null;
  durationMs?: number | null;
  error?: string | null;
  summary?: string | null;
  sessionId?: string | null;
  sessionKey?: string | null;
  tokens?: number | null;
};
type Data = { running: Running[]; automations: { id: string; name: string; startedAt: number }[]; recent: Recent[] };

export function WorkersPage() {
  const app = useApplication();
  const o = loadOnce<Data>("polymind.workers.list");
  const n = createNotice();
  const [tick, setTick] = createSignal(0);

  // Light polling while the page is open: runs start and end without any event the page could wait for.
  createEffect(
    () => advertised("polymind.workers.list"),
    (ok) => {
      if (!ok) {
        return;
      }
      const t = setInterval(() => {
        setTick((x) => x + 1);
        void o.reload(true);
      }, 4000);
      onCleanup(() => clearInterval(t));
    },
  );

  const stop = async (r: Running) => {
    try {
      await call("polymind.workers.stop", { kind: r.kind, id: r.id });
      n.say("success", ta("wrkStopped"));
    } catch (e) {
      n.fail(e);
    }
    await o.reload(true);
  };

  /** A run an automation started is named as one, so it reads the same as its row in Automations. */
  const runningLabel = (r: Running): string => (r.kind === "council" ? ta("wrkCouncil") : r.automationId ? ta("wrkAutomation") : ta("wrkRun"));

  const statusLabel = (r: Recent): { kind: "ok" | "danger" | "muted"; label: string } => {
    const s = r.status ?? "";
    if (s === "ok" || s === "success" || s === "completed") {
      return { kind: "ok", label: r.kind === "council" ? ta("porStatus_completed") : ta("wrkOk") };
    }
    if (s === "cancelled") {
      return { kind: "muted", label: ta("porStatus_cancelled") };
    }
    if (s === "error" || s === "failed") {
      return { kind: "danger", label: r.kind === "council" ? ta("porStatus_failed") : ta("wrkError") };
    }
    return { kind: "muted", label: s };
  };

  return (
    <PageShell
      name="cloudWorkers"
      method="polymind.workers.list"
      intro={ta("wrkIntro")}
      notice={n.notice()}
      onClearNotice={n.clear}
      error={o.error()}
      onRetry={() => void o.reload()}
      ready={o.data() !== null}
      actions={
        <button type="button" class="btn btn--sm" disabled={o.loading()} onClick={() => void o.reload()}>
          {ta("refresh")}
        </button>
      }
    >
      <Show when={o.data()}>
        {(d) => (
          <>
            <SettingsSection title={ta("wrkRunning")} count={d().running.length + d().automations.length}>
              <Show when={d().running.length + d().automations.length > 0} fallback={<SettingsRow title={ta("wrkNone")} />}>
                <For each={d().running} keyed={(r) => `${r.kind}:${r.id}`}>
                  {(r) => (
                    <SettingsRow
                      title={
                        <span class="pm-acc-title">
                          {r().title || runningLabel(r())}
                          <SettingsStatus kind="running" label={runningLabel(r())} />
                        </span>
                      }
                      description={
                        <span class="pm-acc-meta">
                          <Show when={r().startedAt}>
                            <span>{(tick(), ta("wrkSince", { t: when(r().startedAt) }))}</span>
                          </Show>
                          <Show when={(r().depth ?? 0) > 0}>
                            <span>{ta("wrkDepth", { n: r().depth ?? 0 })}</span>
                          </Show>
                          <Show when={r().waitingApproval}>
                            <span class="pm-acc-meta--warn">{ta("wrkWaiting")}</span>
                          </Show>
                        </span>
                      }
                      control={
                        <span class="pm-acc-actions">
                          <Show when={r().kind === "council"}>
                            <button type="button" class="btn btn--sm btn--ghost" onClick={() => app.navigate("council")}>
                              {ta("wrkOpenCouncil")}
                            </button>
                          </Show>
                          <Show when={r().kind === "run" && r().automationId}>
                            <button type="button" class="btn btn--sm btn--ghost" onClick={() => app.navigate("cron")}>
                              {ta("wrkOpenAutomations")}
                            </button>
                          </Show>
                          <Show when={r().kind === "run" && r().sessionKey}>
                            {(key) => (
                              <button type="button" class="btn btn--sm btn--ghost" onClick={() => openChatSession(app, key())}>
                                {ta("wrkOpenSession")}
                              </button>
                            )}
                          </Show>
                          <ConfirmButton label={ta("wrkStop")} message={ta("wrkStopConfirm")} danger confirmLabel={ta("wrkStop")} onConfirm={() => stop(r())} />
                        </span>
                      }
                    />
                  )}
                </For>
                <For each={d().automations} keyed={(a) => a.id}>
                  {(a) => (
                    <SettingsRow
                      title={
                        <span class="pm-acc-title">
                          {a().name}
                          <SettingsStatus kind="running" label={ta("wrkAutomation")} />
                        </span>
                      }
                      description={<span>{ta("wrkSince", { t: when(a().startedAt) })}</span>}
                      control={
                        <button type="button" class="btn btn--sm btn--ghost" onClick={() => app.navigate("cron")}>
                          {ta("wrkOpenAutomations")}
                        </button>
                      }
                    />
                  )}
                </For>
              </Show>
            </SettingsSection>

            <SettingsSection title={ta("wrkRecent")} description={ta("wrkRecentDesc")}>
              <Show when={d().recent.length > 0} fallback={<SettingsRow title={ta("wrkNoRecent")} />}>
                <For each={d().recent} keyed={(r) => `${r.kind}:${r.id}`}>
                  {(r) => (
                    <SettingsRow
                      title={
                        <span class="pm-acc-title">
                          {r().title || (r().kind === "council" ? ta("wrkCouncil") : ta("wrkAutomation"))}
                          <SettingsStatus kind={statusLabel(r()).kind} label={statusLabel(r()).label} />
                        </span>
                      }
                      description={
                        <>
                          <span class="pm-acc-meta">
                            <span>{r().kind === "council" ? ta("wrkCouncil") : ta("wrkAutomation")}</span>
                            <Show when={r().trigger}>
                              {(t) => <span>{["schedule", "manual", "webhook"].includes(t()) ? ta(`wrkTrigger_${t()}` as AccessStringKey) : t()}</span>}
                            </Show>
                            <Show when={r().finishedAt}>
                              <span>{when(r().finishedAt)}</span>
                            </Show>
                            <Show when={r().durationMs}>
                              <span>{ta("wrkDuration", { d: formatDuration(r().durationMs ?? 0, getLocale() === "tr" ? "tr" : "en") })}</span>
                            </Show>
                            <Show when={r().tokens}>
                              <span>{ta("wrkTokens", { n: r().tokens ?? 0 })}</span>
                            </Show>
                          </span>
                          <Show when={r().error}>
                            <span class="pm-acc-meta pm-acc-meta--error">{r().error}</span>
                          </Show>
                          <Show when={!r().error && r().summary}>
                            {(s) => (
                              <SanitizedHtml
                                class="pm-acc-summary sidebar-markdown"
                                html={toSanitizedMarkdownHtml(s(), { codeBlockChrome: "none" })}
                              />
                            )}
                          </Show>
                        </>
                      }
                      control={
                        <Show when={r().kind === "automation" && r().sessionKey}>
                          {(key) => (
                            <button type="button" class="btn btn--sm btn--ghost" onClick={() => openChatSession(app, key())}>
                              {ta("wrkOpenSession")}
                            </button>
                          )}
                        </Show>
                      }
                    />
                  )}
                </For>
              </Show>
            </SettingsSection>

            <SettingsSection title={ta("wrkRemote")}>
              <SettingsRow title={ta("wrkRemoteDesc")} />
            </SettingsSection>
          </>
        )}
      </Show>
    </PageShell>
  );
}
