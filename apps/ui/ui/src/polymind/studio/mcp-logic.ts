// POLYMIND: Studio > Tools pure helpers: JSON import validation (per entry, plain reasons) and the list of tool names
// that change things and therefore never get a one-click auto-approve switch.

import { visibleText } from "../common/visible-text.ts";
import { foldSearchText } from "../../lib/search-fold.ts";
import type { StudioKey } from "./i18n.ts";

// ------------------------------------------------------------------ JSON import

export type ImportIssueReason =
  | "emptyName"
  | "hiddenName"
  | "notObject"
  | "noCommandOrUrl"
  | "needsAddress"
  | "badAddress"
  | "badArgs";

export type ImportIssue = { name: string; reason: ImportIssueReason };

export type ParsedImport = {
  /** Why the whole paste could not be read at all (nothing to preview). */
  fatal?: "empty" | "notJson" | "notObject" | "noServers";
  /** Entries that can be imported, with the command each one runs (`null` for hosted servers). */
  valid: { name: string; command: string | null; address: string | null }[];
  invalid: ImportIssue[];
  /** Lists with servers in them that are not imported, because `read` counts first. */
  ignoredLists: { ignored: string; read: string }[];
  /** `{"mcpServers": {...}}` holding only the valid entries: this is what goes to the server. */
  json: string;
};

/** Where the servers of a paste may be, in the order in which they count (pm-mcp config.rs `LISTS`). */
const LISTS = ["mcpServers", "servers", "mcp_servers", "mcp.servers", "mcp.mcpServers", "mcp"] as const;
const HTTP_TYPES = new Set(["streamablehttp", "http", "streamable", "remote"]);

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function firstString(obj: Record<string, unknown>, keys: string[]): string | null {
  for (const k of keys) {
    const v = obj[k];
    if (typeof v === "string" && v.trim()) {
      return v.trim();
    }
  }
  return null;
}

function tryParse(text: string): { ok: true; value: unknown } | { ok: false } {
  try {
    return { ok: true, value: JSON.parse(text) };
  } catch {
    return { ok: false };
  }
}

/** Mirrors how the server reads one entry (command / url / type), so what we accept is what it accepts. */
function checkEntry(
  name: string,
  v: unknown,
): { ok: true; command: string | null; address: string | null } | { ok: false; reason: ImportIssueReason } {
  if (!name.trim()) {
    return { ok: false, reason: "emptyName" };
  }
  // The server refuses the whole paste for one such name: leave only this entry out.
  if (visibleText(name.trim()) !== name.trim()) {
    return { ok: false, reason: "hiddenName" };
  }
  if (!isRecord(v)) {
    return { ok: false, reason: "notObject" };
  }
  const rawType = firstString(v, ["type", "transport", "transportType"]);
  const type = rawType ? rawType.toLowerCase().replace(/[-_]/gu, "") : null;
  let command: string | null = null;
  const c = v.command;
  if (typeof c === "string" && c.trim()) {
    command = c.trim();
  } else if (Array.isArray(c) && c.length > 0) {
    command = String(c[0]).trim() || null;
  }
  if (v.args !== undefined && !Array.isArray(v.args)) {
    return { ok: false, reason: "badArgs" };
  }
  const address = firstString(v, ["url", "serverUrl", "httpUrl"]);
  let kind: "stdio" | "remote" | null;
  if (type === null || type === "stdio") {
    kind = command ? "stdio" : address ? "remote" : null;
  } else if (type === "sse") {
    kind = address ? "remote" : null;
    if (!address) {
      return { ok: false, reason: command ? "needsAddress" : "noCommandOrUrl" };
    }
  } else if (HTTP_TYPES.has(type)) {
    kind = address ? "remote" : command ? "stdio" : null;
  } else {
    kind = command ? "stdio" : address ? "remote" : null;
  }
  if (kind === null) {
    return { ok: false, reason: "noCommandOrUrl" };
  }
  if (kind === "remote") {
    if (!/^https?:\/\/\S+$/iu.test(address ?? "")) {
      return { ok: false, reason: "badAddress" };
    }
    return { ok: true, command: null, address };
  }
  return { ok: true, command, address: null };
}

/** Whether a server is described here, and not a list of servers. */
function describesServer(v: Record<string, unknown>): boolean {
  return ["command", "url", "serverUrl", "httpUrl"].some((k) => typeof v[k] === "string" || Array.isArray(v[k]));
}

/** The list at one of the `LISTS`, as far as it is one. The same rule as `list_at` of the server. */
function listAt(root: Record<string, unknown>, place: (typeof LISTS)[number]): Record<string, unknown> | null {
  const mcp = root.mcp;
  const nested = (key: string) => {
    const v = isRecord(mcp) ? mcp[key] : undefined;
    return isRecord(v) && !describesServer(v) ? v : null;
  };
  if (place.startsWith("mcp.")) {
    return nested(place.slice(4));
  }
  const list = root[place];
  if (!isRecord(list)) {
    return null;
  }
  const inner = place === "mcp" ? ["servers", "mcpServers"].filter((k) => nested(k)) : [];
  if (inner.length === 0) {
    return list;
  }
  // beside a list of its own, `mcp` holds other settings; only what describes a server is one
  return Object.fromEntries(Object.entries(list).filter(([k, v]) => !inner.includes(k) && isRecord(v) && describesServer(v)));
}

/** Reads pasted MCP JSON (Claude Desktop, Cursor, Cline, VS Code, bare name map) entry by entry. */
export function parseMcpImport(input: string): ParsedImport {
  const empty: ParsedImport = { valid: [], invalid: [], ignoredLists: [], json: "" };
  const text = input.replace(/^\uFEFF/u, "").trim();
  if (!text) {
    return { ...empty, fatal: "empty" };
  }
  let parsed = tryParse(text);
  if (!parsed.ok && text.startsWith('"')) {
    // a copied fragment: "mcpServers": { ... }
    parsed = tryParse(`{${text.replace(/,\s*$/u, "")}}`);
  }
  if (!parsed.ok) {
    return { ...empty, fatal: "notJson" };
  }
  const root = parsed.value;
  if (!isRecord(root)) {
    return { ...empty, fatal: "notObject" };
  }
  // the first list with something in it is read, as on the server
  const lists = LISTS.flatMap((place) => {
    const list = listAt(root, place);
    return list ? [{ place, list }] : [];
  });
  const [read, ...others] = lists.filter(({ list }) => Object.keys(list).length > 0);
  let servers: Record<string, unknown> | null = read?.list ?? null;
  if (lists.length === 0) {
    const values = Object.values(root);
    if (values.length > 0 && values.every(isRecord)) {
      servers = root;
    }
  }
  if (!servers || Object.keys(servers).length === 0) {
    return { ...empty, fatal: "noServers" };
  }
  const valid: ParsedImport["valid"] = [];
  const invalid: ImportIssue[] = [];
  const kept: Record<string, unknown> = {};
  for (const [name, entry] of Object.entries(servers)) {
    const res = checkEntry(name, entry);
    if (res.ok) {
      valid.push({ name, command: res.command, address: res.address });
      kept[name] = entry;
    } else {
      invalid.push({ name, reason: res.reason });
    }
  }
  const ignoredLists = read ? others.map(({ place }) => ({ ignored: place, read: read.place })) : [];
  return { valid, invalid, ignoredLists, json: valid.length ? JSON.stringify({ mcpServers: kept }) : "" };
}

// -------------------------------------------------------------- tool danger

const DESTRUCTIVE_WORDS = new Set([
  "delete",
  "remove",
  "drop",
  "write",
  "exec",
  "execute",
  "shell",
  "kill",
  "destroy",
  "wipe",
  "truncate",
  "run",
  "eval",
  "evaluate",
  "powershell",
  "bash",
  "terminal",
  "overwrite",
  "purge",
]);

/** Words that only mean "runs a program" together with "process": `start_process`, `interact_with_process`. */
const PROCESS_VERBS = new Set(["start", "interact", "spawn", "launch"]);

/** Splits `write_file`, `deleteDirectory` and `kill-process` into lower-case words. */
export function toolWords(name: string): string[] {
  return name
    .replace(/([a-z0-9])([A-Z])/gu, "$1 $2")
    .split(/[^A-Za-z0-9]+/u)
    .filter(Boolean)
    .map((w) => w.toLowerCase());
}

/** Tools that delete, overwrite or run things: auto-approve needs an explicit confirmation first. */
export function isDestructiveTool(name: string): boolean {
  const words = toolWords(name);
  if (words.some((w) => DESTRUCTIVE_WORDS.has(w))) {
    return true;
  }
  return words.includes("process") && words.some((w) => PROCESS_VERBS.has(w));
}

// ------------------------------------------------------------ new tools

/** Tools a server offers now that it did not offer when the user last looked (none while there is no baseline yet). */
export function newToolNames(seen: readonly string[] | undefined, current: readonly string[]): string[] {
  if (!seen) {
    return [];
  }
  const known = new Set(seen);
  return current.filter((name) => !known.has(name));
}

// ------------------------------------------------------------ command line

/** The program of a command line in a review: `"C:\\Program Files\\x.exe" --y` -> `C:\Program Files\x.exe`. */
export function firstCommandWord(commandLine: string): string {
  const line = commandLine.trim();
  const quoted = /^"((?:[^"\\]|\\.)*)"/u.exec(line);
  if (quoted) {
    return quoted[1]!.replace(/\\(["\\])/gu, "$1");
  }
  return line.split(/\s+/u)[0] ?? "";
}

// ------------------------------------------------------------ reviews

type Runnable = { transport: string; runsProgram?: boolean };

/**
 * Whether starting this server runs a program here, so that its command line is shown and confirmed. An SSE server
 * does too: it is reached through a bridge program. Older servers do not say it; there only command servers count.
 */
export function runsProgram(s: Runnable): boolean {
  return s.runsProgram ?? s.transport === "stdio";
}

/** The command lines an import must send back as confirmed: one for each chosen server that runs a program. */
export function commandsToConfirm(chosen: readonly (Runnable & { commandLine: string })[]): string[] {
  return chosen.filter(runsProgram).map((s) => s.commandLine);
}

type ImportChoice = Runnable & { enabled: boolean };

/** Whether importing this server starts a program at once. One saved switched off starts nothing. */
export function startsOnImport(s: ImportChoice): boolean {
  return s.enabled && runsProgram(s);
}

/** A text of the import dialog, for `ps(key, params)`. */
export type ImportText = { key: StudioKey; params?: Record<string, number> };

/**
 * What the import dialog says about the chosen servers. Only servers that start a program at once count as running;
 * the others are still reviewed and confirmed (`commandsToConfirm`), because their command runs once they are switched on.
 */
export function importTexts(chosen: readonly ImportChoice[]): {
  /** The warning above the list; `null` when nothing starts. */
  warn: ImportText | null;
  title: ImportText;
  lead: ImportText;
  button: ImportText;
} {
  const n = chosen.length;
  const programs = chosen.filter(runsProgram).length;
  const runs = chosen.filter(startsOnImport).length;
  if (runs === 0) {
    return {
      warn: null,
      title: { key: "mcp.importOffTitle" },
      lead: { key: "mcp.importOffText" },
      button: { key: "mcp.importConfirm", params: { n } },
    };
  }
  const all = runs === programs;
  return {
    warn: runs === 1 ? { key: "mcp.importWarnTextOne" } : { key: "mcp.importWarnText", params: { n: runs } },
    title: { key: all ? "mcp.importRunTitle" : "mcp.importWarnTitle" },
    lead: all ? { key: "mcp.importRunText" } : { key: "mcp.importRunTextSome", params: { runs, n: programs } },
    button: runs === n ? { key: "mcp.importRun", params: { n } } : { key: "mcp.importRunSome", params: { n, runs } },
  };
}

/** A variable or header in a review. `variable`: the variable that carries a header to the bridge program. */
export type ReviewValue = { key: string; value: string; variable?: string };

/**
 * The variables or headers of a review, one text for each. They are shown on a line of their own and never joined: a
 * value such as `1, B=2` would look like a second variable. `names`: what is known when the server sends no values.
 */
export function reviewLines(env: readonly ReviewValue[] | undefined, names: readonly string[]): string[] {
  const lines = env?.length ? env.map((e) => `${e.key}${e.variable ? ` (${e.variable})` : ""}=${e.value}`) : names;
  return lines.map(visibleText);
}

// ------------------------------------------------------------ element ids

/**
 * An element id for a server name. Names may hold any characters (Turkish letters, spaces, dots); a plain
 * "replace with -" would give `çay` and `şay` the same id, so the name is percent-encoded first.
 */
export function serverDomId(name: string): string {
  return `studio-mcp-${encodeURIComponent(name).replace(/[^A-Za-z0-9-]/gu, "_")}`;
}

/**
 * Text folded for a case-insensitive search that works for Turkish too: "İNCELER", "INCELER" and "inceler" all
 * match, whatever the UI language. The one shared folding (S2-15, lib/search-fold.ts).
 */
export function foldSearch(text: string): string {
  return foldSearchText(text);
}

/**
 * Whether the on/off switch is blocked while a call for this server is in flight. A server that is on and still
 * starting can always be switched off: a start that hangs must not hold the switch for the whole wait.
 */
export function switchBlocked(busy: boolean, server: { enabled: boolean; state: string }): boolean {
  return busy && !(server.enabled && server.state === "starting");
}

/** Adds one pending call for `name` (several calls for one server can overlap, e.g. "on" then "off" while starting). */
export function addPending(prev: ReadonlyMap<string, number>, name: string): Map<string, number> {
  const next = new Map(prev);
  next.set(name, (next.get(name) ?? 0) + 1);
  return next;
}

/** Ends one pending call for `name`; the server is free again when none is left. */
export function endPending(prev: ReadonlyMap<string, number>, name: string): Map<string, number> {
  const next = new Map(prev);
  const left = (next.get(name) ?? 0) - 1;
  if (left > 0) {
    next.set(name, left);
  } else {
    next.delete(name);
  }
  return next;
}

export type McpErrorHeadline = "start" | "bridge" | "handshake" | "tools" | "closed" | "other";

/**
 * The kind of a server's last error, read from the English text the MCP manager stores. The page shows a translated
 * headline for it and keeps the raw text (often long rmcp output) folded under "Details".
 */
export function mcpErrorHeadline(error: string): McpErrorHeadline {
  const e = error.trim();
  if (e.startsWith("cannot start SSE bridge")) {
    return "bridge";
  }
  if (e.startsWith("cannot start ")) {
    return "start";
  }
  if (e.startsWith("initialize failed")) {
    return "handshake";
  }
  if (e.startsWith("tools/list failed")) {
    return "tools";
  }
  if (e.startsWith("connection closed")) {
    return "closed";
  }
  return "other";
}

/** Why a folder typed for a catalog server (Filesystem and the like) cannot be used as it is (S2-157). */
export type PathProblem = "flag" | "tilde" | "relative" | "windows" | "control";

/**
 * Checks a folder path before it goes on a server's command line. The server is started without a shell, so `~` is
 * not expanded, a value that starts with "-" is read as an option, and a relative path is taken from the app's own
 * working folder. Empty is not a problem here (required fields are checked on their own).
 */
export function pathParamProblem(value: string, windows: boolean): PathProblem | null {
  const v = value.trim();
  if (!v) {
    return null;
  }
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(v)) {
    return "control";
  }
  if (v.startsWith("-")) {
    return "flag";
  }
  if (v === "~" || v.startsWith("~/") || v.startsWith("~\\")) {
    return "tilde";
  }
  const drive = /^[A-Za-z]:[\\/]/.test(v) || v.startsWith("\\\\");
  if (windows) {
    return drive ? null : "relative";
  }
  if (drive) {
    return "windows";
  }
  return v.startsWith("/") ? null : "relative";
}

/** The `?view=` part of the Studio MCP address for a view: the marketplace is kept, the installed list is the default. */
export function mcpViewSearch(search: string, view: "installed" | "market"): string {
  const q = new URLSearchParams(search);
  if (view === "market") {
    q.set("view", "market");
  } else {
    q.delete("view");
  }
  const s = q.toString();
  return s ? `?${s}` : "";
}
