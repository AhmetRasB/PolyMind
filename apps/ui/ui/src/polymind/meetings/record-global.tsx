// POLYMIND: global recording indicator. While a meeting recording is active a slim banner (title, timer, Stop and
// "Open meeting") shows on every page and the Meetings entry of the sidebar gets a red dot, so nobody is recorded
// without the screen saying so. Driven by the server's record status and `polymind.meetings.event` state events.
import { createEffect, createSignal, onSettled, Show } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { useOptionalApplication } from "../../lib/reactive/context.ts";
import { showToast } from "../../lib/toast.ts";
import { clock } from "./logic.ts";
import { pmr } from "./record-i18n.ts";
import type { RecStatus } from "./record-logic.ts";
import { serverError } from "./server-i18n.ts";
import "./record-global.css";

const STATUS = "polymind.meetings.record.status";
const [status, setStatus] = createSignal<RecStatus | null>(null);
const [fetchedAt, setFetchedAt] = createSignal(0);
const [now, setNow] = createSignal(Date.now());
const [onMeetings, setOnMeetings] = createSignal(false);
// When the link to the server dropped (0 = connected). The last status is then only a memory: the timer stops and
// the banner says the state is unknown instead of pretending the recording runs.
const [lostAt, setLostAt] = createSignal(0);
const [stopping, setStopping] = createSignal(false);
let stopInFlight = false;
let started = false;
let app: ApplicationContext | null = null;

/** The last recording status read from the server (null before the first read), for other Meetings parts. */
export const recordingStatus = status;

/**
 * Elapsed recording time: the server value plus the time since it was read (frozen while paused, and from the moment
 * the connection was lost when `lost` is set).
 */
export function liveElapsed(s: RecStatus | null, readAt: number, at: number, lost = 0): number {
  if (!s || s.state === "idle") {
    return 0;
  }
  const base = s.elapsedMs ?? 0;
  const until = lost > 0 ? Math.min(at, lost) : at;
  return s.state === "recording" ? base + Math.max(0, until - readAt) : base;
}

/** An error that says the stop was already done (or is under way): the user's wish is met, nothing to report. */
export function stopAlreadyDone(e: unknown): boolean {
  const o = (e ?? {}) as { code?: string; gatewayCode?: string; details?: { code?: string }; message?: string };
  const code = o.details?.code ?? o.code ?? o.gatewayCode ?? "";
  return code === "RECORDING_FINISHING" || code === "NOT_RECORDING" || /already finishing|nothing is being recorded/u.test(String(o.message ?? ""));
}

/** A failure of the connection itself (closed socket, timeout), not an answer from the server. */
export function isLinkError(e: unknown): boolean {
  const m = String((e as { message?: string })?.message ?? e ?? "");
  return /gateway (closed|not connected|request (aborted|timed out))|socket|network/iu.test(m);
}

export function bannerVisible(s: RecStatus | null, onMeetingsPage: boolean): boolean {
  return !!s && s.state !== "idle" && !onMeetingsPage;
}

function isActive(s: RecStatus | null): boolean {
  return !!s && s.state !== "idle";
}

function syncDocument(): void {
  const el = document.documentElement;
  if (isActive(status())) {
    el.setAttribute("data-meeting-recording", status()?.state ?? "recording");
  } else {
    el.removeAttribute("data-meeting-recording");
  }
}

async function refresh(): Promise<void> {
  const client = app?.gateway.snapshot.client;
  if (!client || app?.gateway.snapshot.phase !== "connected") {
    return;
  }
  try {
    const s = await client.request<RecStatus>(STATUS, {});
    setStatus(s);
    setFetchedAt(Date.now());
    setLostAt(0);
    syncDocument();
  } catch {
    // the next poll tries again
  }
}

function start(application: ApplicationContext): void {
  if (started) {
    return;
  }
  started = true;
  app = application;
  application.gateway.subscribe(() => {
    const snap = application.gateway.snapshot;
    const methods = snap.hello?.features?.methods;
    if (snap.phase !== "connected") {
      if (!lostAt()) {
        setLostAt(Date.now());
      }
      return;
    }
    if (Array.isArray(methods) && methods.includes(STATUS)) {
      void refresh();
    }
  });
  application.gateway.subscribeEvents((frame) => {
    if (frame.event !== "polymind.meetings.event") {
      return;
    }
    const kind = ((frame.payload ?? {}) as { kind?: string }).kind;
    if (kind === "state" || kind === "title") {
      void refresh();
    }
  });
  let ticks = 0;
  setInterval(() => {
    setNow(Date.now());
    setOnMeetings(/\/meetings(\/|$)/.test(window.location.pathname));
    ticks += 1;
    // Idle: look every 5 s; while recording the state events plus a 2 s check keep the banner honest.
    if (isActive(status()) ? ticks % 2 === 0 : ticks % 5 === 0) {
      void refresh();
    }
  }, 1000);
  void refresh();
}

export function RecordingIndicator() {
  const application = useOptionalApplication();
  onSettled(() => {
    if (application) {
      start(application);
    }
  });
  // Reserve the banner's height at the top of the app while it shows (see record-global.css).
  createEffect(
    () => bannerVisible(status(), onMeetings()),
    (visible) => {
      const el = document.documentElement;
      if (visible) {
        el.setAttribute("data-recglobal-banner", "");
      } else {
        el.removeAttribute("data-recglobal-banner");
      }
    },
  );
  const title = () => status()?.title || "";
  const lost = () => lostAt() > 0;
  const text = () => {
    const s = status()?.state;
    return lost()
      ? pmr("global.lost", { title: title() })
      : s === "paused"
        ? pmr("global.paused", { title: title() })
        : s === "finalizing"
          ? pmr("global.finalizing", { title: title() })
          : pmr("global.recording", { title: title() });
  };
  async function stop() {
    // A plain flag, not the signal: two clicks in one tick would both read the signal before it updates.
    if (stopInFlight) {
      return;
    }
    stopInFlight = true;
    setStopping(true);
    try {
      await app?.gateway.snapshot.client?.request("polymind.meetings.record.stop", {});
      showToast({ message: pmr("global.stopped"), severity: "success" });
    } catch (e) {
      if (isLinkError(e)) {
        // The stop may well have gone through: the next status read tells.
        showToast({ message: pmr("global.stopUnknown"), severity: "warning" });
      } else if (!stopAlreadyDone(e)) {
        showToast({ message: pmr("global.stopFailed", { message: serverError(e) }), severity: "error" });
      }
    } finally {
      stopInFlight = false;
      setStopping(false);
    }
    void refresh();
  }
  function open() {
    const id = status()?.meetingId;
    app?.navigate("meetings", { search: id ? `?id=${encodeURIComponent(id)}` : "" });
  }
  return (
    <Show when={bannerVisible(status(), onMeetings())}>
      <div class="recglobal" data-kind={lost() ? "lost" : status()?.state} data-testid="recording-global">
        <span class="recglobal__dot" aria-hidden="true" />
        {/* Only the sentence is a live region: a timer inside it would be read out every second. */}
        <span class="recglobal__text" role="status" aria-live="polite" title={text()}>
          {text()}
        </span>
        <Show when={status()?.state !== "finalizing"}>
          <span class="recglobal__time">{clock(liveElapsed(status(), fetchedAt(), now(), lostAt()))}</span>
        </Show>
        <button type="button" class="recglobal__btn" onClick={open}>
          {pmr("global.open")}
        </button>
        <Show when={status()?.state !== "finalizing" && !lost()}>
          <button type="button" class="recglobal__btn recglobal__btn--stop" disabled={stopping()} onClick={() => void stop()}>
            {stopping() ? pmr("global.stopping") : pmr("global.stop")}
          </button>
        </Show>
      </div>
    </Show>
  );
}
