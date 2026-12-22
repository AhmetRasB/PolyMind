// POLYMIND: Remote access state shared by the Access card, the Devices additions and the desktop confirmation dialog.
// Module level so every view shows the same thing. The desktop owns the truth (`polymind.remote.*`, docs/REMOTE_CONTRACTS.md
// section 3); this file only asks and listens to `polymind.remote.changed` / `polymind.remote.confirmation`.
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { remoteErrorText } from "./remote-strings.ts";
import {
  type AuditEntry,
  type Confirmation,
  type ConfirmationEvent,
  type RemoteDevice,
  type RemoteScope,
  type RemoteSettings,
  type RemoteStatus,
  auditHead,
  mergeAudit,
  removeConfirmation,
  upsertConfirmation,
} from "./remote-logic.ts";

export const REMOTE_METHOD = {
  status: "polymind.remote.status",
  confirmations: "polymind.remote.pendingConfirmations",
  confirm: "polymind.remote.confirmApproval",
} as const;

const [status, setStatus] = createSignal<RemoteStatus | null>(null);
const [settings, setSettings] = createSignal<RemoteSettings | null>(null);
const [devices, setDevices] = createSignal<RemoteDevice[]>([]);
const [audit, setAudit] = createSignal<AuditEntry[]>([]);
const [auditHasMore, setAuditHasMore] = createSignal(false);
const [confirmations, setConfirmations] = createSignal<Confirmation[]>([]);
/** Confirmations the user hid with "Decide later": they stay pending (and in the pill) but the dialog stays away. */
const [hidden, setHidden] = createSignal<ReadonlySet<string>>(new Set());
/** Bumped whenever the desktop reports pairing activity (`changed` with `what: "pairing"`). */
const [pairingRevision, setPairingRevision] = createSignal(0);
const [loadError, setLoadError] = createSignal<string | null>(null);
const [loaded, setLoaded] = createSignal(false);
const [now, setNow] = createSignal(Date.now());
/** One-line results of events nobody asked for (a request expired, was answered elsewhere): the shell shows them as toasts. */
const [lastEvent, setLastEvent] = createSignal<{ seq: number; confirmation: ConfirmationEvent; was: Confirmation | null } | null>(null);

export {
  status as remoteStatus,
  settings as remoteSettings,
  devices as remoteDevices,
  audit as remoteAudit,
  auditHasMore as remoteAuditHasMore,
  confirmations as remoteConfirmations,
  hidden as remoteHidden,
  pairingRevision,
  loadError as remoteLoadError,
  loaded as remoteLoaded,
  now as remoteNow,
  lastEvent as remoteLastEvent,
};

let app: ApplicationContext | undefined;
let started = false;
let lastClient: unknown;
let latestConfirmations: Confirmation[] = [];
let latestAudit: AuditEntry[] = [];
let eventSeq = 0;
/** Counts applied confirmation events: a list read that started before one of them is stale and is dropped. */
let confirmationEvents = 0;
const pendingRefresh = new Set<string>();
let refreshTimer: ReturnType<typeof setTimeout> | undefined;
/**
 * Read counters: several reads of the same thing can be in flight (an event, the 20 s safety tick, an action), and the
 * answers can arrive out of order. Only the newest read may publish, so an older answer never overwrites a newer state.
 */
const reads = { status: 0, settings: 0, devices: 0 };
let safetyTimer: ReturnType<typeof setInterval> | undefined;
let clockTimer: ReturnType<typeof setInterval> | undefined;
let clockUsers = 0;

function call<T>(method: string, params: unknown = {}): Promise<T> {
  const client = app?.gateway.snapshot.client;
  return client ? client.request<T>(method, params) : Promise.reject(new Error("not connected"));
}

/** True when this server has remote access behind it (desktop app) and says so. */
export function remoteOffered(): boolean {
  gatewayRevision();
  return app ? isGatewayMethodAdvertised(app.gateway.snapshot, REMOTE_METHOD.status) === true : false;
}

/** Remote access exists in this build (the server may answer `available: false` when no relay service is attached). */
export function remoteAvailable(): boolean {
  return remoteOffered() && status()?.available !== false;
}

/** A once-a-second clock for countdowns. Returns the release function; the timer runs only while somebody holds it. */
export function acquireClock(): () => void {
  clockUsers += 1;
  setNow(Date.now());
  if (!clockTimer) {
    clockTimer = setInterval(() => setNow(Date.now()), 1000);
  }
  let released = false;
  return () => {
    if (released) {
      return;
    }
    released = true;
    clockUsers -= 1;
    if (clockUsers <= 0 && clockTimer) {
      clearInterval(clockTimer);
      clockTimer = undefined;
      clockUsers = 0;
    }
  };
}

function putConfirmations(next: Confirmation[]): void {
  latestConfirmations = next;
  setConfirmations(next);
  const ids = new Set(next.map((c) => c.approvalId));
  const kept = [...hidden()].filter((id) => ids.has(id));
  if (kept.length !== hidden().size) {
    setHidden(new Set(kept));
  }
}

export async function refreshStatus(): Promise<void> {
  const mine = ++reads.status;
  try {
    const s = await call<RemoteStatus>(REMOTE_METHOD.status);
    if (mine !== reads.status) {
      return;
    }
    setStatus(s);
    setLoadError(null);
    setLoaded(true);
  } catch (e) {
    if (mine !== reads.status) {
      return;
    }
    setLoadError(remoteErrorText(e));
    setLoaded(true);
  }
}

export async function refreshSettings(): Promise<void> {
  const mine = ++reads.settings;
  try {
    const next = (await call<{ settings: RemoteSettings }>("polymind.remote.settings.get")).settings;
    if (mine === reads.settings) {
      setSettings(next);
    }
  } catch {
    // shown through the status read
  }
}

export async function refreshDevices(): Promise<void> {
  const mine = ++reads.devices;
  try {
    const next = (await call<{ devices: RemoteDevice[] }>("polymind.remote.devices.list")).devices;
    if (mine === reads.devices) {
      setDevices(next);
    }
  } catch {
    // keeps the last list
  }
}

const AUDIT_PAGE = 100;

export async function refreshAudit(older = false): Promise<void> {
  try {
    const before = older && latestAudit.length > 0 ? Math.min(...latestAudit.map((e) => e.id)) : undefined;
    const { entries } = await call<{ entries: AuditEntry[] }>("polymind.remote.audit.list", { limit: AUDIT_PAGE, ...(before ? { before } : {}) });
    if (older) {
      latestAudit = mergeAudit(latestAudit, entries);
      setAuditHasMore(entries.length >= AUDIT_PAGE);
    } else {
      // The newest page: rows the desktop no longer has (sign-out with another account, account deleted) must go.
      const first = latestAudit.length === 0;
      latestAudit = auditHead(latestAudit, entries, AUDIT_PAGE);
      if (first || entries.length < AUDIT_PAGE) {
        setAuditHasMore(entries.length >= AUDIT_PAGE);
      }
    }
    setAudit(latestAudit);
  } catch {
    // keeps the last list
  }
}

export async function refreshConfirmations(): Promise<void> {
  const startedAt = confirmationEvents;
  try {
    const { confirmations: list } = await call<{ confirmations: Confirmation[] }>(REMOTE_METHOD.confirmations);
    if (startedAt !== confirmationEvents) {
      return;
    }
    putConfirmations([...list].toSorted((a, b) => a.requestedAtMs - b.requestedAtMs));
  } catch {
    // keeps the last list
  }
}

export async function refreshAll(): Promise<void> {
  await Promise.all([refreshStatus(), refreshSettings(), refreshDevices(), refreshAudit(), refreshConfirmations()]);
}

function scheduleRefresh(what: string): void {
  pendingRefresh.add(what);
  if (refreshTimer) {
    return;
  }
  refreshTimer = setTimeout(() => {
    refreshTimer = undefined;
    const kinds = [...pendingRefresh];
    pendingRefresh.clear();
    for (const kind of kinds) {
      if (kind === "status") {
        void refreshStatus();
        void refreshConfirmations();
      } else if (kind === "devices") {
        void refreshDevices();
        void refreshStatus();
      } else if (kind === "audit") {
        void refreshAudit();
      } else if (kind === "settings") {
        void refreshSettings();
        void refreshStatus();
      } else if (kind === "pairing") {
        setPairingRevision((v) => v + 1);
      }
    }
  }, 120);
}

/** Applies a `polymind.remote.confirmation` event. Exported for tests. */
export function applyConfirmationEvent(list: readonly Confirmation[], ev: ConfirmationEvent): Confirmation[] {
  if (ev.state === "pending") {
    return ev.confirmation ? upsertConfirmation(list, ev.confirmation) : [...list];
  }
  return removeConfirmation(list, ev.approvalId);
}

function onFrame(frame: { event?: string; payload?: unknown }): void {
  if (frame.event === "polymind.remote.changed") {
    const what = (frame.payload as { what?: string } | undefined)?.what;
    if (what) {
      scheduleRefresh(what);
    }
    return;
  }
  if (frame.event === "polymind.remote.confirmation") {
    const ev = frame.payload as ConfirmationEvent | undefined;
    if (!ev?.approvalId) {
      return;
    }
    const was = latestConfirmations.find((c) => c.approvalId === ev.approvalId) ?? null;
    confirmationEvents += 1;
    putConfirmations(applyConfirmationEvent(latestConfirmations, ev));
    if (ev.state !== "pending") {
      eventSeq += 1;
      setLastEvent({ seq: eventSeq, confirmation: ev, was });
      scheduleRefresh("audit");
      scheduleRefresh("status");
    }
  }
}

/** Starts listening once. Safe to call from every view that needs the store. */
export function startRemoteStore(application: ApplicationContext): void {
  app = application;
  trackGateway(application);
  if (started) {
    return;
  }
  started = true;
  const connect = () => {
    const snap = application.gateway.snapshot;
    if (snap.phase !== "connected" || snap.client === lastClient || isGatewayMethodAdvertised(snap, REMOTE_METHOD.status) !== true) {
      return;
    }
    lastClient = snap.client;
    void refreshAll();
  };
  application.gateway.subscribe(connect);
  application.gateway.subscribeEvents((frame) => onFrame(frame));
  connect();
  safetyTimer = setInterval(() => {
    if (remoteOffered() && application.gateway.snapshot.phase === "connected") {
      void refreshStatus();
      void refreshConfirmations();
    }
  }, 20_000);
}

export function stopRemoteStoreForTests(): void {
  if (safetyTimer) {
    clearInterval(safetyTimer);
  }
  started = false;
}

// ---------------------------------------------------------------- actions (they throw; the caller shows the error)

export async function setRemoteSettings(patch: Partial<RemoteSettings>): Promise<RemoteSettings> {
  const r = await call<{ settings: RemoteSettings }>("polymind.remote.settings.set", patch);
  reads.settings += 1; // a read that started before this write must not bring the old values back
  setSettings(r.settings);
  void refreshStatus();
  return r.settings;
}

export async function revokeRemoteDevice(id: string): Promise<void> {
  await call("polymind.remote.devices.revoke", { id });
  reads.devices += 1;
  setDevices(devices().filter((d) => d.id !== id));
  void refreshDevices();
  void refreshStatus();
  void refreshAudit();
}

export async function setRemoteScope(params: { id: string; scope: RemoteScope; approveDangerous?: boolean }): Promise<RemoteDevice> {
  const r = await call<{ device: RemoteDevice }>("polymind.remote.devices.setScope", params);
  reads.devices += 1;
  setDevices(devices().map((d) => (d.id === r.device.id ? r.device : d)));
  void refreshAudit();
  return r.device;
}

export async function renameRemoteDevice(id: string, name: string): Promise<RemoteDevice> {
  const r = await call<{ device: RemoteDevice }>("polymind.remote.devices.rename", { id, name });
  reads.devices += 1;
  setDevices(devices().map((d) => (d.id === r.device.id ? r.device : d)));
  return r.device;
}

export async function remoteSignOut(): Promise<void> {
  await call("polymind.remote.signOut");
  await refreshAll();
}

export async function remoteAcceptTerms(): Promise<void> {
  await call("polymind.remote.terms.accept");
  await refreshStatus();
}

export async function remoteExport(): Promise<unknown> {
  return (await call<{ export: unknown }>("polymind.remote.account.export")).export;
}

export async function remoteDeleteAccount(): Promise<void> {
  await call("polymind.remote.account.delete", { confirm: true });
  await refreshAll();
}

export async function answerConfirmation(approvalId: string, confirm: boolean): Promise<void> {
  try {
    await call(REMOTE_METHOD.confirm, { approvalId, confirm });
  } finally {
    // Whatever the outcome, the desktop knows better than we do whether it is still waiting.
    confirmationEvents += 1;
    putConfirmations(removeConfirmation(latestConfirmations, approvalId));
    void refreshConfirmations();
    void refreshAudit();
  }
}

export function hideConfirmation(approvalId: string): void {
  setHidden(new Set([...hidden(), approvalId]));
}

export function showConfirmationAgain(approvalId: string): void {
  setHidden(new Set([...hidden()].filter((id) => id !== approvalId)));
}

export function remoteCall<T>(method: string, params: unknown = {}): Promise<T> {
  return call<T>(method, params);
}
