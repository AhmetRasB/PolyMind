// POLYMIND: Workboard. Scheduled agent work as four columns (scheduled, running, done, failed), built by the server
// from the automations and their run history (`polymind.automation.board`). No separate data: a card is an automation
// or one of its runs.
import { createEffect, createSignal, For, onSettled, Show } from "solid-js";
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
import {
  countText,
  deliveryFailed,
  durationText,
  formatWhen,
  hiddenCards,
  noticeAfterLoad,
  runRefusal,
  scheduleSummary,
  withDeliveryFailures,
} from "./board-logic.ts";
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
  /** A one-time automation that already ran (kept with its history). */
  oneShotEnded?: boolean;
  lastRunAtMs?: number | null;
  activeHours?: { start?: string; end?: string } | null;
  runningAtMs?: number | null;
  projectDir?: string | null;
  model?: string | null;
  // run cards
  ts?: number;
  runAtMs?: number;
  durationMs?: number;
  status?: string;
  /** The user stopped this run before it finished. */
  stopped?: boolean;
  summary?: string;
  error?: string;
  trigger?: string;
  usage?: { total_tokens?: number };
  sessionKey?: string;
  /** "delivered", "not-delivered" or "not-requested". */
  deliveryStatus?: string;
  deliveryError?: string;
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

export function WorkboardPage() {
  const app = useApplication();
  const gateway = projectGateway(app.gateway);
  const connected = () => gateway.read().snapshot.phase === "connected" && Boolean(gateway.read().snapshot.client);
  const [board, setBoard] = createSignal<Board | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  // The outcome of the last button press. Kept apart from `error` so the reload that follows a refused run does not
  // wipe the reason before anyone can read it.
  // `whileRunning`: an "already running" note for that job, cleared once the job is no longer running.
  const [notice, setNotice] = createSignal<{ tone: "danger" | "success"; text: string; whileRunning?: string } | null>(null);
  // Jobs whose "Run now" is in flight; several cards can be started at once.
  const [busy, setBusy] = createSignal<ReadonlySet<string>>(new Set());
  const isBusy = (jobId: string | undefined) => Boolean(jobId && busy().has(jobId));
  // The double-click guard. A plain set, not the signal: Solid batches signal writes, so a second click in the same
  // tick would still read the old `busy()` and start a second run.
  const inFlight = new Set<string>();
  const [loading, setLoading] = createSignal(false);

  // Events, the timer and the buttons can overlap loads: only the newest request may publish its result.
  let loadSeq = 0;
  const load = async () => {
    const client = app.gateway.snapshot.client;
    if (!client) {
      return;
    }
    const seq = ++loadSeq;
    setLoading(true);
    try {
      const next = await client.request<Board>("polymind.automation.board", {});
      if (seq === loadSeq) {
        // a run whose answer was not delivered counts as failed
        const shown = withDeliveryFailures(next);
        setBoard(shown);
        setNotice((n) => noticeAfterLoad(n, shown));
        setError(null);
      }
    } catch (e) {
      if (seq === loadSeq) {
        setError(`${ta("loadFailed")} ${formatUiError(e)}`);
      }
    } finally {
      if (seq === loadSeq) {
        setLoading(false);
      }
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

  const run = async (jobId: string | undefined, paused = false) => {
    const client = app.gateway.snapshot.client;
    if (!client || !jobId) {
      return;
    }
    if (inFlight.has(jobId)) {
      return;
    }
    inFlight.add(jobId);
    setBusy((s) => new Set(s).add(jobId));
    try {
      const res = await client.request<{ ok?: boolean; ran?: boolean; reason?: string; activeHours?: { start?: string; end?: string } | null }>("cron.run", {
        id: jobId,
        mode: "force",
      });
      const next =
        res?.ran === false
          ? ({
              tone: "danger",
              text: runRefusal(res.reason, res.activeHours),
              whileRunning: res.reason === "already-running" ? jobId : undefined,
            } as const)
          : ({ tone: "success", text: paused ? ta("runStartedPaused") : ta("runStarted") } as const);
      setNotice(next);
      if (next.tone === "success") {
        // a success note goes away on its own; a newer note stays
        setTimeout(() => setNotice((n) => (n === next ? null : n)), 5000);
      }
      await load();
    } catch (e) {
      setNotice({ tone: "danger", text: `${ta("actionFailed")}: ${formatUiError(e)}` });
    } finally {
      inFlight.delete(jobId);
      setBusy((s) => {
        const next = new Set(s);
        next.delete(jobId);
        return next;
      });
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
          <Show when={notice()}>
            {(n) => (
              <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={ta("dismiss")}>
                {n().text}
              </InlineAlert>
            )}
          </Show>
          <Show when={error()}>
            {(message) => (
              <InlineAlert tone="danger" role="alert" onDismiss={() => setError(null)} dismissLabel={ta("dismiss")}>
                {message()}
              </InlineAlert>
            )}
          </Show>
          <Show
            when={connected() && board()}
            fallback={<SettingsEmpty message={connected() ? (error() ? ta("loadFailed") : ta("loading")) : ta("notConnected")} />}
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
                                      <button
                                        type="button"
                                        class="btn btn--sm"
                                        aria-label={ta("runNowFor", { name: seededCardText(card().title, "title") })}
                                        title={card().enabled === false ? ta("runNowPausedTitle") : undefined}
                                        disabled={isBusy(card().jobId)}
                                        onClick={() => void run(card().jobId, card().enabled === false)}
                                      >
                                        {ta("runNow")}
                                      </button>
                                    </Show>
                                    <Show when={card().kind === "run" && col.id === "failed"}>
                                      <button
                                        type="button"
                                        class="btn btn--sm"
                                        aria-label={ta("retryFor", { name: seededCardText(card().title, "title") })}
                                        disabled={isBusy(card().jobId)}
                                        onClick={() => void run(card().jobId)}
                                      >
                                        {ta("retry")}
                                      </button>
                                    </Show>
                                    <Show when={card().sessionKey}>
                                      {(key) => (
                                        <button
                                          type="button"
                                          class="btn btn--sm"
                                          aria-label={ta("openSessionFor", { name: seededCardText(card().title, "title") })}
                                          onClick={() => openChatSession(app, key())}
                                        >
                                          {ta("openSession")}
                                        </button>
                                      )}
                                    </Show>
                                    <Show when={card().jobId}>
                                      {(jobId) => (
                                        <button
                                          type="button"
                                          class="btn btn--sm btn--ghost"
                                          aria-label={ta("editFor", { name: seededCardText(card().title, "title") })}
                                          onClick={() => edit(jobId())}
                                        >
                                          {ta("edit")}
                                        </button>
                                      )}
                                    </Show>
                                  </div>
                                </article>
                              )}
                            </For>
                          </Show>
                          <Show when={hiddenCards(b().counts?.[col.id], b().columns[col.id].length)}>
                            {(n) => <p class="workboard__empty">{ta("moreHidden", { n: countText(n()) })}</p>}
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
          <Show when={!c().enabled && !c().oneShotEnded}>
            <span class="workboard__badge">{ta("paused")}</span>
          </Show>
          <Show when={c().activeHours?.start && c().activeHours?.end ? c().activeHours : null}>
            {(h) => <span class="workboard__badge">{ta("activeHoursBadge", { start: h().start ?? "", end: h().end ?? "" })}</span>}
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
            {c().enabled && c().nextRunAtMs
              ? ta("nextRun", { when: formatWhen(c().nextRunAtMs) })
              : c().oneShotEnded && c().lastRunAtMs
                ? ta("ranOnce", { when: formatWhen(c().lastRunAtMs) })
                : ta("noNextRun")}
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
            <span>{durationText(c().durationMs)}</span>
          </Show>
          <Show when={c().usage?.total_tokens}>
            <span>{ta("tokens", { n: countText(c().usage?.total_tokens ?? 0) })}</span>
          </Show>
          <Show when={c().stopped}>
            <span class="workboard__badge">{ta("stopped")}</span>
          </Show>
          <Show when={deliveryFailed(c())}>
            <span class="workboard__badge">{ta("deliveryFailed")}</span>
          </Show>
          <Show when={c().trigger}>
            <span class="workboard__badge">{c().trigger === "manual" ? ta("manualRun") : c().trigger === "webhook" ? ta("webhookRun") : ta("scheduleRun")}</span>
          </Show>
        </div>
        <Show when={c().error}>
          <p class="workboard__text workboard__text--error">{c().error}</p>
        </Show>
        <Show when={!c().error && deliveryFailed(c())}>
          <p class="workboard__text workboard__text--error" title={c().deliveryError}>
            {ta("deliveryFailedText")}
          </p>
        </Show>
        <Show when={!c().error && c().summary}>
          <SanitizedHtml class="workboard__text workboard__markdown sidebar-markdown" html={toSanitizedMarkdownHtml(c().summary ?? "", { codeBlockChrome: "none" })} />
        </Show>
      </Show>
    </>
  );
}
