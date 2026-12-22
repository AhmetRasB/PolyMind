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
  "payment_required",
  "context_too_long",
] as const;
export type RouteReasonCode = (typeof ROUTE_REASON_CODES)[number];

/** One switch of a run: `from` was skipped and `to` was tried next. */
export type RouteHop = {
  from: string;
  to: string;
  reasonCode: RouteReasonCode | null;
  /** Server text, used when the code is unknown. */
  reason: string;
};

export type RouteInfo = {
  answered: string;
  requested: string;
  reasonCode: RouteReasonCode | null;
  /** Server text, used when the code is unknown. */
  reason: string;
  message: string;
  /** How many models were skipped before `answered` (at least 1). */
  fallbacks: number;
  /** Each switch with its own reason, oldest first (empty for an older route note). */
  hops: RouteHop[];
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
  const hops: RouteHop[] = Array.isArray(route?.hops)
    ? (route.hops as unknown[]).flatMap((h) => {
        const hop = h as Record<string, unknown> | null;
        const from = str(hop?.from);
        const to = str(hop?.to);
        return from && to ? [{ from, to, reasonCode: knownCode(str(hop?.reasonCode)), reason: str(hop?.reason) }] : [];
      })
    : [];
  const count = route?.fallbacks;
  const fallbacks = Math.max(
    1,
    hops.length,
    typeof count === "number" && Number.isFinite(count) ? Math.floor(count) : 0,
  );
  return {
    answered,
    requested: str(route?.requested),
    reasonCode: knownCode(str(route?.reasonCode)),
    reason: str(route?.reason),
    message: str(route?.message),
    fallbacks,
    hops,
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

/**
 * Visible note in the UI language: "Answered by b/y · rate limited" for one switch, "Answered by c/z after 2
 * fallbacks" for several (each reason is in the tooltip).
 */
export function routeNoteText(route: RouteInfo): string {
  if (route.fallbacks > 1) {
    return ct("route.after.many", { model: displayModelRef(route.answered), count: route.fallbacks });
  }
  const head = ct("route.answeredBy", { model: displayModelRef(route.answered) });
  const short = route.reasonCode ? ct(`route.short.${route.reasonCode}` as ChatKey) : "";
  return short ? `${head} · ${short}` : head;
}

function hopLine(from: string, code: RouteReasonCode | null, serverReason: string): string {
  const reason = code ? ct(`route.why.${code}` as ChatKey) : serverReason || ct("route.why.unavailable");
  return ct("route.skipped", { requested: displayModelRef(from), reason });
}

/**
 * Tooltip: the whole reason ("a/x was skipped because it hit a rate limit or its quota."); with several switches,
 * the count and one line per skipped model.
 */
export function routeNoteTitle(route: RouteInfo): string {
  if (route.fallbacks > 1 && route.hops.length > 1) {
    return [
      ct("route.after.many", { model: displayModelRef(route.answered), count: route.fallbacks }),
      ...route.hops.map((h) => hopLine(h.from, h.reasonCode, h.reason)),
    ].join("\n");
  }
  if (route.reasonCode && route.requested) {
    return ct("route.skipped", {
      requested: displayModelRef(route.requested),
      reason: ct(`route.why.${route.reasonCode}` as ChatKey),
    });
  }
  return route.message || route.reason;
}
