// POLYMIND: "Upcoming meetings" panel of the Meetings page. Shows the user's real meetings from their calendars
// (private iCal links, .ics files, Google Workspace / Microsoft 365 connectors) with provider, time, people, a join
// button, "Create meeting record" and "Record". Reminds before a meeting starts while the app is open.
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import { useStudioGateway, type StudioGateway } from "../studio/api.ts";
import { CalendarBanner } from "./calendar-banner.tsx";
import { cal } from "./calendar-i18n.ts";
import {
  agoParts,
  dayLabel,
  failedCount,
  groupEvents,
  hiddenEventCount,
  icsFileProblem,
  peopleCount,
  startingSoon,
  timeRange,
  type CalConnector,
  type CalEvent,
  type CalSettings,
  type CalSource,
} from "./calendar-logic.ts";
import { CalendarSourcesDialog } from "./calendar-sources.tsx";
import { startRecordingWithNotice } from "./record-start.ts";
import { serverError } from "./server-i18n.ts";
import "./calendar.css";

const RECORD_METHOD = "polymind.meetings.record.start";
const DAY = 86_400_000;

export type CalendarData = { sources: CalSource[]; connectors: CalConnector[]; settings: CalSettings };

function startOfToday(): number {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Opens a web address with the same opener the rest of the app uses for external links. */
export async function openExternal(gw: StudioGateway, url: string): Promise<void> {
  try {
    const r = await gw.call<{ opened?: boolean }>("polymind.system.openUrl", { url });
    if (r?.opened) {
      return;
    }
  } catch {
    // fall through to the browser
  }
  window.open(url, "_blank", "noopener,noreferrer");
}

export function ProviderIcon(props: { provider?: string | null }) {
  const label = () => (props.provider ? cal(`provider.${props.provider as "meet" | "teams" | "zoom"}`) : cal("provider.none"));
  return (
    <span class={["calprov", `calprov--${props.provider ?? "none"}`]} title={label()} role="img" aria-label={label()}>
      <Show
        when={props.provider}
        fallback={<Icon name="calendarClock" />}
      >
        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
          <Show when={props.provider === "meet"}>
            <path d="M3 7a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v3l5-3v10l-5-3v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill="currentColor" />
          </Show>
          <Show when={props.provider === "teams"}>
            <rect x="3" y="5" width="13" height="14" rx="2.5" fill="currentColor" />
            <path d="M7 9.5h5M9.5 9.5V16" stroke="#fff" stroke-width="1.8" stroke-linecap="round" fill="none" />
            <circle cx="19" cy="8" r="2" fill="currentColor" />
            <path d="M17.5 12h4a1 1 0 0 1 1 1v3a2.5 2.5 0 0 1-5 0z" fill="currentColor" />
          </Show>
          <Show when={props.provider === "zoom"}>
            <rect x="2.5" y="6" width="13" height="12" rx="3" fill="currentColor" />
            <path d="M16.5 10.5 21.5 7v10l-5-3.5z" fill="currentColor" />
          </Show>
        </svg>
      </Show>
    </span>
  );
}

const dismissedReminders = new Set<string>();
const toastedReminders = new Set<string>();

export function CalendarPanel(props: { onOpenMeeting?: (id: string) => void; onMeetingsChanged?: () => void }) {
  const gw = useStudioGateway();
  const [data, setData] = createSignal<CalendarData | null>(null);
  const [events, setEvents] = createSignal<CalEvent[]>([]);
  // Events the server left out (it caps the list and says how many there are).
  const [hidden, setHidden] = createSignal(0);
  const [loaded, setLoaded] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [now, setNow] = createSignal(Date.now());
  const [dialog, setDialog] = createSignal(false);
  // Remembered for this app session (not per page visit): a dismissed reminder stays dismissed when the user comes
  // back to Meetings, and its toast is not shown again.
  const [dismissed, setDismissed] = createSignal<ReadonlySet<string>>(new Set(dismissedReminders));
  const [busy, setBusy] = createSignal<string | null>(null);
  const [dragging, setDragging] = createSignal(false);
  const [refreshing, setRefreshing] = createSignal(false);
  const toasted = toastedReminders;

  const lang = () => (getLocale() === "tr" ? "tr" : "en");
  const fail = (e: unknown) => showToast({ message: cal("toast.failed", { message: serverError(e) }), severity: "error" });

  // Loads overlap (reconnect, update events, the dialog's own changes): only the newest one may publish.
  let loadSeq = 0;
  async function load() {
    const seq = ++loadSeq;
    try {
      const from = startOfToday();
      const [list, ev] = await Promise.all([
        gw.call<CalendarData>("polymind.calendar.sources.list"),
        gw.call<{ events: CalEvent[]; total?: number; truncated?: boolean }>("polymind.calendar.events", { fromMs: from, toMs: from + 31 * DAY }),
      ]);
      if (seq !== loadSeq) {
        return;
      }
      setData(list);
      setEvents(Array.isArray(ev?.events) ? ev.events : []);
      setHidden(hiddenEventCount(ev));
      setError(null);
    } catch (e) {
      if (seq === loadSeq) {
        setError(serverError(e));
      }
    } finally {
      if (seq === loadSeq) {
        setLoaded(true);
      }
    }
  }

  let reloadTimer: ReturnType<typeof setTimeout> | undefined;
  gw.onEvent((event) => {
    if (event === "polymind.calendar.updated") {
      clearTimeout(reloadTimer);
      reloadTimer = setTimeout(() => void load(), 250);
    }
  });

  createEffect(
    () => (gw.connected() ? gw.revision() : -1),
    (rev) => {
      if (rev >= 0) {
        void load();
      }
    },
  );
  createEffect(
    () => true,
    () => {
      const t = setInterval(() => setNow(Date.now()), 30_000);
      return () => clearInterval(t);
    },
  );

  const recordAdvertised = createMemo(() => {
    gw.revision();
    return isGatewayMethodAdvertised(gw.app.gateway.snapshot, RECORD_METHOD) === true;
  });
  const groups = createMemo(() => groupEvents(events(), now()));
  const soon = createMemo(() => {
    const s = data()?.settings;
    if (!s?.notify) {
      return [];
    }
    return startingSoon(events(), now(), s.leadMinutes, dismissed());
  });

  // A toast once per meeting; the banner stays until dismissed or the meeting is over.
  createEffect(
    () => soon(),
    (list) => {
      for (const e of list) {
        if (toasted.has(e.id)) {
          continue;
        }
        toasted.add(e.id);
        const mins = Math.max(0, Math.ceil((e.startMs - Date.now()) / 60_000));
        const title = e.title || cal("row.noTitle");
        showToast({
          message: mins > 0 ? cal("banner.title", { n: mins, title }) : cal("banner.now", { title }),
          severity: "info",
          durationMs: 20_000,
          actionLabel: e.joinUrl ? cal("row.join") : undefined,
          onAction: e.joinUrl ? () => void openExternal(gw, e.joinUrl!) : undefined,
        });
      }
    },
  );

  async function ensureRecord(e: CalEvent): Promise<string | null> {
    if (e.meetingId) {
      return e.meetingId;
    }
    const r = await gw.call<{ meeting: { id: string }; existing: boolean }>("polymind.calendar.createMeeting", { eventId: e.id });
    props.onMeetingsChanged?.();
    void load();
    return r.meeting.id;
  }

  async function createRecord(e: CalEvent) {
    setBusy(e.id);
    try {
      const id = await ensureRecord(e);
      if (id) {
        showToast({ message: cal("toast.created"), severity: "success" });
        props.onOpenMeeting?.(id);
      }
    } catch (err) {
      fail(err);
    } finally {
      setBusy(null);
    }
  }

  async function record(e: CalEvent) {
    setBusy(e.id);
    try {
      const id = await ensureRecord(e);
      if (!id) {
        return;
      }
      try {
        // The first recording asks for the recording notice here, as the recorder on the meeting page does.
        const started = await startRecordingWithNotice((method, params) => gw.call(method, params), { meetingId: id, summaryLanguage: lang() });
        if (started) {
          showToast({ message: cal("toast.recordStarted"), severity: "success" });
        }
      } catch (err) {
        showToast({ message: cal("toast.recordFailed", { message: serverError(err) }), severity: "error" });
      }
      props.onOpenMeeting?.(id);
    } catch (err) {
      fail(err);
    } finally {
      setBusy(null);
    }
  }

  async function refreshAll() {
    setRefreshing(true);
    try {
      const r = await gw.call<{ results?: Array<{ ok?: boolean }> }>("polymind.calendar.sources.refresh", {});
      await load();
      const bad = (r?.results ?? []).filter((x) => x.ok === false).length;
      showToast(bad > 0 ? { message: cal("toast.refreshedSome", { n: bad }), severity: "warning" } : { message: cal("toast.refreshed"), severity: "success" });
    } catch (e) {
      fail(e);
    } finally {
      setRefreshing(false);
    }
  }

  async function importFile(file: File) {
    const problem = icsFileProblem(file);
    if (problem) {
      showToast({ message: problem === "tooBig" ? cal("import.tooBig") : cal("import.notIcs"), severity: "error" });
      return;
    }
    try {
      const r = await gw.call<{ count: number; source: { name: string } }>("polymind.calendar.import", { text: await file.text(), name: file.name });
      showToast({ message: cal("toast.imported", { n: r.count, name: r.source.name }), severity: "success" });
      await load();
    } catch (e) {
      fail(e);
    }
  }

  const hasSources = () => {
    const d = data();
    return !!d && (d.sources.length > 0 || d.connectors.some((c) => c.enabled));
  };
  const lastSync = () => {
    const d = data();
    if (!d) {
      return null;
    }
    const times = [...d.sources.map((s) => s.lastSyncAt), ...d.connectors.filter((c) => c.enabled).map((c) => c.lastSyncAt)].filter((t): t is number => !!t);
    return times.length ? Math.max(...times) : null;
  };
  const failed = () => (data() ? failedCount(data()!.sources, data()!.connectors) : 0);
  const calendarCount = () => (data() ? data()!.sources.filter((s) => s.enabled).length + data()!.connectors.filter((c) => c.enabled).length : 0);
  const statusLine = () => {
    const ago = agoParts(lastSync(), now());
    if (!ago) {
      return cal("status.never");
    }
    return cal(calendarCount() === 1 ? "status.synced1" : "status.synced", { n: calendarCount(), events: events().length, time: cal(ago.key, { n: ago.n }) });
  };

  return (
    <section
      class={["calpanel", { "calpanel--drag": dragging() }]}
      aria-label={cal("title")}
      onDragOver={(e) => {
        if (e.dataTransfer?.types.includes("Files")) {
          e.preventDefault();
          setDragging(true);
        }
      }}
      onDragLeave={(e) => {
        // Moving over a child row also fires dragleave: only leaving the panel itself hides the overlay.
        const to = e.relatedTarget;
        if (!(to instanceof Node) || !e.currentTarget.contains(to)) {
          setDragging(false);
        }
      }}
      onDrop={(e) => {
        setDragging(false);
        const files = Array.from(e.dataTransfer?.files ?? []);
        if (files.length > 0) {
          e.preventDefault();
          for (const f of files) {
            void importFile(f);
          }
        }
      }}
    >
      <header class="calpanel__head">
        <div class="calpanel__titles">
          <h2 class="calpanel__title">
            <Icon name="calendarClock" /> {cal("title")}
          </h2>
          <p class="calpanel__subtitle">{cal("subtitle")}</p>
        </div>
        <div class="calpanel__tools">
          <button type="button" class="btn btn--sm btn--ghost" disabled={!hasSources() || refreshing()} onClick={() => void refreshAll()} title={cal("refresh")} aria-label={cal("refresh")}>
            <Icon name="repeat" />
          </button>
          <button type="button" class="btn btn--sm" onClick={() => setDialog(true)}>
            <Icon name="settings" /> {cal("calendars")}
          </button>
        </div>
      </header>

      <Show when={dragging()}>
        <div class="calpanel__drop" role="status">
          {cal("import.drop")}
        </div>
      </Show>

      <Show when={error()}>
        <p class="studio-note calpanel__error" role="alert">
          {error()}
        </p>
      </Show>

      <CalendarBanner
        events={soon()}
        now={now()}
        canRecord={recordAdvertised()}
        busy={busy()}
        onJoin={(e) => void openExternal(gw, e.joinUrl!)}
        onRecord={(e) => void record(e)}
        onDismiss={(e) => {
          dismissedReminders.add(e.id);
          setDismissed((s) => new Set([...s, e.id]));
        }}
      />

      <Show when={loaded()} fallback={<p class="studio-note">{cal("loading")}</p>}>
        <Show
          when={hasSources()}
          fallback={
            <div class="calpanel__empty">
              <strong>{cal("empty.title")}</strong>
              <p>{cal("empty.body")}</p>
              <button type="button" class="btn primary" onClick={() => setDialog(true)}>
                <Icon name="plus" /> {cal("empty.add")}
              </button>
            </div>
          }
        >
          <Show when={groups().length > 0} fallback={<p class="studio-note">{calendarCount() === 0 ? cal("empty.allOff") : cal("empty.none")}</p>}>
            <For each={groups()} keyed={(g) => g.key}>
              {(g) => (
                <div class="calgroup">
                  <h3 class="calgroup__title">{cal(`group.${g().key}`)}</h3>
                  <ul class="calrows">
                    <For each={g().events} keyed={(e) => e.id}>
                      {(e) => (
                        <EventRow
                          e={e()}
                          lang={lang()}
                          group={g().key}
                          canRecord={recordAdvertised()}
                          busy={busy() === e().id}
                          onJoin={() => void openExternal(gw, e().joinUrl!)}
                          onRecord={() => void record(e())}
                          onCreate={() => void createRecord(e())}
                          onOpen={() => props.onOpenMeeting?.(e().meetingId!)}
                        />
                      )}
                    </For>
                  </ul>
                </div>
              )}
            </For>
          </Show>
          <Show when={hidden() > 0}>
            <p class="studio-note" data-testid="calendar-more">
              {cal("events.more", { n: hidden() })}
            </p>
          </Show>
          <p class={["calpanel__status", { "calpanel__status--warn": failed() > 0 }]}>
            {failed() > 0 ? cal("status.errors", { n: failed() }) : statusLine()}
          </p>
        </Show>
      </Show>

      <Show when={dialog() && data()}>
        <CalendarSourcesDialog gateway={gw} data={data()!} now={now()} onClose={() => setDialog(false)} onChanged={() => void load()} onImportFile={(f) => void importFile(f)} />
      </Show>
    </section>
  );
}

function EventRow(props: {
  e: CalEvent;
  lang: string;
  group: string;
  canRecord: boolean;
  busy: boolean;
  onJoin: () => void;
  onRecord: () => void;
  onCreate: () => void;
  onOpen: () => void;
}) {
  const e = () => props.e;
  const people = () => peopleCount(e());
  return (
    <li class="calrow">
      <span class="calrow__time">
        <strong>{e().allDay ? cal("row.allDay") : timeRange(e(), props.lang)}</strong>
        <Show when={props.group !== "today" && props.group !== "now"}>
          <small>{dayLabel(e(), props.lang)}</small>
        </Show>
      </span>
      <ProviderIcon provider={e().provider} />
      <span class="calrow__main">
        <span class="calrow__title">{e().title || cal("row.noTitle")}</span>
        <span class="calrow__meta">
          <Show when={e().provider} fallback={<span>{cal("provider.none")}</span>}>
            <span>{cal(`provider.${e().provider as "meet" | "teams" | "zoom"}`)}</span>
          </Show>
          <Show when={people() > 0}>
            <span>{people() === 1 ? cal("row.person") : cal("row.people", { n: people() })}</span>
          </Show>
          <Show when={e().recurring}>
            <span>{cal("row.recurring")}</span>
          </Show>
          <span class="calrow__source">{e().sourceName}</span>
        </span>
      </span>
      <span class="calrow__actions">
        <Show when={e().joinUrl}>
          <button type="button" class="btn btn--sm primary" onClick={props.onJoin} title={cal("row.openLink")}>
            {cal("row.join")}
          </button>
        </Show>
        <Show when={props.canRecord}>
          <button type="button" class="btn btn--sm" disabled={props.busy} onClick={props.onRecord}>
            {cal("row.record")}
          </button>
        </Show>
        <Show
          when={e().meetingId}
          fallback={
            <button type="button" class="btn btn--sm btn--ghost" disabled={props.busy} onClick={props.onCreate}>
              {cal("row.createRecord")}
            </button>
          }
        >
          <button type="button" class="btn btn--sm btn--ghost" onClick={props.onOpen}>
            {cal("row.openRecord")}
          </button>
        </Show>
      </span>
    </li>
  );
}
