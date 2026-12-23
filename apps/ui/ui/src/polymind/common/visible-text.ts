// POLYMIND: names, commands and addresses that come from a pasted config, a plugin or a repository, shown so that what
// the user reads is what will be used. Same escapes as the server (polymind_studio.rs `visible`).

/** Controls, zero-width marks and bidi overrides: they hide text or change the order it is drawn in. */
const HIDDEN = /[\p{Cc}\u061c\u180e\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff\u{e0000}-\u{e007f}]/gu;

/** `text` with every hidden or reordering character written out, e.g. `\\u{202E}`; a line break is `\\n`. */
export function visibleText(text: string): string {
  return text.replace(HIDDEN, (c) => {
    if (c === "\n") {
      return "\\n";
    }
    if (c === "\r") {
      return "\\r";
    }
    if (c === "\t") {
      return "\\t";
    }
    return `\\u{${(c.codePointAt(0) ?? 0).toString(16).toUpperCase()}}`;
  });
}
