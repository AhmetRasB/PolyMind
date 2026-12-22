// POLYMIND: pure helpers for the Accounts & models page (no Solid, no i18n: easy to test).

/** Sentences that talk about money: amounts, credits, balances, cards, billing. Polymind does not feature billing. */
const MONEY =
  /[$€£]\s?\d|\d\s?(?:usd|eur|dollars?|euros?)\b|\b(?:usd|eur)\b|\bcredits?\b|\bbalance\b|\bpurchase[sd]?\b|\bpayments?\b|\bbill(?:ed|ing|s)?\b|\bcards?\b|\bpay[- ]as[- ]you[- ]go\b|\bpay per use\b|\bpaid plans?\b|\bprepaid\b|\btop[- ]?ups?\b|\bHTTP\s*40[0-9]\b|\d\s?\$|kredi|bakiye|ödeme|fatura|\bkart|ücretli|kullandıkça öde/i;

/**
 * Remove the sentences of a provider description that mention money, so the card shows what the provider is for
 * and not what it costs. Returns null when nothing is left.
 */
export function sanitizeDescription(text: string | null | undefined): string | null {
  if (!text) {
    return null;
  }
  const parts = text
    .split(/(?<=[.;!?])\s+|\s+[—–]\s+/)
    .map((s) => s.trim().replace(/\bPaid API key\b/i, "API key"))
    .filter(Boolean);
  const kept = parts.filter((s) => !MONEY.test(s));
  return kept.length === 0 ? null : joinSentences(kept, "en");
}

/** Joins kept sentences; one that now follows a full stop (its predecessor was dropped) starts with a capital. */
export function joinSentences(parts: string[], locale: string): string | null {
  const out: string[] = [];
  for (const part of parts) {
    const prev = out[out.length - 1];
    out.push(prev !== undefined && /[.!?]$/.test(prev) ? part.charAt(0).toLocaleUpperCase(locale) + part.slice(1) : part);
  }
  return tidyEnd(out.join(" "));
}

/** A sentence cut at a semicolon (its second half was dropped) ends with a full stop instead. */
export function tidyEnd(text: string): string | null {
  const out = text.trim().replace(/;$/, ".");
  return out.length > 0 ? out : null;
}

/** The "Free tier" note: drop a duplicated "Free tier:" prefix (the label is added by the UI) and any money talk. */
export function cleanFreeTierNote(note: string | null | undefined): string | null {
  const stripped = (note ?? "").replace(/^\s*(?:free tier\s*[:\-–]\s*)+/i, "");
  return sanitizeDescription(stripped);
}

export type CliLike = { installed: boolean; loggedIn: boolean | null } | undefined;
export type ProviderLike = {
  enabled: boolean;
  health: string;
  auth: "api_key" | "none" | "cli_login";
  keys: { cooldownUntil: number | null; enabled: boolean }[];
};
export type StatusKey =
  | "off"
  | "cooling"
  | "working"
  | "rejected"
  | "rate_limited"
  | "down"
  | "no_key"
  | "not_installed"
  | "key_saved"
  | "needs_sign_in"
  | "signed_in"
  | "sign_in_unknown"
  | "ready";

/** When every enabled key is cooling down: the earliest moment one comes back. A disabled key never counts. */
export function coolingUntil(p: ProviderLike, now = Date.now()): number | null {
  const enabled = p.keys.filter((k) => k.enabled);
  const active = enabled.filter((k) => k.cooldownUntil && k.cooldownUntil > now);
  return active.length > 0 && active.length === enabled.length ? Math.min(...active.map((k) => k.cooldownUntil as number)) : null;
}

/**
 * Keys the user can reorder (environment keys are fixed) and the new order after moving `label` one step.
 * Returns null when the move is not possible (unknown key, environment key, already at the edge).
 */
export function movedKeyOrder(keys: { label: string; fromEnv: boolean }[], label: string, dir: -1 | 1): string[] | null {
  const order = keys.filter((k) => !k.fromEnv).map((k) => k.label);
  const i = order.indexOf(label);
  const j = i + dir;
  if (i < 0 || j < 0 || j >= order.length) {
    return null;
  }
  [order[i], order[j]] = [order[j]!, order[i]!];
  return order;
}

/**
 * One status for the list row. A CLI provider takes it from the same detection the opened panel shows
 * (installed / signed in), so the row and the panel can never disagree.
 */
export function providerStatus(p: ProviderLike, cli: CliLike, now = Date.now()): StatusKey {
  if (!p.enabled && p.health !== "no_key" && p.health !== "not_installed") {
    return "off";
  }
  if (p.auth === "cli_login") {
    if (!cli) {
      return "sign_in_unknown";
    }
    if (!cli.installed) {
      return "not_installed";
    }
    if (cli.loggedIn === false) {
      return "needs_sign_in";
    }
  }
  if (coolingUntil(p, now)) {
    return "cooling";
  }
  switch (p.health) {
    case "ok":
      return p.auth === "cli_login" ? (cli?.loggedIn === true ? "signed_in" : "sign_in_unknown") : "working";
    case "auth_error":
      return "rejected";
    case "rate_limited":
      return "rate_limited";
    case "down":
      return "down";
    case "no_key":
      return "no_key";
    case "not_installed":
      return "not_installed";
    default:
      break;
  }
  if (p.auth === "api_key") {
    return p.keys.length > 0 ? "key_saved" : "no_key";
  }
  if (p.auth === "cli_login") {
    return cli?.loggedIn === true ? "signed_in" : "sign_in_unknown";
  }
  return "ready";
}

/** Failed "Test connection": the server's message, else a meaningful fallback (never a bare "?"). */
export function testFailureText(error: string | null | undefined, fallback: string): string {
  const e = (error ?? "").trim();
  return e && e !== "?" ? e : fallback;
}

export type RoutingLike = {
  sort: string;
  order: string[];
  only: string[];
  ignore: string[];
  allowFallbacks: boolean;
  requireCapabilities: boolean;
  maxPriceInput: number | null;
  maxPriceOutput: number | null;
  freeOnly: boolean;
};

export function sameRouting(a: RoutingLike | null | undefined, b: RoutingLike | null | undefined): boolean {
  if (!a || !b) {
    return a === b;
  }
  const list = (x: string[], y: string[]) => x.length === y.length && x.every((v, i) => v === y[i]);
  return (
    a.sort === b.sort &&
    a.allowFallbacks === b.allowFallbacks &&
    a.requireCapabilities === b.requireCapabilities &&
    a.freeOnly === b.freeOnly &&
    a.maxPriceInput === b.maxPriceInput &&
    a.maxPriceOutput === b.maxPriceOutput &&
    list(a.order, b.order) &&
    list(a.only, b.only) &&
    list(a.ignore, b.ignore)
  );
}

/** Does this provider need a key at all? Key-less providers show "No key needed" instead of "Get a key". */
export function needsKey(p: { auth: "api_key" | "none" | "cli_login" }): boolean {
  return p.auth === "api_key";
}

/**
 * A model is offered as a default only when it can actually run now: its provider is set up and, for a command line
 * tool, the tool is installed and not known to be signed out.
 */
/** The ref an alias resolves to, or null when that model cannot run now (its provider is not set up): "no usable target". */
export function usableResolved(
  ref: string | null,
  models: { ref: string; usable: boolean; provider: string; kind: string }[] | null | undefined,
  clis: { provider: string; installed: boolean; loggedIn: boolean | null }[] | null | undefined,
): string | null {
  if (!ref) {
    return null;
  }
  const m = models?.find((x) => x.ref === ref);
  return m && !modelPickable(m, clis) ? null : ref;
}

export function modelPickable(m: { usable: boolean; provider: string; kind: string }, clis: { provider: string; installed: boolean; loggedIn: boolean | null }[] | null | undefined): boolean {
  if (!m.usable) {
    return false;
  }
  if (m.kind !== "subscription") {
    return true;
  }
  const cli = clis?.find((c) => c.provider === m.provider);
  return cli ? cli.installed && cli.loggedIn !== false : true;
}
