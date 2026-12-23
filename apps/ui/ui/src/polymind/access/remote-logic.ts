// POLYMIND: Remote access. Pure logic for the Access card, the Devices additions and the desktop confirmation dialog.
// Shapes follow docs/REMOTE_CONTRACTS.md section 3 (camelCase, times in Unix milliseconds).
import { foldSearchText } from "../../lib/search-fold.ts";
import { nameProblem, type NameProblem } from "../../lib/name-rule.ts";

export type RemoteScope = "read" | "chat" | "approve" | "full";
export const REMOTE_SCOPES: readonly RemoteScope[] = ["read", "chat", "approve", "full"];

export type LinkState = "off" | "connecting" | "connected" | "error";

export type RemoteStatus = {
  available: boolean;
  signedIn: boolean;
  account: { label: string; provider: "github" | "email" } | null;
  enabled: boolean;
  link: LinkState;
  linkError: string | null;
  lastConnectedMs: number | null;
  relayUrl: string;
  deviceName: string;
  desktopDeviceId: string | null;
  termsRequired: boolean;
  termsVersion: string | null;
  phonesOnline: number;
  phonesTotal: number;
  pendingConfirmations?: number;
};

export type RemoteSettings = {
  enabled: boolean;
  deviceName: string;
  relayUrl: string;
  closeToTray: boolean;
  keepAwake: boolean;
};

export type RemoteDevice = {
  id: string;
  name: string;
  scope: RemoteScope;
  approveDangerous: boolean;
  createdMs: number;
  lastSeenMs: number | null;
  online: boolean;
};

export type SignInPrompt = {
  requestId: string;
  method: "github" | "email";
  userCode: string | null;
  verificationUri: string | null;
  expiresInSecs: number;
  intervalSecs: number;
  message: string | null;
};

export type SignInPollStatus = "pending" | "slow_down" | "approved" | "denied" | "expired" | "terms_required" | "failed";
export type SignInPoll = { status: SignInPollStatus; intervalSecs: number | null; error: string | null };

export type PairState = "waiting" | "connecting" | "needs_approval" | "approved" | "denied" | "expired" | "cancelled" | "failed";
export type PairingOffer = { pairId: string; url: string; shortCode: string | null; expiresAtMs: number; ttlSecs: number };
export type PairingStatus = {
  pairId: string;
  state: PairState;
  expiresAtMs: number;
  candidate: { name: string; comparisonNumber: string | null } | null;
  device: RemoteDevice | null;
};

export type AuditEvent =
  | "connected"
  | "disconnected"
  | "method_denied"
  | "rate_limited"
  | "approval_resolved_remote"
  | "approval_dangerous_remote"
  | "approval_needs_confirm"
  | "approval_confirmed"
  | "approval_declined"
  | "approval_confirm_expired"
  | "approval_confirm_closed"
  | "scope_changed"
  | "dangerous_allowed"
  | "dangerous_blocked"
  | "paired"
  | "revoked";

export type AuditEntry = {
  id: number;
  tsMs: number;
  deviceId: string | null;
  deviceName: string | null;
  event: string;
  method: string | null;
  approvalId: string | null;
};

export type Confirmation = {
  approvalId: string;
  kind: "exec" | "plugin";
  deviceId: string;
  deviceName: string;
  decision: "allow-once" | "allow-always";
  summary: string;
  /** Older servers (and tool requests without a detail) sent `null`; treat it like "". */
  detail: string | null;
  cwd: string | null;
  toolName: string | null;
  agentId: string | null;
  sessionKey: string | null;
  risk: "dangerous";
  requestedAtMs: number;
  expiresAtMs: number;
};

export type ConfirmationEvent = {
  approvalId: string;
  state: "pending" | "confirmed" | "declined" | "expired" | "closed";
  ts?: number;
  confirmation?: Confirmation | null;
};

/** The desktop confirmation of a phone's dangerous approval times out after this long (docs/REMOTE_CONTRACTS.md 3.5). */
export const CONFIRMATION_TIMEOUT_MS = 120_000;
/** A pairing offer lives 5 minutes (docs/REMOTE_ACCESS.md section 4). */
export const PAIRING_TTL_MS = 300_000;

export const TERMS_URL = "https://polymind.agotasoft.com/terms";

/** Milliseconds left until `deadlineMs`, never negative. */
export function msLeft(deadlineMs: number, nowMs: number): number {
  return Math.max(0, Math.floor(deadlineMs - nowMs));
}

/** `m:ss` for a countdown (rounded up, so "0:00" only shows when time is really up). */
export function countdownText(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

/** 0..1 share of `totalMs` still left (for a progress bar). */
export function remainingShare(deadlineMs: number, nowMs: number, totalMs: number): number {
  if (totalMs <= 0) {
    return 0;
  }
  return Math.min(1, Math.max(0, (deadlineMs - nowMs) / totalMs));
}

/**
 * An answer to a phone's request that came too late: another window answered it, or it ended. The request is over, so
 * the dialog says that instead of a general failure.
 */
export function confirmationGone(error: unknown): boolean {
  const code = remoteErrorCode(error);
  if (code === "REMOTE_CONFIRMATION_NOT_FOUND" || code === "REMOTE_BAD_REQUEST" || code === "INVALID_REQUEST") {
    return true;
  }
  const message = (error as { message?: unknown } | null)?.message;
  return typeof message === "string" && /not found|no longer|unknown/i.test(message);
}

/** The stable error code of a failed remote call (`error.details.code`), falling back to the transport code. */
export function remoteErrorCode(error: unknown): string {
  if (typeof error === "object" && error !== null) {
    const details = (error as { details?: unknown }).details;
    if (typeof details === "object" && details !== null) {
      const code = (details as { code?: unknown }).code;
      if (typeof code === "string") {
        return code;
      }
    }
    const code = (error as { code?: unknown }).code;
    if (typeof code === "string") {
      return code;
    }
  }
  return "";
}

/** The relay's own code of a failed remote call (`error.details.relayCode`, for example `CODE_INVALID`), or "". */
export function remoteRelayCode(error: unknown): string {
  if (typeof error === "object" && error !== null) {
    const details = (error as { details?: unknown }).details;
    if (typeof details === "object" && details !== null) {
      const code = (details as { relayCode?: unknown }).relayCode;
      if (typeof code === "string") {
        return code;
      }
    }
  }
  return "";
}

/** Longest phone name, in characters (the relay's limit). */
export const DEVICE_NAME_MAX = 64;

/**
 * A phone name the user may type: 1 to DEVICE_NAME_MAX characters after trimming, none of the refused characters.
 * The one shared name rule (S2-18, lib/name-rule.ts), the same as the desktop service and the relay.
 */
export function deviceNameProblem(raw: string): NameProblem | null {
  return nameProblem(raw, DEVICE_NAME_MAX);
}

/** Most phones one account may pair (the relay's limit; the desktop answers `REMOTE_LIMIT_REACHED` beyond it). */
export const PHONE_LIMIT = 3;

/**
 * The local connection to Polymind's own service is down (not a remote-access problem): the store's "not connected", the
 * gateway client's "gateway not connected", a socket that closed under a request, or a client that was stopped.
 */
export function isDisconnectedError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : "";
  return /^(gateway )?not connected$|^gateway closed\b|^gateway client stopped$|^gateway request aborted\b/.test(message);
}

/**
 * Names to show for a list of phones: a name that two phones share gets the pairing day (and, if that is the same
 * too, the start of the id) so "Mac (Chrome)" and "Mac (Chrome)" can be told apart.
 */
export function distinctDeviceNames(devices: readonly Pick<RemoteDevice, "id" | "name" | "createdMs">[], day: (ms: number) => string): Map<string, string> {
  const out = new Map<string, string>();
  const byName = new Map<string, Pick<RemoteDevice, "id" | "name" | "createdMs">[]>();
  for (const d of devices) {
    const key = foldSearchText(d.name);
    byName.set(key, [...(byName.get(key) ?? []), d]);
  }
  for (const group of byName.values()) {
    const days = group.map((d) => day(d.createdMs));
    for (const d of group) {
      if (group.length === 1) {
        out.set(d.id, d.name);
        continue;
      }
      const when = day(d.createdMs);
      const sameDay = days.filter((x) => x === when).length > 1;
      // The end of the id: ids are random, and their start can be shared (ids that count up share it).
      out.set(d.id, sameDay ? `${d.name} (${when}, ${d.id.slice(-4)})` : `${d.name} (${when})`);
    }
  }
  return out;
}

/** Only `approve` and `full` can resolve approvals, so the dangerous flag means nothing below them. */
export function dangerousFlagApplies(scope: RemoteScope): boolean {
  return scope === "approve" || scope === "full";
}

/** Scope change request: the flag is dropped (turned off) when the new scope cannot approve anything. */
export function scopePatch(id: string, scope: RemoteScope, current: { approveDangerous: boolean }): { id: string; scope: RemoteScope; approveDangerous?: boolean } {
  if (!dangerousFlagApplies(scope) && current.approveDangerous) {
    return { id, scope, approveDangerous: false };
  }
  return { id, scope };
}

export type AuditFilter = "all" | "connections" | "approvals" | "denied" | "changes";
export const AUDIT_FILTERS: readonly AuditFilter[] = ["all", "connections", "approvals", "denied", "changes"];

const AUDIT_GROUPS: Record<Exclude<AuditFilter, "all">, readonly string[]> = {
  connections: ["connected", "disconnected"],
  approvals: ["approval_resolved_remote", "approval_dangerous_remote", "approval_needs_confirm", "approval_confirmed", "approval_declined", "approval_confirm_expired", "approval_confirm_closed"],
  denied: ["method_denied", "rate_limited"],
  changes: ["scope_changed", "dangerous_allowed", "dangerous_blocked", "paired", "revoked"],
};

export function auditGroup(event: string): Exclude<AuditFilter, "all"> | null {
  for (const [group, events] of Object.entries(AUDIT_GROUPS)) {
    if (events.includes(event)) {
      return group as Exclude<AuditFilter, "all">;
    }
  }
  return null;
}

export function filterAudit(entries: readonly AuditEntry[], filter: AuditFilter, deviceId: string | null): AuditEntry[] {
  return entries.filter((e) => {
    if (deviceId && e.deviceId !== deviceId) {
      return false;
    }
    return filter === "all" || auditGroup(e.event) === filter;
  });
}

/**
 * A fresh read of the newest audit page. A page shorter than `pageSize` is the whole log, so it replaces the list (rows the
 * desktop dropped, for example after the account was deleted, disappear). A full page replaces the rows it covers and
 * keeps the older pages loaded before.
 */
export function auditHead(current: readonly AuditEntry[], incoming: readonly AuditEntry[], pageSize: number): AuditEntry[] {
  if (incoming.length < pageSize) {
    return mergeAudit([], incoming);
  }
  const oldest = Math.min(...incoming.map((e) => e.id));
  return mergeAudit(
    current.filter((e) => e.id < oldest),
    incoming,
  );
}

/** Merge a newer page of audit rows into the list (newest first, unique by id). */
export function mergeAudit(current: readonly AuditEntry[], incoming: readonly AuditEntry[]): AuditEntry[] {
  const byId = new Map<number, AuditEntry>();
  for (const e of [...current, ...incoming]) {
    byId.set(e.id, e);
  }
  return [...byId.values()].toSorted((a, b) => b.id - a.id);
}

/** Add or replace a pending confirmation (oldest first by request time). */
export function upsertConfirmation(list: readonly Confirmation[], next: Confirmation): Confirmation[] {
  const rest = list.filter((c) => c.approvalId !== next.approvalId);
  return [...rest, next].toSorted((a, b) => a.requestedAtMs - b.requestedAtMs);
}

export function removeConfirmation(list: readonly Confirmation[], approvalId: string): Confirmation[] {
  return list.filter((c) => c.approvalId !== approvalId);
}

/**
 * What the confirmation dialog shows as "it wants to run": the detail when it says more than the summary, otherwise the
 * summary, otherwise the tool name. Never throws on missing fields (a crash here took down the whole shell once).
 */
export function confirmationText(c: Pick<Confirmation, "summary" | "detail" | "toolName">): string {
  const summary = typeof c.summary === "string" ? c.summary.trim() : "";
  const detail = typeof c.detail === "string" ? c.detail.trim() : "";
  if (detail !== "" && detail !== summary) {
    return detail;
  }
  if (summary !== "") {
    return summary;
  }
  return typeof c.toolName === "string" ? c.toolName : "";
}

/** Drop confirmations whose deadline has passed (the server answers deny at that point). */
export function liveConfirmations(list: readonly Confirmation[], nowMs: number): Confirmation[] {
  return list.filter((c) => c.expiresAtMs > nowMs);
}

/** The confirmation the dialog shows: the oldest one that was not hidden by the user. */
export function dialogConfirmation(list: readonly Confirmation[], hidden: ReadonlySet<string>): Confirmation | null {
  return list.find((c) => !hidden.has(c.approvalId)) ?? null;
}

export function linkTone(status: Pick<RemoteStatus, "enabled" | "link">): "ok" | "warn" | "danger" | "muted" {
  if (!status.enabled || status.link === "off") {
    return "muted";
  }
  return status.link === "connected" ? "ok" : status.link === "error" ? "danger" : "warn";
}

/** The email entered for a sign-in code is plausible (one @, a dot in the domain, no spaces). */
export function looksLikeEmail(value: string): boolean {
  return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim());
}

/** Digits of a typed one-time code, groups and spaces ignored. */
export function codeDigits(value: string): string {
  return value.replace(/\D/g, "");
}

/** The poll delay: the server's interval, at least 1 s, doubled-ish after `slow_down`. */
export function nextPollDelayMs(intervalSecs: number | null | undefined, slowDown: boolean): number {
  const base = Math.max(1, intervalSecs ?? 3);
  return (slowDown ? base + 5 : base) * 1000;
}

/**
 * The pairing dialog shows "expired, get a new code" instead of the QR / short code. `gone` (the desktop no longer knows
 * the offer) wins over `terminal`, which is set at the same moment; the clock only counts while the offer is live and
 * nobody is waiting for the owner's approval.
 */
export function pairOfferDead(p: { hasOffer: boolean; terminal: boolean; gone: boolean; deadlineMs: number; leftMs: number; state: PairState }): boolean {
  if (!p.hasOffer) {
    return false;
  }
  return p.gone || (!p.terminal && p.deadlineMs > 0 && p.leftMs === 0 && p.state !== "needs_approval");
}

export function isTerminalPairState(state: PairState): boolean {
  return state === "approved" || state === "denied" || state === "expired" || state === "cancelled" || state === "failed";
}

/**
 * The account's own label (its email) for the Access card, or null when there is none to show: the desktop sends an empty
 * label when it could not read the account, and the English placeholder "GitHub account" when GitHub gave no email. The
 * card then only says which provider was used, in the UI language.
 */
export function accountLabel(account: { label?: unknown; provider?: unknown } | null | undefined): string | null {
  const label = typeof account?.label === "string" ? account.label.trim() : "";
  if (label === "" || (account?.provider === "github" && label.toLowerCase() === "github account")) {
    return null;
  }
  return label;
}

/** The name to send when a pairing is approved: the typed one when the user changed it, otherwise the phone's own. */
export function pairApproveName(typed: string | null, candidate: string | null | undefined): string {
  return (typed ?? candidate ?? "").trim();
}

/** Terms row: the accepted/current version, or null when the server did not report one. */
export function termsLabel(version: string | null): string {
  return version ?? "";
}

export function lastSeenWord(device: Pick<RemoteDevice, "online" | "lastSeenMs">): "online" | "never" | "ago" {
  if (device.online) {
    return "online";
  }
  return device.lastSeenMs ? "ago" : "never";
}

/** Download file name for the account export. */
export function exportFileName(nowMs: number): string {
  const d = new Date(nowMs);
  const p = (n: number) => String(n).padStart(2, "0");
  return `polymind-account-export-${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}.json`;
}
