// POLYMIND: update state shared by the corner popup, the Settings dot and the Updates card. Module level so every view
// shows the same thing. The server owns the truth (`polymind.update.*`); this file only asks, listens and schedules.
// Nothing here installs without a click: automatic work is limited to `check`, which only looks.
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { nextCheckDelay, type UpdateState } from "./logic.ts";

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

export { state as updateState, busy as updateBusy, callError as updateCallError, warning as updateWarning, closed as popupClosed };

/** Latest state as a plain value: Solid 2 batches signal writes, so reading `state()` right after `setState` can be stale. */
let latest: UpdateState | null = null;
let app: ApplicationContext | undefined;
let lastClient: unknown;
let started = false;
let timer: ReturnType<typeof setTimeout> | undefined;
let lastRunAt: number | null = null;
let pollTimer: ReturnType<typeof setInterval> | undefined;

/** True when this server has an updater behind it (desktop app). False in a plain browser. */
export function updatesAvailable(): boolean {
  gatewayRevision();
  return app ? isGatewayMethodAdvertised(app.gateway.snapshot, M.status) === true : false;
}

function call<T>(method: string, params: unknown = {}): Promise<T> {
  const client = app?.gateway.snapshot.client;
  return client ? client.request<T>(method, params) : Promise.reject(new Error("not connected"));
}

function put(next: UpdateState | null) {
  latest = next;
  setState(next);
}

function apply(next: UpdateState | { unsupported: true }) {
  if ("unsupported" in next) {
    put(null);
    return;
  }
  if (!latest || latest.phase !== next.phase) {
    setClosed(false);
  }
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
  if (busy()) {
    return;
  }
  setBusy("check");
  if (!silent) {
    setCallError(null);
  }
  try {
    apply(await call<UpdateState>(M.check));
    lastRunAt = Date.now();
  } catch (e) {
    if (!silent) {
      setCallError(formatUiError(e));
    }
  } finally {
    setBusy(null);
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
  if (busy()) {
    return;
  }
  setCallError(null);
  if (latest?.phase !== "ready") {
    setBusy("install");
    try {
      apply(await call<UpdateState>(M.install));
    } catch (e) {
      setCallError(formatUiError(e));
      setBusy(null);
      return;
    }
    setBusy(null);
  }
  if (latest?.phase === "ready") {
    await restartNow(false);
  }
}

export async function retryInstall(): Promise<void> {
  setClosed(false);
  await installAndRestart();
}

export async function restartNow(force: boolean): Promise<void> {
  setBusy("restart");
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
    setBusy(null);
  }
}

export function cancelWarning(): void {
  setWarning(null);
}

/** After the restart request the app goes away and comes back as the new version; reload as soon as it answers as new. */
function pollForRestart(before: string) {
  clearInterval(pollTimer);
  pollTimer = setInterval(() => {
    void call<UpdateState>(M.status)
      .then((s) => {
        if (s.current !== before) {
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
}

/** (Re)arm the single timer for the next automatic check. */
function schedule() {
  clearTimeout(timer);
  const delay = nextCheckDelay({ enabled: latest?.autoCheck ?? true, supported: updatesAvailable(), lastRunAt, now: Date.now() });
  if (delay === null) {
    return;
  }
  timer = setTimeout(() => {
    if (latest?.autoCheck !== false) {
      void checkNow(true);
    }
  }, delay);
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
        void refreshStatus();
        return;
      }
      if (prev.phase !== p.phase) {
        setClosed(false);
      }
      put({
        ...prev,
        phase: p.phase,
        error: p.error ?? null,
        installVersion: p.version ?? prev.installVersion,
        progress: p.phase === "downloading" ? { downloaded: p.downloaded ?? 0, total: p.total ?? null, percent: p.percent ?? null } : null,
      });
      if (p.phase === "ready" || p.phase === "failed") {
        void refreshStatus();
      }
    });
  }
  started = true;
  application.gateway.subscribe(onSnapshot);
  onSnapshot();
}

/** For tests. */
export function resetUpdateStoreForTests(): void {
  clearTimeout(timer);
  clearInterval(pollTimer);
  put(null);
  setBusy(null);
  setCallError(null);
  setWarning(null);
  setClosed(false);
  lastRunAt = null;
  lastClient = undefined;
  started = false;
  app = undefined;
}
