// POLYMIND: pure helpers of the Code view (no DOM, no gateway): paths, language labels, fuzzy file search, unified-diff
// parsing and hunk apply / revert, quoting a selection for the agent. Unit tests live in logic.test.ts.
import { foldSearchText } from "../../lib/search-fold.ts";

// ----------------------------------------------------------------------------------------------- paths

export function basename(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? path : path.slice(i + 1);
}

export function dirname(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

export function extname(path: string): string {
  const name = basename(path);
  const i = name.lastIndexOf(".");
  return i <= 0 ? "" : name.slice(i + 1).toLowerCase();
}

export function joinPath(dir: string, name: string): string {
  return dir ? `${dir}/${name}` : name;
}

/** "a/b/c.ts" -> [{name:"a",path:"a"},{name:"b",path:"a/b"},{name:"c.ts",path:"a/b/c.ts"}] */
export function crumbs(path: string): { name: string; path: string }[] {
  const parts = path.split("/").filter(Boolean);
  return parts.map((name, i) => ({ name, path: parts.slice(0, i + 1).join("/") }));
}

/** Every ancestor folder of `path`, outermost first ("a/b/c.ts" -> ["a","a/b"]). */
export function ancestors(path: string): string[] {
  const parts = path.split("/").filter(Boolean);
  return parts.slice(0, -1).map((_, i) => parts.slice(0, i + 1).join("/"));
}

/** Where `p` ends up when the file or folder `from` is renamed to `to` (paths outside `from` stay as they are). */
export function movedPath(p: string, from: string, to: string): string {
  if (p === from) {
    return to;
  }
  return p.startsWith(`${from}/`) ? to + p.slice(from.length) : p;
}

/** The id of a Code view tab: one tab per file, per (source, file) diff and per file merge. */
export function ideTabId(tab: { kind: "file" | "diff" | "merge"; path: string; source?: string }): string {
  switch (tab.kind) {
    case "file":
      return `file:${tab.path}`;
    case "diff":
      return `diff:${tab.source ?? "session"}:${tab.path}`;
    default:
      return `merge:${tab.path}`;
  }
}

export type EntryNameProblem = "empty" | "dots" | "chars" | "control" | "long";

/** Why `name` is not safe as a single file or folder name (null when it is). */
export function entryNameProblem(name: string): EntryNameProblem | null {
  const n = name.trim();
  if (n.length === 0) {
    return "empty";
  }
  if (n === "." || n === "..") {
    return "dots";
  }
  if (/[\\/:]/.test(n)) {
    return "chars";
  }
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(n)) {
    return "control";
  }
  // file systems count bytes, not characters
  return new TextEncoder().encode(n).length > 255 ? "long" : null;
}

/** A name that is safe as a single file or folder name (no separators, not "." / ".."). */
export function isValidEntryName(name: string): boolean {
  return entryNameProblem(name) === null;
}

/**
 * Tab labels: the file name, plus the parent folder for names that are open more than once (`src/a/mod.rs` and
 * `src/b/mod.rs` read "mod.rs · a" and "mod.rs · b").
 */
export function tabLabels(paths: readonly string[]): Map<string, string> {
  const count = new Map<string, number>();
  for (const p of new Set(paths)) {
    count.set(basename(p), (count.get(basename(p)) ?? 0) + 1);
  }
  const out = new Map<string, string>();
  for (const p of paths) {
    const name = basename(p);
    const parent = basename(dirname(p));
    out.set(p, (count.get(name) ?? 0) > 1 && parent ? `${name} \u00b7 ${parent}` : name);
  }
  return out;
}

/** Normalises a path typed or linked in chat: strips a leading "./", the project root prefix and a ":line" suffix. */
export function normalizeLinkedPath(raw: string, root?: string | null): { path: string; line: number | null } {
  let p = raw.trim().replace(/\\/g, "/");
  let line: number | null = null;
  const m = /^(.*?)(?::(\d+)(?::\d+)?)$/.exec(p);
  if (m && m[1]) {
    p = m[1];
    line = Number(m[2]);
  }
  if (root) {
    const r = root.replace(/\\/g, "/").replace(/\/+$/, "");
    if (p === r) {
      p = "";
    } else if (p.startsWith(`${r}/`)) {
      p = p.slice(r.length + 1);
    }
  }
  while (p.startsWith("./")) {
    p = p.slice(2);
  }
  p = p.replace(/^\/+/, "");
  // a link that leaves the project ("../../etc/hosts") opens nothing: the server would refuse it anyway
  if (p.split("/").includes("..")) {
    return { path: "", line: null };
  }
  return { path: p, line };
}

// ------------------------------------------------------------------------------------------- languages

const LANGUAGE_LABELS: Record<string, string> = {
  ts: "TypeScript",
  tsx: "TypeScript (TSX)",
  mts: "TypeScript",
  cts: "TypeScript",
  js: "JavaScript",
  jsx: "JavaScript (JSX)",
  mjs: "JavaScript",
  cjs: "JavaScript",
  json: "JSON",
  jsonc: "JSON",
  json5: "JSON5",
  rs: "Rust",
  py: "Python",
  go: "Go",
  java: "Java",
  kt: "Kotlin",
  swift: "Swift",
  c: "C",
  h: "C",
  cc: "C++",
  cpp: "C++",
  cxx: "C++",
  hpp: "C++",
  cs: "C#",
  html: "HTML",
  htm: "HTML",
  css: "CSS",
  scss: "SCSS",
  less: "Less",
  md: "Markdown",
  mdx: "Markdown",
  yml: "YAML",
  yaml: "YAML",
  toml: "TOML",
  sql: "SQL",
  sh: "Shell",
  bash: "Shell",
  zsh: "Shell",
  fish: "Shell",
  ps1: "PowerShell",
  rb: "Ruby",
  php: "PHP",
  xml: "XML",
  svg: "SVG",
  vue: "Vue",
  svelte: "Svelte",
  lua: "Lua",
  dart: "Dart",
  txt: "Plain text",
  lock: "Lockfile",
  env: "Env",
  ini: "INI",
  gradle: "Gradle",
  dockerfile: "Dockerfile",
};

const NAME_LABELS: Record<string, string> = {
  dockerfile: "Dockerfile",
  makefile: "Makefile",
  "cargo.lock": "TOML",
  ".gitignore": "Ignore file",
  ".env": "Env",
};

/** Human label of the language of `path` for the status bar (the highlighter itself is picked by the editor chunk). */
export function languageLabel(path: string): string {
  const name = basename(path).toLowerCase();
  return NAME_LABELS[name] ?? LANGUAGE_LABELS[extname(path)] ?? "Plain text";
}

const IMAGE_EXT = new Set(["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"]);
export function isImagePath(path: string): boolean {
  return IMAGE_EXT.has(extname(path));
}

// ---------------------------------------------------------------------------------------- git status

export type GitLetter = "M" | "A" | "D" | "?" | "R" | "U";

export function gitLetterClass(letter: string | undefined): string {
  switch (letter) {
    case "M":
    case "R":
      return "ide-git--m";
    case "A":
    case "?":
      return "ide-git--a";
    case "D":
      return "ide-git--d";
    case "U":
      return "ide-git--u";
    default:
      return "";
  }
}

/** Folder status: the strongest status among its changed descendants (paths relative to the root). */
export function folderStatuses(files: readonly { path: string; status: string }[]): Map<string, string> {
  const rank: Record<string, number> = { U: 5, D: 4, M: 3, R: 3, A: 2, "?": 1 };
  const out = new Map<string, string>();
  for (const f of files) {
    for (const dir of ancestors(f.path)) {
      const cur = out.get(dir);
      if (!cur || (rank[f.status] ?? 0) > (rank[cur] ?? 0)) {
        out.set(dir, f.status);
      }
    }
  }
  return out;
}

// ------------------------------------------------------------------------------------------ fuzzy find

/** Subsequence score of `query` in `path` (higher = better, null = no match). Favors file-name hits and runs. */
export function fuzzyScore(query: string, path: string): number | null {
  const q = foldSearchText(query).replace(/\s+/g, "");
  if (!q) {
    return 0;
  }
  const p = foldSearchText(path);
  const nameStart = p.lastIndexOf("/") + 1;
  let score = 0;
  let pi = 0;
  let prev = -2;
  for (let qi = 0; qi < q.length; qi++) {
    const c = q[qi] ?? "";
    const found = p.indexOf(c, pi);
    if (found < 0) {
      return null;
    }
    score += 1;
    if (found === prev + 1) {
      score += 5;
    }
    if (found === 0 || "/._-".includes(p[found - 1] ?? "")) {
      score += 4;
    }
    if (found >= nameStart) {
      score += 3;
    }
    prev = found;
    pi = found + 1;
  }
  if (p.slice(nameStart).includes(q)) {
    score += 20;
  }
  return score - path.length * 0.02;
}

/** Moves a list highlight by `delta`, kept inside 0..count-1 (0 when the list is empty). */
export function stepIndex(index: number, delta: number, count: number): number {
  if (count <= 0) {
    return 0;
  }
  return Math.min(Math.max(index + delta, 0), count - 1);
}

export function fuzzyFilter(query: string, paths: readonly string[], limit = 50): string[] {
  const scored: { path: string; score: number }[] = [];
  for (const path of paths) {
    const score = fuzzyScore(query, path);
    if (score !== null) {
      scored.push({ path, score });
    }
  }
  scored.sort((a, b) => b.score - a.score || a.path.length - b.path.length || a.path.localeCompare(b.path));
  return scored.slice(0, limit).map((s) => s.path);
}

// --------------------------------------------------------------------------------------- unified diff

export type DiffLine = { kind: " " | "+" | "-"; text: string };
export type Hunk = {
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  header: string;
  lines: DiffLine[];
};

function consumed(h: Hunk): { old: number; new: number } {
  let o = 0;
  let n = 0;
  for (const l of h.lines) {
    if (l.kind !== "+") {
      o++;
    }
    if (l.kind !== "-") {
      n++;
    }
  }
  return { old: o, new: n };
}

const HUNK_RE = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/;

/** Parses the hunks of one file's unified diff (git or checkpoint). The file header lines are skipped. */
export function parseUnifiedDiff(diff: string): Hunk[] {
  const hunks: Hunk[] = [];
  let cur: Hunk | null = null;
  for (const raw of diff.split("\n")) {
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    const m = HUNK_RE.exec(line);
    if (m) {
      cur = {
        oldStart: Number(m[1]),
        oldLines: m[2] === undefined ? 1 : Number(m[2]),
        newStart: Number(m[3]),
        newLines: m[4] === undefined ? 1 : Number(m[4]),
        header: line,
        lines: [],
      };
      hunks.push(cur);
      continue;
    }
    if (!cur) {
      continue;
    }
    const c = line[0];
    if (c === " " || c === "+" || c === "-") {
      cur.lines.push({ kind: c, text: line.slice(1) });
    } else if (line === "" && consumed(cur).old < cur.oldLines && consumed(cur).new < cur.newLines) {
      // an empty context line whose leading space was trimmed (never the empty string after the last line)
      cur.lines.push({ kind: " ", text: "" });
    }
    // "\ No newline at end of file" and anything else is ignored
  }
  return hunks.filter((h) => h.lines.length > 0);
}

/**
 * Added / removed line counts between two texts (a line LCS after trimming the common head and tail). Very large
 * middles fall back to a multiset count, which is exact for pure additions / removals and close otherwise.
 */
export function lineDiffCounts(base: string, current: string): { additions: number; deletions: number } {
  const split = (t: string) => (t === "" ? [] : t.replace(/\n$/, "").split("\n"));
  const a = split(base);
  const b = split(current);
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) {
    start++;
  }
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  const midA = a.slice(start, endA);
  const midB = b.slice(start, endB);
  if (midA.length === 0 || midB.length === 0) {
    return { additions: midB.length, deletions: midA.length };
  }
  let common = 0;
  if (midA.length * midB.length <= 4_000_000) {
    let prev = new Uint32Array(midB.length + 1);
    let row = new Uint32Array(midB.length + 1);
    for (let i = 1; i <= midA.length; i++) {
      for (let j = 1; j <= midB.length; j++) {
        row[j] = midA[i - 1] === midB[j - 1] ? prev[j - 1]! + 1 : Math.max(prev[j]!, row[j - 1]!);
      }
      [prev, row] = [row, prev];
    }
    common = prev[midB.length]!;
  } else {
    const counts = new Map<string, number>();
    for (const l of midA) {
      counts.set(l, (counts.get(l) ?? 0) + 1);
    }
    for (const l of midB) {
      const n = counts.get(l) ?? 0;
      if (n > 0) {
        counts.set(l, n - 1);
        common++;
      }
    }
  }
  return { additions: midB.length - common, deletions: midA.length - common };
}

export function countDiffLines(diff: string): { additions: number; deletions: number } {
  let additions = 0;
  let deletions = 0;
  for (const h of parseUnifiedDiff(diff)) {
    for (const l of h.lines) {
      if (l.kind === "+") {
        additions++;
      } else if (l.kind === "-") {
        deletions++;
      }
    }
  }
  return { additions, deletions };
}

const oldSide = (h: Hunk) => h.lines.filter((l) => l.kind !== "+").map((l) => l.text);
const newSide = (h: Hunk) => h.lines.filter((l) => l.kind !== "-").map((l) => l.text);

function indexOfBlock(lines: readonly string[], block: readonly string[], near: number): number {
  if (block.length === 0) {
    return Math.min(Math.max(near, 0), lines.length);
  }
  const matches = (at: number) => {
    if (at < 0 || at + block.length > lines.length) {
      return false;
    }
    for (let i = 0; i < block.length; i++) {
      if (lines[at + i] !== block[i]) {
        return false;
      }
    }
    return true;
  };
  // search outwards from the expected position
  const max = Math.max(near, lines.length - near);
  for (let d = 0; d <= max; d++) {
    if (matches(near - d)) {
      return near - d;
    }
    if (d > 0 && matches(near + d)) {
      return near + d;
    }
  }
  return -1;
}

export type PatchResult = { ok: true; text: string } | { ok: false; reason: "mismatch" };

function splitLines(text: string): { lines: string[]; trailingNewline: boolean } {
  if (text === "") {
    return { lines: [], trailingNewline: false };
  }
  const trailingNewline = text.endsWith("\n");
  const lines = (trailingNewline ? text.slice(0, -1) : text).split("\n");
  return { lines, trailingNewline };
}

function joinLines(lines: readonly string[], trailingNewline: boolean): string {
  if (lines.length === 0) {
    return "";
  }
  return lines.join("\n") + (trailingNewline ? "\n" : "");
}

/**
 * Undoes one hunk in `current` (the file the diff was taken TO): the lines the hunk added are removed, the lines it
 * removed are put back. `shift` is how far earlier edits moved the file; the block is searched around the expected line.
 */
export function revertHunk(current: string, hunk: Hunk): PatchResult {
  const { lines, trailingNewline } = splitLines(current);
  const at = indexOfBlock(lines, newSide(hunk), Math.max(hunk.newStart - 1, 0));
  if (at < 0) {
    return { ok: false, reason: "mismatch" };
  }
  const next = [...lines.slice(0, at), ...oldSide(hunk), ...lines.slice(at + newSide(hunk).length)];
  return { ok: true, text: joinLines(next, trailingNewline || (lines.length === 0 && next.length > 0)) };
}

/** Applies one hunk to `base` (the file the diff was taken FROM). Used to re-apply a rejected hunk. */
export function applyHunk(base: string, hunk: Hunk): PatchResult {
  const { lines, trailingNewline } = splitLines(base);
  const at = indexOfBlock(lines, oldSide(hunk), Math.max(hunk.oldStart - 1, 0));
  if (at < 0) {
    return { ok: false, reason: "mismatch" };
  }
  const next = [...lines.slice(0, at), ...newSide(hunk), ...lines.slice(at + oldSide(hunk).length)];
  return { ok: true, text: joinLines(next, trailingNewline || (lines.length === 0 && next.length > 0)) };
}

/** The file as it was before the diff: every hunk undone, last one first so line numbers stay valid. */
export function reverseApplyDiff(current: string, diff: string): PatchResult {
  const hunks = parseUnifiedDiff(diff);
  let text = current;
  for (const h of [...hunks].reverse()) {
    const r = revertHunk(text, h);
    if (!r.ok) {
      return r;
    }
    text = r.text;
  }
  return { ok: true, text };
}

/** True when the diff text was cut by the server ("... [diff truncated]"), so it cannot be reversed reliably. */
export function diffIsTruncated(diff: string): boolean {
  return diff.includes("[diff truncated]");
}

// ------------------------------------------------------------------------------------ ask the agent

export type QuoteInput = { path: string; startLine: number; endLine: number; text: string; language?: string };

function fenceFor(text: string): string {
  let ticks = 3;
  while (text.includes("`".repeat(ticks))) {
    ticks++;
  }
  return "`".repeat(ticks);
}

/** The text put into the chat composer by "Ask the agent to change this": a quoted snippet with path:line. */
export function formatAgentQuote(input: QuoteInput, instruction = ""): string {
  const range = input.startLine === input.endLine ? `${input.startLine}` : `${input.startLine}-${input.endLine}`;
  const snippet = input.text.replace(/\s+$/u, "");
  const fence = fenceFor(snippet);
  const lang = input.language ?? "";
  const body = `\`${input.path}:${range}\`\n${fence}${lang}\n${snippet}\n${fence}\n`;
  return instruction ? `${body}${instruction}` : body;
}

// ------------------------------------------------------------------------------- open file vs disk

export type DiskAction = "none" | "gone" | "clear" | "conflict" | "reload";

/**
 * What a periodic check does with an open file tab, given the file on disk. `open.hash` is the hash the tab was read at;
 * "" means the user kept their copy of a file that was deleted on disk ("Keep mine"): the next save creates it again,
 * so a missing file is no news then.
 */
export function diskAction(
  open: { hash: string; dirty: boolean; conflict: { currentHash: string } | null },
  disk: { exists: boolean; hash?: string },
): DiskAction {
  if (!disk.exists) {
    return open.hash === "" || open.conflict?.currentHash === "" ? "none" : "gone";
  }
  if (!disk.hash) {
    return "none";
  }
  if (disk.hash === open.hash) {
    // the file is back to what the tab holds (deleted and restored, or a change undone): the warning is moot
    return open.conflict ? "clear" : "none";
  }
  if (disk.hash === open.conflict?.currentHash) {
    return "none";
  }
  return open.dirty ? "conflict" : "reload";
}

// ------------------------------------------------------------------------------------ terminal output

export type TermFeed<T> = {
  /** A live output chunk (`seq` from the event; null when the event had none: always written). */
  push(seq: number | null, chunk: T): void;
  /** The server's buffered output up to `seq` (null on a failed replay: everything held is written). Once only. */
  replay(seq: number | null, chunk: T | null): void;
  synced(): boolean;
};

/**
 * Puts a terminal's output on screen exactly once and in order. Live chunks are held until the replay of the server's
 * buffer arrives; the replay already holds every chunk up to its `seq`, so those are dropped and only newer ones follow.
 * Without this, a new terminal lost the first prompt (printed before the open call answered) and a reattached one
 * showed output twice.
 */
export function createTermFeed<T>(write: (chunk: T) => void): TermFeed<T> {
  let synced = false;
  let last = 0;
  let held: { seq: number | null; chunk: T }[] = [];
  const out = (seq: number | null, chunk: T) => {
    if (seq !== null) {
      if (seq <= last) {
        return;
      }
      last = seq;
    }
    write(chunk);
  };
  return {
    push(seq, chunk) {
      if (synced) {
        out(seq, chunk);
      } else {
        held.push({ seq, chunk });
      }
    },
    replay(seq, chunk) {
      if (synced) {
        return;
      }
      synced = true;
      if (chunk !== null) {
        write(chunk);
      }
      last = seq ?? 0;
      const list = held;
      held = [];
      for (const h of list) {
        out(h.seq, h.chunk);
      }
    },
    synced: () => synced,
  };
}

// ----------------------------------------------------------------------------------- misc

export function formatSize(bytes: number, locale = "en"): string {
  if (!Number.isFinite(bytes) || bytes < 0) {
    return "";
  }
  if (bytes < 1024) {
    return `${bytes} B`;
  }
  const units = ["KB", "MB", "GB"];
  let v = bytes / 1024;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u++;
  }
  const n = v >= 100 ? v.toFixed(0) : v.toFixed(1);
  // Turkish (and most other locales) write the decimal part after a comma
  return `${locale.startsWith("en") ? n : n.replace(".", ",")} ${units[u]}`;
}

export function clamp(n: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, n));
}

// ------------------------------------------------------------------------------------------ trash (S2-53)

export type TrashItem = { trashId: string; path: string; deletedAtMs: number | null; kind: "file" | "directory" };

/** The rows of `polymind.ide.trash.list`, newest first; rows without an id or a path are left out. */
export function parseTrashList(raw: unknown): TrashItem[] {
  const items = (raw as { items?: unknown } | null)?.items;
  if (!Array.isArray(items)) {
    return [];
  }
  const out: TrashItem[] = [];
  for (const it of items) {
    const o = it as Record<string, unknown> | null;
    const trashId = typeof o?.trashId === "string" ? o.trashId : "";
    const path = typeof o?.path === "string" ? o.path : "";
    if (!trashId || !path) {
      continue;
    }
    const at = Number(o?.deletedAtMs);
    out.push({ trashId, path, deletedAtMs: Number.isFinite(at) && at > 0 ? at : null, kind: o?.kind === "directory" || o?.kind === "dir" ? "directory" : "file" });
  }
  return out.sort((a, b) => (b.deletedAtMs ?? 0) - (a.deletedAtMs ?? 0));
}

// ------------------------------------------------------------------------------------------ panel state (S2-58)

const SIDE_TABS = ["files", "search", "changes"] as const;

/** A saved side tab ("files", "search", "changes"), or null for anything else. */
export function parseSideTab(raw: string | null | undefined): (typeof SIDE_TABS)[number] | null {
  return SIDE_TABS.find((t) => t === raw) ?? null;
}

/** The terminal to show after a reload: the one that was active if it still runs, else the first one. */
export function restoreActiveTerminal(ids: readonly string[], saved: string | null | undefined): string | null {
  return saved && ids.includes(saved) ? saved : (ids[0] ?? null);
}

/**
 * Tab names of the terminals listed again after a reload: the saved name of each one ("zsh 2") when there is one,
 * otherwise the next free number. `counter` is the highest number in use, for the next new terminal.
 */
export function restoreTerminalTitles(
  terms: readonly { id: string; shell: string }[],
  saved: unknown,
): { list: { id: string; title: string }[]; counter: number } {
  const map = saved && typeof saved === "object" ? (saved as Record<string, unknown>) : {};
  const numberOf = (title: string) => Number(/ (\d+)$/.exec(title)?.[1] ?? 0);
  let counter = 0;
  const kept = new Map<string, string>();
  for (const t of terms) {
    const title = map[t.id];
    if (typeof title === "string" && title.length > 0 && title.length <= 80) {
      kept.set(t.id, title);
      counter = Math.max(counter, numberOf(title));
    }
  }
  const list = terms.map((t) => ({ id: t.id, title: kept.get(t.id) ?? `${t.shell} ${++counter}` }));
  return { list, counter };
}
