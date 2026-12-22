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
const MAX_KEY_LEN = 4096;

export function validateSecretForm(input: SecretFormInput): SecretFormError | null {
  if (!input.provider) {
    return "dlgPickProvider";
  }
  const key = input.value.trim();
  if (!key) {
    return "dlgValuePh";
  }
  if (key.length > MAX_KEY_LEN || /\s/.test(key)) {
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

/** Drops the stored test result of `provider`, returning the same object when there is none. */
export function withoutResult<T>(results: Record<string, T>, provider: string): Record<string, T> {
  if (!(provider in results)) {
    return results;
  }
  const { [provider]: _gone, ...rest } = results;
  return rest;
}
