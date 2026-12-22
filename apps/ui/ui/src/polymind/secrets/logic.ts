// POLYMIND: Secrets form checks, kept apart from the page so they can be tested. They mirror the rules of
// `polymind.keys.add` (pm-ui-server polymind_accounts.rs) so the reader gets a translated message before the call, and
// they stop "Add" from silently overwriting an existing key that has the same name.

export type SecretFormInput = {
  mode: "add" | "replace";
  provider: string;
  label: string;
  value: string;
  /** Labels the chosen provider already has. */
  existingLabels: readonly string[];
};

export type SecretFormError = "dlgPickProvider" | "dlgValuePh" | "dlgValueBad" | "dlgLabelBad" | "dlgLabelTaken";

const LABEL_RE = /^[A-Za-z0-9 ._-]{1,40}$/;
/** The server's limit is in UTF-8 bytes (Rust `str::len`), not UTF-16 code units. */
const MAX_KEY_BYTES = 4096;
/** Rust `char::is_whitespace` also counts U+0085 (NEL), which JavaScript's `\s` does not. */
const KEY_SPACE_RE = /[\s\u0085]/;

function utf8Length(text: string): number {
  return new TextEncoder().encode(text).length;
}

export function validateSecretForm(input: SecretFormInput): SecretFormError | null {
  if (!input.provider) {
    return "dlgPickProvider";
  }
  const key = input.value.trim();
  if (!key) {
    return "dlgValuePh";
  }
  if (KEY_SPACE_RE.test(key) || utf8Length(key) > MAX_KEY_BYTES) {
    return "dlgValueBad";
  }
  const label = input.label.trim();
  if (label) {
    if (label === "env" || !LABEL_RE.test(label)) {
      return "dlgLabelBad";
    }
    if (input.mode === "add" && input.existingLabels.includes(label)) {
      return "dlgLabelTaken";
    }
  }
  return null;
}

/**
 * Maps the English refusals of `polymind.keys.add` to the page's own (translated) message keys, so a refusal the
 * local checks could not foresee still reads in the reader's language. Unknown text returns null and is shown as is.
 */
export function knownServerError(text: string): SecretFormError | "dlgCliProvider" | null {
  const t = text.toLowerCase();
  if (t.includes("does not look like an api key")) {
    return "dlgValueBad";
  }
  if (t.includes("label may use letters")) {
    return "dlgLabelBad";
  }
  if (t.includes("cli providers use their own sign-in")) {
    return "dlgCliProvider";
  }
  if (t.includes("apikey required")) {
    return "dlgValuePh";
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
