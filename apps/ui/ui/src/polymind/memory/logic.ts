// POLYMIND: pure helpers of the Memory, Search and Import pages (no DOM, no gateway) so they can be unit tested.
import { foldSearchText } from "../../lib/search-fold.ts";

export type MemoryEntry = {
  id: string;
  scope: "personal" | "project";
  projectKey: string | null;
  projectName: string | null;
  content: string;
  tags: string[];
  createdAt: number;
  updatedAt: number;
  disabled: boolean;
  scopeEnabled: boolean;
  active: boolean;
};

export type InstructionFile = { label: string; path: string; chars: number; truncated: boolean };

export type ProjectScope = {
  key: string;
  id: string | null;
  name: string;
  path: string | null;
  known: boolean;
  count: number;
  active: number;
  enabled: boolean;
  instructions: InstructionFile[];
};

export type MemoryOverview = {
  available: boolean;
  personal: { count: number; active: number; enabled: boolean };
  projects: ProjectScope[];
  total: number;
  revision: string;
};

/** The scope the user is looking at: "all", "personal" or "project:<key>". */
export type ScopeValue = "all" | "personal" | `project:${string}`;

export function projectScopeValue(key: string): ScopeValue {
  return `project:${key}`;
}

export function parseScope(value: string): { scope: "all" | "personal" | "project"; projectKey: string | null } {
  if (value === "personal") {
    return { scope: "personal", projectKey: null };
  }
  if (value.startsWith("project:") && value.length > "project:".length) {
    return { scope: "project", projectKey: value.slice("project:".length) };
  }
  return { scope: "all", projectKey: null };
}

/** Request params of `polymind.memory.entries` / `export` for a scope value. */
export function scopeParams(value: string): Record<string, string> {
  const s = parseScope(value);
  if (s.scope === "all") {
    return { scope: "all" };
  }
  return s.projectKey ? { scope: "project", projectKey: s.projectKey } : { scope: "personal" };
}

/** A scope value that no longer exists (project removed, last memory deleted) falls back to "all". */
export function validScope(value: string, overview: MemoryOverview | null): ScopeValue {
  const s = parseScope(value);
  if (s.scope === "project" && !overview?.projects.some((p) => p.key === s.projectKey)) {
    return "all";
  }
  return s.scope === "project" && s.projectKey ? projectScopeValue(s.projectKey) : (s.scope as ScopeValue);
}

/**
 * Where "Add a memory" saves: the chosen value when it is personal or a project that is still in the user's projects,
 * otherwise personal. A folder that is no longer a project (or a removed one) is never offered as a destination.
 */
export function addTarget(value: string, overview: MemoryOverview | null): ScopeValue {
  const s = parseScope(value);
  if (s.scope === "project" && s.projectKey && overview?.projects.some((p) => p.key === s.projectKey && p.known)) {
    return projectScopeValue(s.projectKey);
  }
  return "personal";
}

export function memoryCount(overview: MemoryOverview | null, value: string): number {
  if (!overview) {
    return 0;
  }
  const s = parseScope(value);
  if (s.scope === "personal") {
    return overview.personal.count;
  }
  if (s.scope === "project") {
    return overview.projects.find((p) => p.key === s.projectKey)?.count ?? 0;
  }
  return overview.total;
}

/** Which memories are not given to the model: switched off one by one, or because their scope is off. */
export function offCount(entries: readonly MemoryEntry[]): number {
  return entries.filter((m) => !m.active).length;
}

export type TextPart = { text: string; hit: boolean };

/** Folded for matching like every other search box (İ, I, ı and i are one letter). White space is kept as it is. */
function foldCase(ch: string): string {
  return ch.trim() ? foldSearchText(ch) : ch;
}

/**
 * `text` folded with `foldCase`, plus for every code unit of the folded text the range of the original text it came
 * from. Folding can change the length (e.g. "İ"), so match positions are mapped back through `starts` / `ends`.
 */
function foldWithMap(text: string): { lower: string; starts: number[]; ends: number[] } {
  let lower = "";
  const starts: number[] = [];
  const ends: number[] = [];
  let i = 0;
  for (const ch of text) {
    const low = foldCase(ch);
    for (let k = 0; k < low.length; k++) {
      starts.push(i);
      ends.push(i + ch.length);
    }
    lower += low;
    i += ch.length;
  }
  return { lower, starts, ends };
}

function queryWords(query: string): string[] {
  return [...new Set(foldCase(query).split(/\s+/).filter((w) => w.length > 0))];
}

/** Splits `text` so the words of `query` can be highlighted (case-insensitive, any order, Turkish İ/i included). */
export function highlightParts(text: string, query: string): TextPart[] {
  const words = queryWords(query).sort((a, b) => b.length - a.length);
  if (words.length === 0 || text.length === 0) {
    return [{ text, hit: false }];
  }
  const { lower, starts, ends } = foldWithMap(text);
  const marks: Array<[number, number]> = [];
  for (const w of words) {
    let from = 0;
    for (;;) {
      const at = lower.indexOf(w, from);
      if (at === -1) {
        break;
      }
      marks.push([starts[at] ?? 0, ends[at + w.length - 1] ?? text.length]);
      from = at + w.length;
    }
  }
  marks.sort((a, b) => a[0] - b[0] || b[1] - a[1]);
  const merged: Array<[number, number]> = [];
  for (const m of marks) {
    const last = merged[merged.length - 1];
    if (last && m[0] <= last[1]) {
      last[1] = Math.max(last[1], m[1]);
    } else {
      merged.push([m[0], m[1]]);
    }
  }
  const out: TextPart[] = [];
  let pos = 0;
  for (const [a, b] of merged) {
    if (a > pos) {
      out.push({ text: text.slice(pos, a), hit: false });
    }
    out.push({ text: text.slice(a, b), hit: true });
    pos = b;
  }
  if (pos < text.length) {
    out.push({ text: text.slice(pos), hit: false });
  }
  return out;
}

/** A short excerpt of `text` around the first query word, for long library chunks. */
export function excerpt(text: string, query: string, max = 320): string {
  const flat = text.replace(/\s+/g, " ").trim();
  if (flat.length <= max) {
    return flat;
  }
  const { lower, starts } = foldWithMap(flat);
  let at = -1;
  for (const w of queryWords(query)) {
    const found = lower.indexOf(w);
    if (found !== -1) {
      at = starts[found] ?? 0;
      break;
    }
  }
  let start = Math.max(0, at === -1 ? 0 : at - Math.floor(max / 4));
  let end = Math.min(flat.length, start + max);
  // never cut an emoji (or another character outside the BMP) in half
  if (start > 0 && isLowSurrogate(flat.charCodeAt(start))) {
    start += 1;
  }
  if (end < flat.length && isLowSurrogate(flat.charCodeAt(end))) {
    end -= 1;
  }
  return `${start > 0 ? "…" : ""}${flat.slice(start, end).trim()}${end < flat.length ? "…" : ""}`;
}

function isLowSurrogate(code: number): boolean {
  return code >= 0xdc00 && code <= 0xdfff;
}

export function formatWhen(ms: number, locale: string): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return "";
  }
  try {
    return new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(new Date(ms));
  } catch {
    return new Date(ms).toISOString();
  }
}

export type ImportFormat = "auto" | "text" | "json";

/** Import format guessed from a file name (the server also sniffs pasted text). */
export function importFormatForFile(name: string): ImportFormat {
  const lower = name.toLowerCase();
  if (lower.endsWith(".json")) {
    return "json";
  }
  if (lower.endsWith(".md") || lower.endsWith(".markdown") || lower.endsWith(".txt")) {
    return "text";
  }
  return "auto";
}

export type ImportItem = {
  index: number;
  content: string;
  tags: string[];
  scope: "personal" | "project";
  projectKey: string | null;
  projectName: string | null;
  status: "new" | "duplicate" | "tooLong" | "empty";
  note: string;
  /** Switched off in the file (a Polymind JSON export): imported switched off. */
  disabled?: boolean;
};

/**
 * True when the user picked the JSON format and the text does not parse, so the page can say so before asking the
 * server. In automatic mode the server falls back to text for anything that is not JSON (e.g. "[[Note]]" or
 * "[1] fact" lines), so nothing is rejected here.
 */
export function invalidJsonImport(format: ImportFormat, text: string): boolean {
  if (format !== "json") {
    return false;
  }
  try {
    JSON.parse(text.trim());
    return false;
  } catch {
    return true;
  }
}

/** Largest text the gateway reads in one import, in characters (code points, as the gateway counts them). */
export const MAX_IMPORT_CHARS = 2_000_000;

/** True when `text` is longer than one import may be, so the page can say so in the UI language. */
export function importTooLarge(text: string): boolean {
  // a UTF-16 length within the limit is always within it in code points; only count when it may be over
  if (text.length <= MAX_IMPORT_CHARS) {
    return false;
  }
  let pairs = 0;
  for (let i = 0; i < text.length - 1; i++) {
    const c = text.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff && isLowSurrogate(text.charCodeAt(i + 1))) {
      pairs += 1;
      i += 1;
    }
  }
  return text.length - pairs > MAX_IMPORT_CHARS;
}

/** Items the user left ticked and the server marked importable. */
export function importable(items: readonly ImportItem[], excluded: ReadonlySet<number>): ImportItem[] {
  return items.filter((i) => i.status === "new" && !excluded.has(i.index) && i.content.trim().length > 0);
}

export function fileNameStamp(date: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${p(date.getMonth() + 1)}-${p(date.getDate())}`;
}

export type WebOption = {
  id: string;
  name: string;
  description: string;
  requiresKey: string | null;
  keyOptional: boolean;
  requires: string[];
  tags: string[];
  homepage: string | null;
  installed: boolean;
};

export type WebProvider = {
  id: string;
  label: string;
  kind: string;
  enabled: boolean;
  state: string;
  ready: boolean;
  tools: string[];
  error: string | null;
  catalogId: string | null;
};

export type WebSearchStatus = {
  enabled: boolean;
  route: { kind: "builtin" | "mcp" | "disabled" | string };
  providers: WebProvider[];
  builtin: { available: boolean; engine: string | null; needsKey: boolean };
  mcpReady: number;
  freeOptions: WebOption[];
};

/** Key requirement of a catalog search option: none, optional or required. */
export function keyKind(option: Pick<WebOption, "requiresKey" | "keyOptional">): "none" | "optional" | "required" {
  if (option.requiresKey) {
    return "required";
  }
  return option.keyOptional ? "optional" : "none";
}

/** Options without a key first, then optional, then required; alphabetical inside a group. */
export function sortOptions(options: readonly WebOption[]): WebOption[] {
  const rank = { none: 0, optional: 1, required: 2 } as const;
  return [...options].sort((a, b) => rank[keyKind(a)] - rank[keyKind(b)] || a.name.localeCompare(b.name));
}

const RUNTIME_NAMES: Record<string, string> = { node: "Node.js", uv: "uv (Python)", docker: "Docker", python: "Python" };

export function runtimeName(id: string): string {
  return RUNTIME_NAMES[id] ?? id;
}
