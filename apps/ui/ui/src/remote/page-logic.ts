// Small pure helpers behind the phone pages (src/pages/remote). They live here so the node test run can check them
// without a DOM.

/**
 * Wraps an async action so that calls made while one is still running are dropped. A plain variable, not page state:
 * a triple tap on Send must start one request, even before any redraw happened.
 */
export function singleFlight<A extends unknown[]>(fn: (...args: A) => Promise<void>): ((...args: A) => Promise<void>) & { readonly busy: boolean } {
  let busy = false;
  const run = async (...args: A) => {
    if (busy) return;
    busy = true;
    try {
      await fn(...args);
    } finally {
      busy = false;
    }
  };
  Object.defineProperty(run, "busy", { get: () => busy });
  return run as typeof run & { readonly busy: boolean };
}

/** Cuts text to at most `max` characters counted as code points (an emoji is one), never splitting a surrogate pair. */
export function clipCodePoints(text: string, max: number): string {
  const cps = [...text];
  return cps.length > max ? cps.slice(0, max).join("") : text;
}

/** Messages longer than this are shown folded, with a "Show all" button (a 200 KB message made a 165,000 px bubble). */
export const LONG_MESSAGE_CHARS = 4000;

/** The part of a long message shown while it is folded; null when the text is short enough to show whole. */
export function foldedText(text: string, limit = LONG_MESSAGE_CHARS): string | null {
  if (text.length <= limit) return null;
  let cut = limit;
  // Do not cut a surrogate pair in half.
  const c = text.charCodeAt(cut - 1);
  if (c >= 0xd800 && c <= 0xdbff) cut--;
  return text.slice(0, cut);
}

export type Notice = { kind: "ok" | "warn"; text: string; at: number };

/** Approval notices go away after this long, and at most this many are shown. */
export const NOTICE_TTL_MS = 8000;
export const NOTICE_MAX = 3;

/** The notices still worth showing: newest first, none older than NOTICE_TTL_MS, at most NOTICE_MAX. */
export function liveNotices(notices: readonly Notice[], nowMs: number): Notice[] {
  return notices.filter((n) => nowMs - n.at < NOTICE_TTL_MS).slice(0, NOTICE_MAX);
}

/** Which account the phone is signed in with, as a string key and its values (for Settings). */
export function accountLabel(info: { email?: string | null; github_linked?: boolean } | null | undefined): { key: string; vars: Record<string, string> } | null {
  if (!info) return null;
  const email = typeof info.email === "string" ? info.email.trim() : "";
  if (email && info.github_linked) return { key: "settings.signedInBoth", vars: { email } };
  if (email) return { key: "settings.signedInEmail", vars: { email } };
  if (info.github_linked) return { key: "settings.signedInGithub", vars: {} };
  return null;
}

/** How long the Cancel button on the pairing progress card stays disabled, so a double tap on "Pair" cannot hit it. */
export const PAIR_CANCEL_ARM_MS = 400;

/**
 * The deadline an approval card counts down to. While the computer asks its user to confirm a dangerous allow, that is
 * the confirmation deadline the desktop dialog shows (2 minutes), not the approval's own, usually much later, expiry.
 */
export function cardDeadline(c: { expiresAtMs: number; phase: string; confirmBy?: number | null }): { at: number; confirm: boolean } {
  if (c.phase === "waiting-desktop" && c.confirmBy) return { at: c.confirmBy, confirm: true };
  return { at: c.expiresAtMs, confirm: false };
}

export type ComputerCardState = {
  /** The status pill: removed wins over online, so a computer that removed this phone never shows as Online. */
  status: "online" | "offline" | "removed";
  /** chat: Chat and Approvals; pairAgain: the computer removed this phone; pair: not paired on this phone. */
  action: "chat" | "pairAgain" | "pair";
};

/** What a card on Computers shows for one relay device and its pinned record on this phone (if any). */
export function computerCardState(d: { online: boolean }, pinned: { removedAt?: number } | undefined): ComputerCardState {
  if (pinned?.removedAt) return { status: "removed", action: "pairAgain" };
  return { status: d.online ? "online" : "offline", action: pinned ? "chat" : "pair" };
}

/** `/stop` typed in the composer. Sent as a message it would wait in the queue until the very reply it should stop is done. */
export function isStopCommand(text: string): boolean {
  return text.trim().toLowerCase() === "/stop";
}

/** Stops what runs in a chat. No run id: after a reconnect this phone may not know the run yet. */
export async function stopChat(request: (method: string, params: unknown) => Promise<unknown>, sessionKey: string): Promise<"stopped" | "nothing" | "failed"> {
  try {
    const r = (await request("chat.abort", { sessionKey })) as { aborted?: boolean } | null;
    return r?.aborted === false ? "nothing" : "stopped";
  } catch {
    return "failed";
  }
}

/** The line under a failed bubble: an own message was not sent; a reply names the computer's reason when it gave one. */
export function failureNote(l: { role: string; state: string; error?: string }): { key: string; vars: Record<string, string> } | null {
  if (l.state !== "error") return null;
  if (l.role === "user") return { key: "chat.failed", vars: {} };
  const reason = clipCodePoints((l.error ?? "").trim(), 500);
  return reason ? { key: "chat.replyFailedWhy", vars: { reason } } : { key: "chat.replyFailed", vars: {} };
}
