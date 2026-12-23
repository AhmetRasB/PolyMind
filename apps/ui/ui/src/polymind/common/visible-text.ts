// POLYMIND: names, commands and addresses that come from a pasted config, a plugin or a repository, shown so that what
// the user reads is what will be used. Same escapes as the server (pm-mcp config.rs `escape_hidden`), and the same
// characters as the name rule: controls, zero-width marks, fillers and bidi overrides hide text or change its order.
import { isHiddenChar } from "../../lib/name-rule.ts";

/** A symbol the "show as emoji" mark (U+FE0F) belongs to. */
const TAKES_EMOJI_MARK = /^[\p{Extended_Pictographic}\u{1f3fb}-\u{1f3ff}]$/u;

function escaped(c: string): string {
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
}

/** `text` with every hidden or reordering character written out, e.g. `\\u{202E}`; a line break is `\\n`. */
export function visibleText(text: string): string {
  const chars = Array.from(text);
  return chars
    .map((c, i) => {
      const prev = chars[i - 1] ?? "";
      const emojiMark = c === "\ufe0f" && (TAKES_EMOJI_MARK.test(prev) || (/^[0-9#*]$/u.test(prev) && chars[i + 1] === "\u20e3"));
      return isHiddenChar(c) && !emojiMark ? escaped(c) : c;
    })
    .join("");
}
