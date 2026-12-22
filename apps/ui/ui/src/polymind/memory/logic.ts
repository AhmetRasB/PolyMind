// POLYMIND: pure helpers of the Memory, Search and Import pages (no DOM, no gateway) so they can be unit tested.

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

/** Splits `text` so the words of `query` can be highlighted (case-insensitive, any order). */
export function highlightParts(text: string, query: string): TextPart[] {
  const words = [...new Set(query.toLowerCase().split(/\s+/).filter((w) => w.length > 0))].sort((a, b) => b.length - a.length);
  if (words.length === 0 || text.length === 0) {
    return [{ text, hit: false }];
  }
  const lower = text.toLowerCase();
  // toLowerCase can change the length of a few characters; fall back to no highlight then
  if (lower.length !== text.length) {
    return [{ text, hit: false }];
  }
  const marks: Array<[number, number]> = [];
  for (const w of words) {
    let from = 0;
    for (;;) {
      const at = lower.indexOf(w, from);
      if (at === -1) {
        break;
      }
      marks.push([at, at + w.length]);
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
  const lower = flat.toLowerCase();
  let at = -1;
  for (const w of query.toLowerCase().split(/\s+/).filter(Boolean)) {
    at = lower.length === flat.length ? lower.indexOf(w) : -1;
    if (at !== -1) {
      break;
    }
  }
  const start = Math.max(0, at === -1 ? 0 : at - Math.floor(max / 4));
  const end = Math.min(flat.length, start + max);
  return `${start > 0 ? "…" : ""}${flat.slice(start, end).trim()}${end < flat.length ? "…" : ""}`;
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

/** Key requirement of a free search option: none, optional or required. */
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
