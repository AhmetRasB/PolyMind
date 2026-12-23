// POLYMIND: update state shared by the corner popup, the Settings dot and the Updates card. Module level so every view
// shows the same thing. The server owns the truth (`polymind.update.*`); this file only asks, listens and schedules.
// Nothing here installs without a click: automatic work is limited to `check`, which only looks.
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { nextCheckDelay, type UpdateState } from "./logic.ts";
import { localizeUpdateMessage } from "./strings.ts";

const M = {
  status: "polymind.update.status",
  check: "polymind.update.check",
  install: "polymind.update.install",
  restart: "polymind.update.restart",
  skip: "polymind.update.skip",
  snooze: "polymind.update.snooze",
  setAuto: "polymind.update.setAuto",
  ack: "polymind.update.ackUpdated",
} as const;

const [state, setState] = createSignal<UpdateState | null>(null);
const [busy, setBusy] = createSignal<"check" | "install" | "restart" | null>(null);
const [callError, setCallError] = createSignal<string | null>(null);
/** Set when the server refused to restart because tasks are running: the dialog shows these. */
const [warning, setWarning] = createSignal<UpdateState | null>(null);
/** The user closed the failed / ready popup for the current phase. */
const [closed, setClosed] = createSignal(false);

/** The last call error in the UI language. The raw text is kept, so a language switch re-translates it. */
function callErrorText(): string | null {
  const raw = callError();
  return raw ? localizeUpdateMessage(raw) : null;
}

export { state as updateState, busy as updateBusy, callErrorText as updateCallError, warning as updateWarning, closed as popupClosed };

/** Latest state as a plain value: Solid 2 batches signal writes, so reading `state()` right after `setState` can be stale. */
let latest: UpdateState | null = null;
let app: ApplicationContext | undefined;
let lastClient: unknown;
let started = false;
let timer: ReturnType<typeof setTimeout> | undefined;
let lastRunAt: number | null = null;
/** Set when the last automatic or manual check could not reach the server; keeps retries spaced out. */
let lastFailedAt: number | null = null;
let pollTimer: ReturnType<typeof setInterval> | undefined;
/** How long to wait for the restarted app to answer as the new version before giving up. */
const RESTART_WAIT_MS = 3 * 60 * 1000;
/** Plain mirror of `busy` for the re-entry guards: a signal read right after its write can be stale (batched). */
let busyNow: "check" | "install" | "restart" | null = null;

function setBusyNow(next: "check" | "install" | "restart" | null) {
  busyNow = next;
  setBusy(next);
}

/** True when this server has an updater behind it (desktop app). False in a plain browser. */
export function updatesAvailable(): boolean {
  gatewayRevision();
  return app ? isGatewayMethodAdvertised(app.gateway.snapshot, M.status) === true : false;
}

/**
 * `long`: the call stays open for the whole download (minutes). The gateway client drops the connection when an ordinary
 * request gets no reply within 60 s, which failed every slow download with a connection error; a detached request is
 * not held to that limit. Progress still arrives as `polymind.update.progress` events meanwhile.
 */
function call<T>(method: string, params: unknown = {}, long = false): Promise<T> {
  const client = app?.gateway.snapshot.client;
  if (!client) {
    return Promise.reject(new Error("not connected"));
  }
  return long ? client.request<T>(method, params, { detachedCommand: true }) : client.request<T>(method, params);
}

function put(next: UpdateState | null) {
  latest = next;
  setState(next);
}

/**
 * "Close" / "Later" / "Hide" on the popup is remembered for this window session per phase and version, so a reload or
 * a route change does not bring the same popup back over the composer. A new phase or version shows it again.
 */
const CLOSED_KEY = "pm-update-popup-closed";

function closedKey(s: UpdateState | null): string {
  return s ? `${s.phase}|${s.installVersion ?? s.version ?? ""}` : "";
}

function rememberedClosed(s: UpdateState | null): boolean {
  try {
    return Boolean(s) && sessionStorage.getItem(CLOSED_KEY) === closedKey(s);
  } catch {
    return false;
  }
}

/** Follows the phase: a new phase opens the popup again unless it was closed before (same phase and version). */
function syncClosed(prev: UpdateState | null, next: UpdateState) {
  if (!prev || prev.phase !== next.phase) {
    setClosed(rememberedClosed(next));
  }
  // the server moved on: an earlier refusal ("already being installed", "still downloading") no longer applies
  if (prev && prev.phase !== next.phase) {
    setCallError(null);
  }
}

function apply(next: UpdateState | { unsupported: true }) {
  if ("unsupported" in next) {
    put(null);
    return;
  }
  syncClosed(latest, next);
  put(next);
}

export async function refreshStatus(): Promise<void> {
  try {
    apply(await call<UpdateState>(M.status));
  } catch {
    // not connected yet; the next gateway change tries again
  }
}

/** `silent` = background check: failures stay quiet (they show in the Updates card only). */
export async function checkNow(silent = false): Promise<void> {
  if (busyNow) {
    return;
  }
  setBusyNow("check");
  if (!silent) {
    setCallError(null);
  }
  try {
    apply(await call<UpdateState>(M.check));
    lastRunAt = Date.now();
    lastFailedAt = null;
  } catch (e) {
    lastFailedAt = Date.now();
    if (!silent) {
      setCallError(formatUiError(e));
    }
  } finally {
    setBusyNow(null);
    schedule();
  }
}

/** Closes open drafts' state into storage before the page goes away (composers save on these events). */
export async function persistDrafts(): Promise<void> {
  try {
    window.dispatchEvent(new Event("pagehide"));
    window.dispatchEvent(new Event("beforeunload", { cancelable: false }));
  } catch {
    // best effort
  }
  await new Promise((r) => setTimeout(r, 250));
}

/** "Update now": download, verify, install, then restart (asking first when tasks are running). */
export async function installAndRestart(): Promise<void> {
  if (busyNow) {
    return;
  }
  setCallError(null);
  if (latest?.phase !== "ready") {
    setBusyNow("install");
    try {
      apply(await call<UpdateState>(M.install, {}, true));
    } catch (e) {
      setCallError(formatUiError(e));
      setBusyNow(null);
      return;
    }
    setBusyNow(null);
  }
  if (latest?.phase === "ready") {
    await restartNow(false);
  }
}

export async function retryInstall(): Promise<void> {
  setClosed(false);
  forgetClosed();
  // The update is already installed when only the relaunch failed: try the restart again instead of downloading again.
  if (latest?.phase === "failed" && latest.error?.detail?.trim() === "Polymind did not restart.") {
    await restartNow(false);
    return;
  }
  await installAndRestart();
}

export async function restartNow(force: boolean): Promise<void> {
  if (busyNow) {
    return;
  }
  setBusyNow("restart");
  setCallError(null);
  try {
    await persistDrafts();
    const before = latest?.current ?? "";
    const next = await call<UpdateState>(M.restart, { force });
    if (next.blocked) {
      apply(next);
      setWarning(next);
      return;
    }
    setWarning(null);
    apply(next);
    pollForRestart(before);
  } catch (e) {
    setCallError(formatUiError(e));
  } finally {
    setBusyNow(null);
  }
}

export function cancelWarning(): void {
  setWarning(null);
}

/** After the restart request the app goes away and comes back as the new version; reload as soon as it answers as new. */
function pollForRestart(before: string) {
  clearInterval(pollTimer);
  const giveUpAt = Date.now() + RESTART_WAIT_MS;
  pollTimer = setInterval(() => {
    if (Date.now() > giveUpAt) {
      // The app did not come back as the new version: stop asking and show where things stand.
      clearInterval(pollTimer);
      void refreshStatus();
      return;
    }
    void call<UpdateState>(M.status)
      .then((s) => {
        if (s.current && s.current !== before) {
          clearInterval(pollTimer);
          window.location.reload();
        }
      })
      .catch(() => undefined);
  }, 1500);
}

export async function snoozeVersion(version: string): Promise<void> {
  try {
    apply(await call<UpdateState>(M.snooze, { version }));
  } catch (e) {
    setCallError(formatUiError(e));
  }
}

/** Undo "Later" for `version` (`snooze: false`): the reminder may show again at once. */
export async function unsnoozeVersion(version: string): Promise<void> {
  try {
    apply(await call<UpdateState>(M.snooze, { version, snooze: false }));
  } catch (e) {
    setCallError(formatUiError(e));
  }
}

export async function skipVersion(version: string, skip = true): Promise<void> {
  try {
    apply(await call<UpdateState>(M.skip, { version, skip }));
  } catch (e) {
    setCallError(formatUiError(e));
  }
}

export async function setAutoCheck(enabled: boolean): Promise<void> {
  try {
    apply(await call<UpdateState>(M.setAuto, { enabled }));
    schedule();
  } catch (e) {
    setCallError(formatUiError(e));
  }
}

export async function acknowledgeUpdated(): Promise<void> {
  try {
    apply(await call<UpdateState>(M.ack));
  } catch {
    // shown again next time
  }
}

export function closePopup(): void {
  setClosed(true);
  try {
    sessionStorage.setItem(CLOSED_KEY, closedKey(latest));
  } catch {
    // storage blocked: closed until the next reload only
  }
}

function forgetClosed() {
  try {
    sessionStorage.removeItem(CLOSED_KEY);
  } catch {
    // nothing stored
  }
}

/** (Re)arm the single timer for the next automatic check. */
function schedule() {
  clearTimeout(timer);
  const delay = nextCheckDelay({
    enabled: latest?.autoCheck ?? true,
    supported: updatesAvailable(),
    lastRunAt,
    lastFailedAt,
    now: Date.now(),
  });
  if (delay === null) {
    return;
  }
  timer = setTimeout(() => void autoCheckNow(), delay);
}

/**
 * The automatic check. The switch may have been turned off in another window, so the server is asked first: a check
 * that the user switched off must not go out from a window that still shows it on.
 */
async function autoCheckNow(): Promise<void> {
  await refreshStatus();
  if (latest?.autoCheck === false) {
    schedule();
    return;
  }
  await checkNow(true);
}

/** Back in front: another window may have skipped, snoozed or switched something meanwhile. */
function onVisible() {
  if (document.visibilityState === "visible" && lastClient) {
    void refreshStatus().then(schedule);
  }
}

/** Starts the watcher once: status when the gateway connects, a silent check 15 s later and then every 6 h. */
export function startUpdateWatcher(application: ApplicationContext): void {
  if (started && app === application) {
    return;
  }
  app = application;
  trackGateway(application);
  const onSnapshot = () => {
    const snap = application.gateway.snapshot;
    const client = snap.client;
    if (snap.phase !== "connected" || !client || client === lastClient) {
      return;
    }
    lastClient = client;
    if (isGatewayMethodAdvertised(snap, M.status) !== true) {
      put(null);
      return;
    }
    void refreshStatus().then(schedule);
  };
  if (!started) {
    application.gateway.subscribeEvents((e) => {
      const ev = e as { event: string; payload?: Partial<UpdateState> & { phase?: UpdateState["phase"]; downloaded?: number; total?: number | null; percent?: number | null; error?: UpdateState["error"]; version?: string | null } };
      if (ev.event !== "polymind.update.progress" || !ev.payload) {
        return;
      }
      const p = ev.payload;
      const prev = latest;
      if (!prev || !p.phase) {
        void refreshStatus().then(schedule);
        return;
      }
      const next: UpdateState = {
        ...prev,
        phase: p.phase,
        error: p.error ?? null,
        installVersion: p.version ?? prev.installVersion,
        progress: p.phase === "downloading" ? { downloaded: p.downloaded ?? 0, total: p.total ?? null, percent: p.percent ?? null } : null,
      };
      syncClosed(prev, next);
      put(next);
      if (p.phase === "ready" || p.phase === "failed") {
        void refreshStatus();
      }
    });
  }
  if (!started && typeof document !== "undefined") {
    document.addEventListener("visibilitychange", onVisible);
  }
  started = true;
  application.gateway.subscribe(onSnapshot);
  onSnapshot();
}

/** For tests. */
export function resetUpdateStoreForTests(): void {
  clearTimeout(timer);
  clearInterval(pollTimer);
  if (typeof document !== "undefined") {
    document.removeEventListener("visibilitychange", onVisible);
  }
  put(null);
  setBusyNow(null);
  setCallError(null);
  setWarning(null);
  setClosed(false);
  forgetClosed();
  lastRunAt = null;
  lastFailedAt = null;
  lastClient = undefined;
  started = false;
  app = undefined;
}
