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

/** Does the text look like a git URL or GitHub `owner/repo` (as opposed to a folder path)? */
export function looksLikeGitSource(v: string): boolean {
  return /^https:\/\//i.test(v) || /^[\w.-]+\/[\w.-]+$/.test(v);
}
