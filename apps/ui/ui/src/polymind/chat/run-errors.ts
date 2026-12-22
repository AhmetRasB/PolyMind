// POLYMIND: turn the engine's raw English run errors into short, translated sentences.
import { ct } from "./i18n.ts";

/** Number of real provider calls in a router summary (`all 2 attempt(s) failed`), or null when not stated. */
function attemptCount(lower: string): number | null {
  const m = /\ball (\d+) attempt\(s\) failed/u.exec(lower);
  return m ? Number(m[1]) : null;
}

/** `Model error: rate limited: all 0 attempt(s) failed. Skipped 2 model(s) (no usable key ...)` etc. */
export function friendlyRunError(raw: string, model?: string): string {
  const text = raw.trim();
  if (!text) {
    return text;
  }
  const lower = text.toLowerCase();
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
    return ct("err.routing");
  }
  if (lower.includes("no usable model matches")) {
    return lower.includes('"local"') ? ct("err.noLocal") : ct("err.noModel");
  }
  if (lower.startsWith("model error") || attempts !== null) {
    if (/\bunauthorized\b|\binvalid[ _]api[ _]key\b|\b401\b/u.test(lower)) {
      return ct("err.auth");
    }
    if (/\brate[ -]limit|\b429\b/u.test(lower) || (nothingTried && cooling)) {
      return ct("err.rateLimited");
    }
  }
  return text;
}
