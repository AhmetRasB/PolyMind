// POLYMIND: Workboard. Scheduled agent work as four columns (scheduled, running, done, failed), built by the server
// from the automations and their run history (`polymind.automation.board`). No separate data: a card is an automation
// or one of its runs.
import { i18n } from "../../i18n/index.ts";
import { createEffect, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { toSanitizedMarkdownHtml } from "../../components/markdown.ts";
import { SanitizedHtml } from "../../components/solid/sanitized-html.tsx";
import { SettingsEmpty, SettingsPage } from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { formatUiError } from "../../lib/format-error.ts";
import { projectGateway } from "../../lib/reactive/application.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { openChatSession } from "../common/open-session.ts";
import { seededCardText, ta, type AutomationStringKey } from "./strings.ts";
import "./workboard.css";

export type BoardCard = {
  id: string;
  kind: "job" | "run";
  jobId?: string;
  title: string;
  prompt?: string;
  scheduleKind?: string;
  schedule?: { kind: string; expr?: string; everyMs?: number; at?: string } | null;
  enabled?: boolean;
  nextRunAtMs?: number | null;
  runningAtMs?: number | null;
  projectDir?: string | null;
  model?: string | null;
  // run cards
  ts?: number;
  runAtMs?: number;
  durationMs?: number;
  status?: string;
  summary?: string;
  error?: string;
  trigger?: string;
  usage?: { total_tokens?: number };
  sessionKey?: string;
};

export type Board = {
  available: boolean;
  columns: { scheduled: BoardCard[]; running: BoardCard[]; done: BoardCard[]; failed: BoardCard[] };
  counts?: Partial<Record<"scheduled" | "running" | "done" | "failed", number>>;
};

const COLUMNS = [
  { id: "scheduled", title: "colScheduled", empty: "emptyScheduled" },
  { id: "running", title: "colRunning", empty: "emptyRunning" },
  { id: "done", title: "colDone", empty: "emptyDone" },
  { id: "failed", title: "colFailed", empty: "emptyFailed" },
] as const satisfies readonly { id: string; title: AutomationStringKey; empty: AutomationStringKey }[];

/** "in 5 min", "tomorrow 09:00", "12 Mar 09:00": short and in the UI language. */
export function formatWhen(ms: number | null | undefined, now = Date.now()): string {
  if (!ms) {
    return "";
  }
  const d = new Date(ms);
  const sameDay = d.toDateString() === new Date(now).toDateString();
  const time = d.toLocaleTimeString(i18n.getLocale(), { hour: "2-digit", minute: "2-digit" });
  if (sameDay) {
    return time;
  }
  return `${d.toLocaleDateString(i18n.getLocale(), { day: "numeric", month: "short" })} ${time}`;
}

export function scheduleSummary(card: Pick<BoardCard, "schedule">): string {
  const s = card.schedule;
  if (!s) {
    return "";
  }
  if (s.kind === "every" && s.everyMs) {
    const minutes = Math.round(s.everyMs / 60_000);
    return minutes % 60 === 0 && minutes >= 60
      ? ta("everyHours", { n: minutes / 60 })
      : ta("everyMinutes", { n: minutes });
  }
  if (s.kind === "cron") {
    return s.expr ?? ta("cron");
  }
  return `${ta("once")} · ${formatWhen(s.at ? Date.parse(s.at) : null)}`;
}

export function WorkboardPage() {
  const app = useApplication();
  const gateway = projectGateway(app.gateway);
  const connected = () => gateway.read().snapshot.phase === "connected" && Boolean(gateway.read().snapshot.client);
  const [board, setBoard] = createSignal<Board | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [loading, setLoading] = createSignal(false);

  const load = async () => {
    const client = app.gateway.snapshot.client;
    if (!client) {
      return;
    }
    setLoading(true);
    try {
      setBoard(await client.request<Board>("polymind.automation.board", {}));
      setError(null);
    } catch (e) {
      setError(`${ta("loadFailed")} ${formatUiError(e)}`);
    } finally {
      setLoading(false);
    }
  };

  createEffect(
    () => connected(),
    (ok) => {
      if (ok) {
        void load();
      }
    },
  );
  onSettled(() => {
    const off = app.gateway.subscribeEvents((event) => {
      if (event.event === "cron" || event.event === "cron.inventory.changed") {
        void load();
      }
    });
    // "next run" times and running timers stay honest without any event
    const timer = setInterval(() => document.visibilityState === "visible" && void load(), 30_000);
    return () => {
      off();
      clearInterval(timer);
    };
  });

  const run = async (jobId: string | undefined) => {
    const client = app.gateway.snapshot.client;
    if (!client || !jobId) {
      return;
    }
    setBusy(jobId);
    try {
      const res = await client.request<{ ok?: boolean; ran?: boolean; reason?: string }>("cron.run", { id: jobId, mode: "force" });
      if (res?.ran === false) {
        setError(res.reason === "already-running" ? ta("emptyRunning") : ta("actionFailed"));
      } else {
        setError(null);
      }
      await load();
    } catch (e) {
      setError(`${ta("actionFailed")}: ${formatUiError(e)}`);
    } finally {
      setBusy(null);
    }
  };
  const edit = (jobId: string | undefined) => {
    if (jobId) {
      app.navigate("cron", { search: `?${new URLSearchParams({ job: jobId, tab: "settings" })}` });
    }
  };

  return (
    <div class="workboard-page">
      <HubPageHeader
        active="workboard"
        wide
        title={ta("boardTitle")}
        subtitle={ta("boardIntro")}
        actions={
          <>
            <button type="button" class="btn btn--sm" data-test-id="workboard-refresh" disabled={loading()} onClick={() => void load()}>
              {ta("refresh")}
            </button>
            <button type="button" class="btn btn--sm primary" data-test-id="workboard-new" onClick={() => app.navigate("cron", { search: "?new" })}>
              {ta("newAutomation")}
            </button>
          </>
        }
      />
      <SettingsWorkspace>
        <SettingsPage wide>
          <Show when={error()}>
            {(message) => (
              <InlineAlert tone="danger" role="alert" onDismiss={() => setError(null)}>
                {message()}
              </InlineAlert>
            )}
          </Show>
          <Show
            when={connected() && board()}
            fallback={<SettingsEmpty message={connected() ? ta("loading") : ta("loading")} />}
          >
            {(b) => (
              <Show when={b().available} fallback={<SettingsEmpty message={ta("unavailable")} />}>
                <div class="workboard" data-test-id="workboard">
                  <For each={COLUMNS}>
                    {(col) => (
                      <section class={`workboard__col workboard__col--${col.id}`} aria-label={ta(col.title)} data-column={col.id}>
                        <header class="workboard__head">
                          <h2>{ta(col.title)}</h2>
                          <span class="workboard__count">{b().counts?.[col.id] ?? b().columns[col.id].length}</span>
                        </header>
                        <div class="workboard__cards">
                          <Show when={b().columns[col.id].length > 0} fallback={<p class="workboard__empty">{ta(col.empty)}</p>}>
                            <For each={b().columns[col.id]} keyed={(card) => card.id}>
                              {(card) => (
                                <article class="workboard__card" data-card-kind={card().kind} data-column={col.id}>
                                  <h3 class="workboard__title">{seededCardText(card().title, "title")}</h3>
                                  <CardBody card={card()} column={col.id} />
                                  <div class="workboard__actions">
                                    <Show when={card().kind === "job" && col.id === "scheduled"}>
                                      <button type="button" class="btn btn--sm" disabled={busy() === card().jobId} onClick={() => void run(card().jobId)}>
                                        {ta("runNow")}
                                      </button>
                                    </Show>
                                    <Show when={card().kind === "run" && col.id === "failed"}>
                                      <button type="button" class="btn btn--sm" disabled={busy() === card().jobId} onClick={() => void run(card().jobId)}>
                                        {ta("retry")}
                                      </button>
                                    </Show>
                                    <Show when={card().sessionKey}>
                                      {(key) => (
                                        <button type="button" class="btn btn--sm" onClick={() => openChatSession(app, key())}>
                                          {ta("openSession")}
                                        </button>
                                      )}
                                    </Show>
                                    <button type="button" class="btn btn--sm btn--ghost" onClick={() => edit(card().jobId)}>
                                      {ta("edit")}
                                    </button>
                                  </div>
                                </article>
                              )}
                            </For>
                          </Show>
                        </div>
                      </section>
                    )}
                  </For>
                </div>
              </Show>
            )}
          </Show>
        </SettingsPage>
      </SettingsWorkspace>
    </div>
  );
}

function CardBody(props: { card: BoardCard; column: string }) {
  const c = () => props.card;
  return (
    <>
      <Show when={c().kind === "job"}>
        <div class="workboard__meta">
          <span>{scheduleSummary(c())}</span>
          <Show when={!c().enabled}>
            <span class="workboard__badge">{ta("paused")}</span>
          </Show>
        </div>
        <Show when={c().prompt}>
          <p class="workboard__text">{seededCardText(c().prompt ?? "", "prompt")}</p>
        </Show>
        <Show when={props.column === "running"}>
          <div class="workboard__meta">{ta("startedAgo", { when: formatWhen(c().runningAtMs) })}</div>
        </Show>
        <Show when={props.column === "scheduled"}>
          <div class="workboard__meta">
            {c().enabled && c().nextRunAtMs ? ta("nextRun", { when: formatWhen(c().nextRunAtMs) }) : ta("noNextRun")}
          </div>
        </Show>
        <Show when={c().projectDir}>
          <div class="workboard__meta workboard__path" title={c().projectDir ?? undefined}>
            {c().projectDir}
          </div>
        </Show>
      </Show>
      <Show when={c().kind === "run"}>
        <div class="workboard__meta">
          <span>{formatWhen(c().ts)}</span>
          <Show when={typeof c().durationMs === "number"}>
            <span>{ta("duration", { n: Math.max(1, Math.round((c().durationMs ?? 0) / 1000)) })}</span>
          </Show>
          <Show when={c().usage?.total_tokens}>
            <span>{ta("tokens", { n: c().usage?.total_tokens ?? 0 })}</span>
          </Show>
          <Show when={c().trigger}>
            <span class="workboard__badge">{c().trigger === "manual" ? ta("manualRun") : c().trigger === "webhook" ? ta("webhookRun") : ta("scheduleRun")}</span>
          </Show>
        </div>
        <Show when={c().error}>
          <p class="workboard__text workboard__text--error">{c().error}</p>
        </Show>
        <Show when={!c().error && c().summary}>
          <SanitizedHtml class="workboard__text workboard__markdown sidebar-markdown" html={toSanitizedMarkdownHtml(c().summary ?? "", { codeBlockChrome: "none" })} />
        </Show>
      </Show>
    </>
  );
}
