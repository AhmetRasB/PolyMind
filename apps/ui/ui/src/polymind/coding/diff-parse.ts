// Pure unified-diff parsing for the coding screens (approvals, checkpoints). Rendering lives in diff-view.tsx.
import type { DiffLine, DiffStat } from "../../lib/chat/tool-call-diff.ts";

export type ParsedFileDiff = {
  path: string;
  oldPath?: string;
  lines: DiffLine[];
  stat: DiffStat;
  /** The text ended with the server's truncation marker. */
  truncated: boolean;
};

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/;
const TRUNCATION = /^\.\.\. \[diff truncated\]\s*$/;

/** Cheap check used to decide between the diff view and plain text (approval details can be anything). */
export function looksLikeUnifiedDiff(text: string | null | undefined): boolean {
  if (!text) {
    return false;
  }
  return /^(--- .+\n\+\+\+ .+\n@@ |@@ -\d)/m.test(text) || /^diff --git /m.test(text);
}

/** git writes a path with unusual characters in C quotes ("a/caf\303\251.txt", "a/tab\there"): read it back as
 *  plain UTF-8 text. Unquoted text is returned as it is. */
function unquoteGitPath(text: string): string {
  if (text.length < 2 || !text.startsWith('"') || !text.endsWith('"')) {
    return text;
  }
  const bytes: number[] = [];
  const named: Record<string, number> = { a: 7, b: 8, t: 9, n: 10, v: 11, f: 12, r: 13, '"': 34, "\\": 92 };
  const encoder = new TextEncoder();
  // by code point, so a character outside the BMP is encoded whole
  const chars = Array.from(text.slice(1, -1));
  for (let i = 0; i < chars.length; i++) {
    const ch = chars[i] ?? "";
    if (ch !== "\\") {
      bytes.push(...encoder.encode(ch));
      continue;
    }
    const next = chars[i + 1] ?? "";
    const octal = /^[0-7]{3}/.exec(chars.slice(i + 1, i + 4).join(""));
    if (octal) {
      bytes.push(parseInt(octal[0], 8) & 0xff);
      i += 3;
    } else if (next in named) {
      bytes.push(named[next] ?? 0);
      i += 1;
    } else {
      bytes.push(92);
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

function stripPrefix(path: string): string {
  // "--- a/x\t2024-01-01 ..." (diff -u adds a date after a tab); a quoted path keeps its own escaped tabs
  const trimmed = path.trim();
  const clean = trimmed.startsWith('"') ? unquoteGitPath(trimmed.replace(/("(?:[^"\\]|\\.)*")\t.*$/, "$1")) : trimmed.replace(/\t.*$/, "");
  return clean.replace(/^[ab]\//, "");
}

/** The two paths of a "diff --git a/x b/y" line, quoted or not. */
function gitHeaderPaths(rest: string): { old?: string; path: string } {
  const quoted = /^("(?:[^"\\]|\\.)*"|\S+) ("(?:[^"\\]|\\.)*")$/.exec(rest) ?? /^("(?:[^"\\]|\\.)*") (\S.*)$/.exec(rest);
  if (quoted && (quoted[1]?.startsWith('"') || quoted[2]?.startsWith('"'))) {
    return { old: stripPrefix(quoted[1] ?? ""), path: stripPrefix(quoted[2] ?? "") };
  }
  const plain = /^a\/(.+?) b\/(.+)$/.exec(rest);
  return plain ? { old: plain[1], path: plain[2] ?? rest } : { path: rest };
}

/** Parse `git diff` / `diff -u` text (one or more files) into the lines `DiffBlock` renders. */
export function parseUnifiedDiff(text: string): ParsedFileDiff[] {
  const files: ParsedFileDiff[] = [];
  const last = (): ParsedFileDiff | undefined => files[files.length - 1];
  let oldNo = 0;
  let newNo = 0;
  let oldLeft = 0;
  let newLeft = 0;
  let inHunk = false;
  let pendingOld: string | undefined;
  const open = (path: string, oldPath?: string): ParsedFileDiff => {
    const file: ParsedFileDiff = {
      path,
      oldPath: oldPath && oldPath !== path ? oldPath : undefined,
      lines: [],
      stat: { added: 0, removed: 0 },
      truncated: false,
    };
    files.push(file);
    inHunk = false;
    return file;
  };
  const rows = text.replace(/\r\n/g, "\n").split("\n");
  for (let index = 0; index < rows.length; index++) {
    const raw = rows[index] ?? "";
    if (TRUNCATION.test(raw)) {
      const file = last();
      if (file) {
        file.truncated = true;
        file.lines.push({ kind: "skip", text: "" });
      }
      continue;
    }
    if (raw.startsWith("diff --git ")) {
      const header = gitHeaderPaths(raw.slice(11));
      open(header.path, header.old);
      pendingOld = undefined;
      continue;
    }
    // a hunk whose line counts are wrong (hand-written or model-written diffs) would swallow the next file's
    // "--- / +++ / @@" header as changed lines. When the counts say exactly those two lines are left, they really
    // are a deleted "-- x" and an added "++ y"; otherwise a full header starts a new file.
    if (
      inHunk &&
      !(oldLeft === 1 && newLeft === 1) &&
      raw.startsWith("--- ") &&
      rows[index + 1]?.startsWith("+++ ") &&
      HUNK.test(rows[index + 2] ?? "")
    ) {
      inHunk = false;
    }
    if (!inHunk && raw.startsWith("--- ")) {
      pendingOld = stripPrefix(raw.slice(4));
      continue;
    }
    if (!inHunk && raw.startsWith("+++ ")) {
      const next = stripPrefix(raw.slice(4));
      const path = next === "/dev/null" ? (pendingOld ?? next) : next;
      const old = pendingOld === "/dev/null" ? undefined : pendingOld;
      const file = last();
      if (!file || file.lines.length > 0) {
        open(path, old);
      } else {
        file.path = path;
        file.oldPath = old && old !== path ? old : undefined;
      }
      pendingOld = undefined;
      continue;
    }
    const hunk = HUNK.exec(raw);
    if (hunk) {
      const file = last() ?? open("");
      if (file.lines.length > 0) {
        file.lines.push({ kind: "skip", text: raw });
      }
      oldNo = Number(hunk[1]);
      newNo = Number(hunk[3]);
      oldLeft = hunk[2] === undefined ? 1 : Number(hunk[2]);
      newLeft = hunk[4] === undefined ? 1 : Number(hunk[4]);
      inHunk = true;
      continue;
    }
    const file = last();
    if (!inHunk || !file) {
      continue;
    }
    // an empty line inside a hunk is a blank context line whose leading space was stripped (editors and models do
    // this); without it the hunk never ends and the next file's "--- a/x" header would be read as a deleted line
    const sign = raw === "" && oldLeft > 0 && newLeft > 0 ? " " : raw[0];
    const body = raw.slice(1);
    if (sign === "+") {
      file.lines.push({ kind: "add", lineNo: newNo++, text: body });
      file.stat.added += 1;
      newLeft--;
    } else if (sign === "-") {
      file.lines.push({ kind: "del", lineNo: oldNo++, text: body });
      file.stat.removed += 1;
      oldLeft--;
    } else if (sign === " ") {
      file.lines.push({ kind: "ctx", lineNo: newNo, text: body });
      oldNo++;
      newNo++;
      oldLeft--;
      newLeft--;
    }
    if (oldLeft <= 0 && newLeft <= 0) {
      inHunk = false;
    }
    // "\ No newline at end of file" and blank separators are ignored
  }
  return files.filter((file) => file.lines.length > 0);
}
