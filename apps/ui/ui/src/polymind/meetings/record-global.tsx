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
let started = false;
let app: ApplicationContext | null = null;

/** Elapsed recording time: the server value plus the time since it was read (frozen while paused). */
export function liveElapsed(s: RecStatus | null, readAt: number, at: number): number {
  if (!s || s.state === "idle") {
    return 0;
  }
  const base = s.elapsedMs ?? 0;
  return s.state === "recording" ? base + Math.max(0, at - readAt) : base;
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
    if (snap.phase === "connected" && Array.isArray(methods) && methods.includes(STATUS)) {
      void refresh();
    }
  });
  application.gateway.subscribeEvents((frame) => {
    if (frame.event !== "polymind.meetings.event") {
      return;
    }
    const kind = ((frame.payload ?? {}) as { kind?: string }).kind;
    if (kind === "state") {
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
  const text = () => {
    const s = status()?.state;
    return s === "paused"
      ? pmr("global.paused", { title: title() })
      : s === "finalizing"
        ? pmr("global.finalizing", { title: title() })
        : pmr("global.recording", { title: title() });
  };
  async function stop() {
    try {
      await app?.gateway.snapshot.client?.request("polymind.meetings.record.stop", {});
    } catch (e) {
      showToast({ message: pmr("global.stopFailed", { message: serverError(e) }), severity: "error" });
    }
    void refresh();
  }
  function open() {
    const id = status()?.meetingId;
    app?.navigate("meetings", { search: id ? `?id=${encodeURIComponent(id)}` : "" });
  }
  return (
    <Show when={bannerVisible(status(), onMeetings())}>
      <div class="recglobal" data-kind={status()?.state} role="status" aria-live="polite" data-testid="recording-global">
        <span class="recglobal__dot" aria-hidden="true" />
        <span class="recglobal__text">{text()}</span>
        <Show when={status()?.state !== "finalizing"}>
          <span class="recglobal__time">{clock(liveElapsed(status(), fetchedAt(), now()))}</span>
        </Show>
        <button type="button" class="recglobal__btn" onClick={open}>
          {pmr("global.open")}
        </button>
        <Show when={status()?.state !== "finalizing"}>
          <button type="button" class="recglobal__btn recglobal__btn--stop" onClick={() => void stop()}>
            {pmr("global.stop")}
          </button>
        </Show>
      </div>
    </Show>
  );
}
