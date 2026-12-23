// POLYMIND: Secrets form checks, kept apart from the page so they can be tested. They mirror the rules of
// `polymind.keys.add` (pm-ui-server polymind_accounts.rs) so the reader gets a translated message before the call, and
// they stop "Add" from silently overwriting an existing key that has the same name.

import { nameProblem } from "../../lib/name-rule.ts";

export type SecretFormInput = {
  mode: "add" | "replace";
  provider: string;
  label: string;
  value: string;
  /** Labels the chosen provider already has. */
  existingLabels: readonly string[];
};

export type SecretFormError =
  | "dlgPickProvider"
  | "dlgValuePh"
  | "dlgValueSpace"
  | "dlgValueLong"
  | "dlgValueChars"
  | "dlgLabelBad"
  | "dlgLabelTaken"
  | "dlgReplaceGone";

/** Most characters in the name of a key (auth.rs KEY_LABEL_MAX). */
const LABEL_MAX_CHARS = 40;
/** For `maxlength`, which counts UTF-16 units: an emoji takes two, so the field lets more in and the check decides. */
export const LABEL_MAX_UNITS = 2 * LABEL_MAX_CHARS;
/** The server's limit is in UTF-8 bytes (Rust `str::len`), not UTF-16 code units. */
const MAX_KEY_BYTES = 4096;
/** Rust `char::is_whitespace` also counts U+0085 (NEL), which JavaScript's `\s` does not. */
const KEY_SPACE_RE = /[\s\u0085]/;
/** Invisible format characters that pasting from web pages brings along (zero-width space / joiners, word joiner, BOM,
 * soft hyphen). No provider key contains them, and neither `\s` nor Rust's `is_whitespace` matches them. */
const INVISIBLE_RE = /[\u00ad\u200b-\u200d\u2060\ufeff]/g;
/** API keys are printable ASCII. */
const KEY_CHARS_RE = /^[\x21-\x7e]+$/;

function utf8Length(text: string): number {
  return new TextEncoder().encode(text).length;
}

/** The value that is sent: trimmed, with the invisible characters a paste may carry removed. */
export function cleanSecretValue(value: string): string {
  return value.replace(INVISIBLE_RE, "").trim();
}

export type ApiKeyProblem = "dlgValuePh" | "dlgValueSpace" | "dlgValueLong" | "dlgValueChars";

/** Why `value` (after `cleanSecretValue`) cannot be an API key, null when it can. Shared with the setup wizard. */
export function apiKeyProblem(value: string): ApiKeyProblem | null {
  const key = cleanSecretValue(value);
  if (!key) {
    return "dlgValuePh";
  }
  if (KEY_SPACE_RE.test(key)) {
    return "dlgValueSpace";
  }
  if (utf8Length(key) > MAX_KEY_BYTES) {
    return "dlgValueLong";
  }
  if (!KEY_CHARS_RE.test(key)) {
    return "dlgValueChars";
  }
  return null;
}

/**
 * Whether a typed key name (not blank) breaks the shared name rule or is the reserved "env" (environment-variable keys)
 * in any letter case. Shared with the "Add key" form on the Accounts page.
 */
export function badKeyLabel(label: string): boolean {
  return label.toLowerCase() === "env" || nameProblem(label, LABEL_MAX_CHARS) !== null;
}

export function validateSecretForm(input: SecretFormInput): SecretFormError | null {
  if (!input.provider) {
    return "dlgPickProvider";
  }
  const keyProblem = apiKeyProblem(input.value);
  if (keyProblem) {
    return keyProblem;
  }
  const label = input.label.trim();
  if (input.mode === "replace") {
    // The key was deleted (in another window) after the dialog opened: saving would silently create it again.
    return label && !input.existingLabels.includes(label) ? "dlgReplaceGone" : null;
  }
  if (label) {
    if (badKeyLabel(label)) {
      return "dlgLabelBad";
    }
    if (input.existingLabels.includes(label)) {
      return "dlgLabelTaken";
    }
  }
  return null;
}

export type ServerErrorKey = SecretFormError | "dlgCliProvider" | "offline" | "keyGone";

/**
 * Maps the stable detail codes of `polymind.secrets.set` / `polymind.keys.add` (auth.rs key_problem,
 * polymind_accounts.rs) to the page's own (translated) message keys. Preferred over `knownServerError`: a code does not
 * depend on the language the server wrote its text in.
 */
export function knownServerCode(code: string | null, mode: "add" | "replace" | null = null): ServerErrorKey | null {
  switch (code) {
    case "key_exists":
      return "dlgLabelTaken";
    case "key_label_invalid":
      return "dlgLabelBad";
    case "key_empty":
      return "dlgValuePh";
    case "key_has_spaces":
      return "dlgValueSpace";
    case "key_too_long":
      return "dlgValueLong";
    case "key_invisible_chars":
    case "key_not_ascii":
      return "dlgValueChars";
    case "not_found":
      return mode === "replace" ? "dlgReplaceGone" : "keyGone";
    default:
      return null;
  }
}

/**
 * Maps the English refusals of `polymind.keys.add` / `.remove` and of the connection to the page's own (translated)
 * message keys, so a refusal the local checks could not foresee still reads in the reader's language. Unknown text
 * returns null and is shown as is.
 */
export function knownServerError(text: string): ServerErrorKey | null {
  const t = text.toLowerCase();
  if (t.includes("does not look like an api key")) {
    return "dlgValueSpace";
  }
  if (t.includes("cli providers use their own sign-in")) {
    return "dlgCliProvider";
  }
  if (t.includes("apikey required")) {
    return "dlgValuePh";
  }
  if (t.includes("not connected") || t.includes("gateway closed") || t.includes("socket closed")) {
    return "offline";
  }
  if (t.startsWith("not found: key") || t.includes("not found: key '")) {
    return "keyGone";
  }
  return null;
}

/** Drops the stored test result of `provider`, returning the same object when there is none. */
export function withoutResult<T>(results: Record<string, T>, provider: string): Record<string, T> {
  if (!(provider in results)) {
    return results;
  }
  const { [provider]: _gone, ...rest } = results;
  return rest;
}

/** Does `listing` still hold the key `label` of `provider`? (Used to close dialogs whose key was deleted elsewhere.) */
export function hasKey(listing: { providers: { provider: string; keys: { label: string }[] }[] } | null, provider: string, label: string): boolean {
  if (!listing) {
    return true; // nothing loaded yet: no evidence that it is gone
  }
  return listing.providers.some((p) => p.provider === provider && p.keys.some((k) => k.label === label));
}

/**
 * Params of `polymind.secrets.set`. "Add" sends `isNew: true`, so the server refuses a name that is already taken
 * (key_exists) instead of silently replacing that key; "Replace" sends `replace: true`, so a key deleted in another
 * window is not brought back (not_found).
 */
export function secretSetParams(mode: "add" | "replace", provider: string, label: string, apiKey: string) {
  const name = label.trim();
  return {
    provider,
    apiKey,
    ...(name ? { label: name } : {}),
    ...(mode === "add" ? { isNew: true } : name ? { replace: true } : {}),
  };
}
