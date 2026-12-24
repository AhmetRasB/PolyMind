// POLYMIND: turn the engine's raw English run errors into short, translated sentences.
import { ct, type ChatKey } from "./i18n.ts";

/** Number of real provider calls in a router summary (`all 2 attempt(s) failed`), or null when not stated. */
function attemptCount(lower: string): number | null {
  const m = /\ball (\d+) attempt\(s\) failed/u.exec(lower);
  return m ? Number(m[1]) : null;
}

/**
 * A 402 (Payment Required) answer: the model is not free on this account, so waiting does not help. Same test as the
 * server's `needs_payment` (crates/pm-ui-server/src/convert.rs), which sends `errorKind: "payment_required"`.
 */
export function needsPayment(lower: string): boolean {
  return (
    /\bhttp 402\b/u.test(lower) ||
    lower.includes("payment required") ||
    lower.includes("payment_required") ||
    lower.includes("credit balance is too low")
  );
}

/** How long until a rate-limited model is usable again, from the router's text ("usable again in about 45 seconds",
 *  "retry in 30s", "try again in 10.86s"), as a short translated duration. Null when the text does not say. */
export function rateLimitWait(lower: string): string | null {
  const about = /usable again in about (\d+) (second|minute|hour)s?\b/u.exec(lower);
  if (about) {
    const unit = about[2] === "second" ? "wait.seconds" : about[2] === "minute" ? "wait.minutes" : "wait.hours";
    return ct(unit, { n: Number(about[1]) });
  }
  const retry = /\b(?:retry|try again) in (\d+(?:\.\d+)?)\s*s(?:ec(?:ond)?s?)?\b/u.exec(lower);
  return retry ? ct("wait.seconds", { n: Math.ceil(Number(retry[1])) }) : null;
}

const FILTER_KEYS: Readonly<Record<string, ChatKey>> = {
  only: "filter.only",
  ignore: "filter.ignore",
  "free-only": "filter.freeOnly",
  capabilities: "filter.capabilities",
};

/** The routing filters the router blames ("Blocking routing filter: only, free-only."), in words. */
function blockingFilters(lower: string): string[] {
  const names = /blocking routing filter: ([^.]*)/u.exec(lower)?.[1] ?? "";
  return names.split(",").flatMap((n) => {
    const key = FILTER_KEYS[n.trim()];
    return key ? [ct(key)] : [];
  });
}

/** `Model error: rate limited: all 0 attempt(s) failed. Skipped 2 model(s) (no usable key ...)` etc. */
export function friendlyRunError(raw: string, model?: string, kind?: string): string {
  const text = raw.trim();
  if (!text) {
    return text;
  }
  // The server's own sentence for a rate limit (translate.rs limit_text), in this window's language: it names the
  // provider and the wait, so it is kept.
  if (/^(?:Busy|Meşgul): /u.test(text)) {
    return text;
  }
  const lower = text.toLowerCase();
  // The last model tried was only busy: waiting helps, whatever an earlier model of the same run answered.
  const busy = kind === "rate_limit" || /^(?:model error: )?rate limited: /u.test(lower);
  if (kind === "payment_required" || (!busy && needsPayment(lower))) {
    return model ? ct("err.notFreeNamed", { model }) : ct("err.notFree");
  }
  const preset = /preset '([^']{1,80})' not found/iu.exec(text);
  if (preset) {
    return ct("err.presetGone", { name: preset[1] ?? "" });
  }
  // "Skipped 1 model(s) (unknown provider: 1)": there is nothing to add a key for (a deleted endpoint, a typo). Newer
  // servers say so in words; older ones still end with "Add an API key".
  if (/provider is not set up in polymind/u.test(lower) || /skipped \d+ model\(s\) \(unknown provider: \d+\)/u.test(lower)) {
    return model ? ct("err.providerGoneNamed", { model }) : ct("err.providerGone");
  }
  // pm-router routing.rs: a model named by hand whose provider is off, or whose sign-in app is not on this computer
  if (lower.includes("that provider is switched off or its app is not installed")) {
    return ct("err.providerOff");
  }
  const attempts = attemptCount(lower);
  // When real calls were made, the skipped models (no key, cooling down) are not why the run failed: the answer must
  // come from the call errors, not from "no key is added".
  const nothingTried = attempts === null || attempts === 0;
  const missingKey =
    lower.includes("no usable key") ||
    lower.includes("no provider had usable credentials") ||
    lower.includes("stored key secret missing") ||
    lower.includes("add an api key");
  // Keys that exist but are parked after a rate limit mean "wait", not "add a key", even when other models of the
  // route had no key at all.
  const cooling = lower.includes("cooling down");
  if (missingKey && nothingTried && !cooling) {
    return model ? ct("err.noKeyNamed", { model }) : ct("err.noKey");
  }
  if (lower.includes("passed the routing filters")) {
    const filters = blockingFilters(lower);
    return filters.length > 0 ? ct("err.routingFilters", { filters: filters.join(", ") }) : ct("err.routing");
  }
  if (lower.includes("no usable model matches")) {
    const base = lower.includes('"local"') ? ct("err.noLocal") : ct("err.noModel");
    // pm-router routing.rs auto_left_out_hint: Auto skipped signed-in subscription apps or trial providers (S1-61).
    const hint = lower.includes("subscription apps are used by auto only")
      ? ct("err.autoSubscriptionHint")
      : lower.includes("trial providers are used by auto only")
        ? ct("err.autoTrialHint")
        : null;
    return hint ? `${base} ${hint}` : base;
  }
  if (lower.startsWith("model error") || attempts !== null) {
    if (/\bunauthorized\b|\binvalid[ _]api[ _]key\b|\b401\b/u.test(lower)) {
      return ct("err.auth");
    }
    if (/\brate[ -]limit|\b429\b/u.test(lower) || (nothingTried && cooling)) {
      return rateLimitedText(lower);
    }
  }
  if (kind === "rate_limit") {
    return rateLimitedText(lower);
  }
  return text;
}

function rateLimitedText(lower: string): string {
  const wait = rateLimitWait(lower);
  return wait ? ct("err.busyRetryIn", { wait }) : ct("err.rateLimited");
}
