// POLYMIND: pure helpers for the Skills & plugins page (no Solid, no i18n: easy to test).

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
};

export type InstallFacts = {
  name: string;
  /** "git" entries are downloaded, "local" ones are copied from the bundled catalog. */
  remote: boolean;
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
