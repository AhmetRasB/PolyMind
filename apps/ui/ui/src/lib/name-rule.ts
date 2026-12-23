// POLYMIND: one rule for names people type (devices, phones, channels, secrets, account labels) (S2-18). The same
// characters are refused as on the desktop service and the relay: control characters, bidi overrides and isolates
// ("\u202Eenohp" shows as "phone") and invisible spaces that make one name look like another. Emoji joiners
// (U+200D) and every Unicode letter ("kişisel", "Çalışma masası") are allowed. Length counts characters, not
// UTF-16 units.

// eslint-disable-next-line no-control-regex, no-misleading-character-class
const REFUSED_NAME_CHARS = /[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069\u200b\u200e\u200f\u061c\ufeff]/u;

export type NameProblem = "empty" | "long" | "invalid";

/** What is wrong with a typed name after trimming, or null when it may be saved. */
export function nameProblem(raw: string, maxChars: number): NameProblem | null {
  const name = raw.trim();
  if (name === "") {
    return "empty";
  }
  if (Array.from(name).length > maxChars) {
    return "long";
  }
  return REFUSED_NAME_CHARS.test(name) ? "invalid" : null;
}
