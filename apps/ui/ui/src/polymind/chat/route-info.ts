// POLYMIND: which model answered, when the server reports that the requested one was skipped (`polymindRoute` on an
// assistant message: {requested, answered, reasonCode, reason, message}; the message is already in the UI language).
export type RouteInfo = { answered: string; message: string };

function routeOf(message: unknown): RouteInfo | null {
  const route = (message as { polymindRoute?: unknown } | null)?.polymindRoute as
    | { answered?: unknown; message?: unknown }
    | undefined;
  const answered = typeof route?.answered === "string" ? route.answered.trim() : "";
  if (!answered) {
    return null;
  }
  return { answered, message: typeof route?.message === "string" ? route.message : "" };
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
