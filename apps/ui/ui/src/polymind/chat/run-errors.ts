// POLYMIND: turn the engine's raw English run errors into short, translated sentences.
import { ct } from "./i18n.ts";

/** `Model error: rate limited: all 0 attempt(s) failed. Skipped 2 model(s) (no usable key ...)` etc. */
export function friendlyRunError(raw: string, model?: string): string {
  const text = raw.trim();
  if (!text) {
    return text;
  }
  const lower = text.toLowerCase();
  const missingKey =
    lower.includes("no usable key") ||
    lower.includes("no provider had usable credentials") ||
    lower.includes("stored key secret missing") ||
    lower.includes("add an api key");
  if (missingKey) {
    return model ? ct("err.noKeyNamed", { model }) : ct("err.noKey");
  }
  if (lower.includes("passed the routing filters")) {
    return ct("err.routing");
  }
  if (lower.includes("no usable model matches")) {
    return lower.includes('"local"') ? ct("err.noLocal") : ct("err.noModel");
  }
  if (lower.startsWith("model error") || lower.includes("attempt(s) failed")) {
    if (lower.includes("unauthorized") || lower.includes("invalid api key") || lower.includes("401")) {
      return ct("err.auth");
    }
    if (lower.includes("rate limit") || lower.includes("429") || lower.includes("cooling down")) {
      return ct("err.rateLimited");
    }
  }
  return text;
}
