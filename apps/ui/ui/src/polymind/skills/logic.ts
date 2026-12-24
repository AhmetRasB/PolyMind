// POLYMIND: pure helpers for the Skills & plugins page (no Solid, no i18n: easy to test).

import { foldSearchText } from "../../lib/search-fold.ts";
import { importTexts, type ImportText } from "../studio/mcp-logic.ts";

export type InstallFactsInput = {
  displayName: string;
  name: string;
  kind: "local" | "git" | "unsupported" | "missing";
  url: string | null;
  collection: string;
  skills: number | null;
  commands: number | null;
  mcpServers: string[] | null;
  license: string | null;
  version: string | null;
  /** Where the collection came from: the app's bundled catalog, or a marketplace the user added. */
  origin?: string;
};

export type InstallFacts = {
  name: string;
  /** "git" entries are downloaded, "local" ones are copied from their collection's folder. */
  remote: boolean;
  /** The collection is the app's bundled catalog (not a marketplace the user added). */
  bundled: boolean;
  source: string;
  skills: number | null;
  commands: number | null;
  mcpServers: string[];
  license: string | null;
  version: string | null;
};

/** What the confirm step shows before a catalog plugin is installed. Only metadata the catalog already knows. */
export function installFacts(e: InstallFactsInput): InstallFacts {
  return {
    name: e.displayName || e.name,
    remote: e.kind === "git",
    bundled: (e.origin ?? "bundled") === "bundled",
    source: e.kind === "git" && e.url ? e.url : e.collection,
    skills: e.skills,
    commands: e.commands,
    mcpServers: e.mcpServers ?? [],
    license: e.license,
    version: e.version,
  };
}

/**
 * Does the text look like a git URL or GitHub `owner/repo` (as opposed to a folder path)? Mirrors the gateway's
 * shorthand rule: exactly two parts of letters, digits, `-`, `_` or `.`, neither starting with a dot, so `./skill`
 * and `../x` stay folders.
 */
export function looksLikeGitSource(v: string): boolean {
  const t = v.trim();
  if (/^https:\/\//i.test(t)) {
    return true;
  }
  const parts = t.replace(/\.git$/i, "").split("/");
  return parts.length === 2 && parts.every((p) => /^[A-Za-z0-9_-][\w.-]*$/.test(p));
}

/**
 * A link the gateway will not download from: any `scheme://` other than https (http, ssh, git, file) or the
 * `user@host:path` form of ssh. Caught here so the page can say so in the UI language instead of looking for a folder
 * with that name.
 */
export function unsupportedGitSource(v: string): boolean {
  const t = v.trim();
  if (/^https:\/\//i.test(t)) {
    return false;
  }
  return /^[a-z][a-z0-9+.-]*:\/\//i.test(t) || /^[\w.-]+@[\w.-]+:/.test(t);
}

export type InstallNotes ={ mcpServers: string[]; hooksIgnored: boolean };

/** What to tell the user after a plugin install (said in the UI language instead of the gateway's English warnings). */
export function installNotes(plugin: { mcpServers: readonly string[]; hooksIgnored: readonly string[] }): InstallNotes {
  return { mcpServers: [...plugin.mcpServers], hooksIgnored: plugin.hooksIgnored.length > 0 };
}

/** Text folded for a case-insensitive search that also matches Turkish capitals ("İ", "I"): the shared S2-15 folding. */
function fold(text: string): string {
  return foldSearchText(text);
}

type Searchable = { name: string; displayName: string; description: string; category: string | null };

/** Does a catalog entry match the search box? Every word must appear in its name, description or category. */
export function catalogMatches(e: Searchable, query: string): boolean {
  const words = fold(query).split(/\s+/).filter(Boolean);
  if (words.length === 0) {
    return true;
  }
  const hay = fold([e.name, e.displayName, e.description, e.category ?? ""].join(" "));
  return words.every((w) => hay.includes(w));
}

/** Server error codes of `polymind.skills.*` the page says in the UI language. */
const ERROR_CODES = ["folder_not_found", "not_marketplace", "git_missing", "git_failed", "git_timeout", "only_https"] as const;
export type SkillErrorCode = (typeof ERROR_CODES)[number] | "no_content" | "busy" | "name_taken" | "name_too_long";

/** The translatable reason of a failed call: a stable `details.code`, or a known engine message. */
export function skillErrorCode(e: unknown): SkillErrorCode | null {
  const code = (e as { details?: { code?: unknown } } | null)?.details?.code;
  if (typeof code === "string" && (ERROR_CODES as readonly string[]).includes(code)) {
    return code as SkillErrorCode;
  }
  const message = e instanceof Error ? e.message : String((e as { message?: unknown } | null)?.message ?? "");
  if (/no skills \(SKILL\.md\), commands or MCP servers/.test(message)) {
    return "no_content";
  }
  if (code === "NAME_TAKEN" || /already installed from another source|a plugin named .* is already installed/i.test(message)) {
    return "name_taken";
  }
  if (/file name too long|os error (?:63|36)\b/i.test(message)) {
    return "name_too_long";
  }
  if (/No such file or directory|os error 2\b/.test(message)) {
    return "busy";
  }
  return null;
}

/**
 * Runs an install. When the server refuses because another plugin has that name, `ask` (with the name, when the server
 * gave one) decides whether it is sent again as a replacement. Null: the user kept the installed plugin.
 */
export async function installOrReplace<T>(run: (replace: boolean) => Promise<T>, ask: (name: string | null) => Promise<boolean>): Promise<T | null> {
  try {
    return await run(false);
  } catch (e) {
    if (skillErrorCode(e) !== "name_taken") {
      throw e;
    }
    const message = String((e as { message?: unknown } | null)?.message ?? "");
    if (!(await ask(/'([^']+)'/u.exec(message)?.[1] ?? null))) {
      return null;
    }
    return run(true);
  }
}

/** GitHub `owner/repo` shorthand (not a full https URL): the confirm must say it is downloaded from GitHub. */
export function githubShorthandUrl(v: string): string | null {
  const t = v.trim();
  if (/^https:\/\//i.test(t) || !looksLikeGitSource(t)) {
    return null;
  }
  return `https://github.com/${t.replace(/\.git$/i, "")}`;
}

// ------------------------------------------------------------ tool servers of a plugin

/** What to say about the servers that stay after a plugin was removed. `asked`: they were to be removed too. */
export function serversLeftText(left: readonly string[], asked: boolean): "serversLeft" | "serversNotRemoved" | null {
  if (left.length === 0) {
    return null;
  }
  return asked ? "serversNotRemoved" : "serversLeft";
}

type ReviewedServer = {
  name: string;
  transport: string;
  runsProgram?: boolean;
  enabled: boolean;
  exists: boolean;
  problem: string | null;
};

/** Whether the review says that this server is saved switched off. Not for one that cannot be imported anyway. */
export function savedSwitchedOff(s: ReviewedServer): boolean {
  return s.problem === null && !s.exists && !s.enabled;
}

/** The button of the review, worded as in the JSON import: only servers that start a program at once count as running. */
export function reviewButton(servers: readonly ReviewedServer[], picked: ReadonlySet<string>): ImportText {
  return importTexts(servers.filter((s) => picked.has(s.name))).button;
}

/** The type shown next to the name; `null` (no badge) for an entry that has neither a command nor an address. */
export function transportBadge(s: { transport: string }): string | null {
  return s.transport.trim() || null;
}
