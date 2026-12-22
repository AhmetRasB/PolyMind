// POLYMIND: the header token count follows the server's `sessions.changed` rows live. The server sends the full row,
// including totalTokens, at the end of every run; the session list store does not always apply it to chats other than
// Main, so the badge reads it from the event itself.

export type TokenSession = { key?: string | null; sessionId?: string | null };

/** totalTokens of a `sessions.changed` event for this session, or null when the event is about another one. */
export function tokensFromSessionEvent(
  event: { event: string; payload?: unknown },
  session: TokenSession,
): number | null {
  if (event.event !== "sessions.changed") {
    return null;
  }
  const payload = event.payload as Record<string, unknown> | null | undefined;
  const row = payload?.session as Record<string, unknown> | null | undefined;
  if (!row || typeof row !== "object") {
    return null;
  }
  const keys = [payload?.sessionKey, row.key].filter((v): v is string => typeof v === "string" && v.length > 0);
  const ids = [payload?.sessionId, row.sessionId].filter((v): v is string => typeof v === "string" && v.length > 0);
  const same =
    (session.key ? keys.includes(session.key) : false) || (session.sessionId ? ids.includes(session.sessionId) : false);
  if (!same) {
    return null;
  }
  const n = row.totalTokens;
  return typeof n === "number" && Number.isFinite(n) && n >= 0 ? n : null;
}

export type LiveTokens = { key: string; count: number; base: number | null | undefined };

/**
 * The count to show: the live one while it belongs to this session and the row passed in has not changed since it
 * arrived (a newer row, for example after a reload or a clear, wins).
 */
export function shownTokens(live: LiveTokens | null, key: string, rowTokens: number | null | undefined): number | null {
  const n = live && live.key === key && live.base === rowTokens ? live.count : rowTokens;
  return typeof n === "number" && Number.isFinite(n) && n > 0 ? n : null;
}
