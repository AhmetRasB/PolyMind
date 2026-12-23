// POLYMIND: one rule for names people type (devices, phones, channels, secrets, account labels) (S2-18), the same as
// `crates/pm-remote-proto/src/names.rs`. Refused are control characters, bidi overrides and isolates ("\u202Eenohp"
// shows as "phone"), and characters that cannot be seen, because they make a name look empty or the same as another
// one. Every Unicode letter ("kişisel", "Çalışma masası") is allowed. Joiners and the emoji mark are allowed only
// where they change what is shown. Length counts characters, not UTF-16 units.

// Written as escapes on purpose: none of these can be seen in an editor.
const REFUSED_NAME_CHARS =
  // eslint-disable-next-line no-control-regex, no-misleading-character-class
  /[\u0000-\u001f\u007f-\u009f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u2800\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff9-\ufffb\u{e0000}-\u{e0fff}]/u;
/** U+200D between two emoji parts ("woman" + joiner + "laptop"). */
const EMOJI_JOINER = /(\p{Extended_Pictographic}[\ufe0f\u{1f3fb}-\u{1f3ff}]*)\u200d(?=\p{Extended_Pictographic})/gu;
/** The "show as emoji" or "show as text" mark after a symbol, and in a keycap ("1" + mark + U+20E3). */
const EMOJI_STYLE = /([\p{Extended_Pictographic}\u{1f3fb}-\u{1f3ff}])[\ufe0e\ufe0f]|([0-9#*])\ufe0f(?=\u20e3)/gu;
/** U+200C between letters of the scripts that need it, Arabic to Sinhala (normal Persian spelling). */
const NON_JOINER = /([\u0620-\u0dff])\u200c(?=[\u0620-\u0dff])/gu;
const VISIBLE = /[\p{L}\p{N}\p{P}\p{S}]/u;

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
  const plain = name
    .replace(EMOJI_JOINER, "$1")
    .replace(EMOJI_STYLE, "$1$2")
    .replace(NON_JOINER, "$1");
  return REFUSED_NAME_CHARS.test(plain) || !VISIBLE.test(plain) ? "invalid" : null;
}
