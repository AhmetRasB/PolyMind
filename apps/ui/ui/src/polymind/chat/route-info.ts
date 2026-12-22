// POLYMIND: which model answered, when the server reports that the requested one was skipped (`polymindRoute` on an
// assistant message or run: {requested, answered, reasonCode, reason, message}). The server writes `reason` and
// `message` in its own language; the UI rebuilds them from `reasonCode` so they follow the UI language, and uses the
// server text only for a code it does not know.
import { ct, type ChatKey } from "./i18n.ts";
import { displayModelRef } from "./titles.ts";

export const ROUTE_REASON_CODES = [
  "rate_limit",
  "cooling_down",
  "no_key",
  "auth",
  "model_unavailable",
  "network",
  "server_error",
  "unsupported",
  "unavailable",
] as const;
export type RouteReasonCode = (typeof ROUTE_REASON_CODES)[number];

export type RouteInfo = {
  answered: string;
  requested: string;
  reasonCode: RouteReasonCode | null;
  /** Server text, used when the code is unknown. */
  reason: string;
  message: string;
};

const str = (v: unknown) => (typeof v === "string" ? v.trim() : "");

function knownCode(code: string): RouteReasonCode | null {
  return (ROUTE_REASON_CODES as readonly string[]).includes(code) ? (code as RouteReasonCode) : null;
}

export function routeOf(message: unknown): RouteInfo | null {
  const route = (message as { polymindRoute?: unknown } | null)?.polymindRoute as Record<string, unknown> | undefined;
  const answered = str(route?.answered);
  if (!answered) {
    return null;
  }
  return {
    answered,
    requested: str(route?.requested),
    reasonCode: knownCode(str(route?.reasonCode)),
    reason: str(route?.reason),
    message: str(route?.message),
  };
}

/** The route of the last assistant message of a group that names one (null when every answer came from the request). */
export function groupRoute(messages: readonly { message: unknown }[]): RouteInfo | null {
  for (let i = messages.length - 1; i >= 0; i--) {
    const r = routeOf(messages[i]!.message);
    if (r) {
      return r;
    }
  }
  return null;
}

/** Visible note: "Answered by b/y · rate limited" in the UI language. */
export function routeNoteText(route: RouteInfo): string {
  const head = ct("route.answeredBy", { model: displayModelRef(route.answered) });
  const short = route.reasonCode ? ct(`route.short.${route.reasonCode}` as ChatKey) : "";
  return short ? `${head} · ${short}` : head;
}

/** Tooltip: the whole reason ("a/x was skipped because it hit a rate limit or its quota."). */
export function routeNoteTitle(route: RouteInfo): string {
  if (route.reasonCode && route.requested) {
    return ct("route.skipped", {
      requested: displayModelRef(route.requested),
      reason: ct(`route.why.${route.reasonCode}` as ChatKey),
    });
  }
  return route.message || route.reason;
}
