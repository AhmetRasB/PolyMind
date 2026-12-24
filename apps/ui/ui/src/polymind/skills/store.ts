// POLYMIND: Skills & plugins state + gateway calls (`polymind.skills.*`).
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { showServerNotices } from "../../lib/config/config-gateway-operations.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import type { ReviewValue } from "../studio/mcp-logic.ts";
import { skillErrorCode, type SkillErrorCode } from "./logic.ts";
import { tl, type SkillStringKey } from "./strings.ts";

export type PluginView = {
  name: string;
  version: string | null;
  description: string;
  author: string | null;
  homepage: string | null;
  license: string | null;
  skills: number;
  commands: number;
  mcpServers: string[];
  mcpImported: string[];
  hooksIgnored: string[];
  enabled: boolean;
  source: string;
  installedAt: number;
};

export type SkillView = {
  key: string;
  name: string;
  description: string;
  source: "project" | "user" | "compat" | "plugin" | "bundled";
  plugin: string | null;
  enabled: boolean;
};

export type MarketView = { id: string; name: string; owner: string | null; origin: "bundled" | "git" | "folder"; url: string | null; plugins: number };

export type CatalogEntry = {
  ref: string;
  collection: string;
  name: string;
  displayName: string;
  description: string;
  category: string | null;
  version: string | null;
  homepage: string | null;
  kind: "local" | "git" | "unsupported" | "missing";
  url: string | null;
  skills: number | null;
  commands: number | null;
  mcpServers: string[] | null;
  license: string | null;
  installed: boolean;
  installable: boolean;
};
export type CollectionView = { id: string; name: string; owner: string | null; origin: string; url: string | null; plugins: CatalogEntry[] };

export type McpServerPreview = {
  name: string;
  transport: string;
  commandLine: string;
  /** Where it connects to; an SSE server has an address and a command (newer servers). */
  url?: string | null;
  /** Starting it runs `commandLine` here; also true for SSE (newer servers). */
  runsProgram?: boolean;
  /** Whether that program is on this computer; null for a server that is only connected to (newer servers). */
  commandAvailable?: boolean | null;
  keys: string[];
  /** Variables or headers with their values, shown in full (newer servers). */
  env?: ReviewValue[];
  exists: boolean;
  imported: boolean;
  enabled: boolean;
  timeoutSecs?: number | null;
  problem: string | null;
  problemCode?: string;
  /** Settings of the plugin's file that nothing here follows, such as `cwd` (newer servers). */
  ignoredSettings?: string[];
  /** Auto-approvals in the plugin's file: never imported. */
  ignoredAutoApprove?: string[];
};
export type InstallResult =
  | { kind: "plugin"; plugin: PluginView; warnings: string[] }
  | { kind: "marketplace"; id: string; name: string; plugins: number };

export const METHOD = {
  list: "polymind.skills.list",
  catalog: "polymind.skills.catalog",
  install: "polymind.skills.install",
  uninstall: "polymind.skills.uninstall",
  setEnabled: "polymind.skills.setEnabled",
  marketAdd: "polymind.skills.marketplaceAdd",
  marketRemove: "polymind.skills.marketplaceRemove",
  mcpPreview: "polymind.skills.mcpPreview",
  mcpImport: "polymind.skills.mcpImport",
} as const;

let appRef: ApplicationContext | undefined;
let subscribed = false;

export const [plugins, setPlugins] = createSignal<PluginView[] | null>(null);
export const [skills, setSkills] = createSignal<SkillView[]>([]);
export const [markets, setMarkets] = createSignal<MarketView[]>([]);
export const [collections, setCollections] = createSignal<CollectionView[]>([]);
export const [dirs, setDirs] = createSignal<{ userDir: string | null; pluginsDir: string | null; bundledDir: string | null }>({ userDir: null, pluginsDir: null, bundledDir: null });
export const [loadError, setLoadError] = createSignal<string | null>(null);
export const [loading, setLoading] = createSignal(false);
export const [notice, setNotice] = createSignal<{ tone: "success" | "danger" | "info"; text: string } | null>(null);

export function bindApp(app: ApplicationContext) {
  appRef = app;
  trackGateway(app);
  if (!subscribed) {
    subscribed = true;
    app.gateway.subscribeEvents((e) => {
      if ((e as { event?: string }).event === "skills.changed") {
        void load(true);
      }
    });
  }
}

export function advertised(method: string): boolean {
  gatewayRevision(); // re-evaluate when the gateway `hello` arrives
  return appRef ? isGatewayMethodAdvertised(appRef.gateway.snapshot, method) === true : false;
}

export async function call<T>(method: string, params: unknown = {}): Promise<T> {
  const client = appRef?.gateway.snapshot.client;
  if (!client) {
    throw new Error(tl("notConnected"));
  }
  const res = await client.request<T>(method, params);
  // importing servers or removing a plugin with its servers says here which approvals are gone
  showServerNotices(res);
  return res;
}

export function say(tone: "success" | "danger" | "info", text: string) {
  setNotice({ tone, text });
  if (tone === "success") {
    setTimeout(() => setNotice((n) => (n?.text === text ? null : n)), 5000);
  }
}

const ERROR_TEXT: Record<SkillErrorCode, SkillStringKey> = {
  folder_not_found: "errFolderNotFound",
  not_marketplace: "errNotMarketplace",
  git_missing: "errGitMissing",
  git_failed: "errGitFailed",
  git_timeout: "errGitTimeout",
  only_https: "impOnlyHttps",
  no_content: "errNoContent",
  busy: "errBusy",
  name_taken: "errNameTaken",
  name_too_long: "errNameTooLong",
};

/** A failed call in the UI language: known reasons get a plain sentence, anything else keeps the server's text. */
export function errorText(e: unknown): string {
  const code = skillErrorCode(e);
  return code ? tl(ERROR_TEXT[code]) : tl("errOther", { message: formatUiError(e) });
}

export function fail(e: unknown) {
  say("danger", errorText(e));
}

let loadSeq = 0;

export async function load(quiet = false) {
  // a reload after an action and one from a `skills.changed` event can overlap: only the newest answer is shown
  const mine = ++loadSeq;
  if (!quiet) {
    setLoading(true);
  }
  try {
    if (!quiet) {
      setLoadError(null);
    }
    const [list, cat] = await Promise.all([
      call<{ skills: SkillView[]; plugins: PluginView[]; marketplaces: MarketView[]; userDir: string | null; pluginsDir: string | null; bundledDir: string | null }>(METHOD.list),
      call<{ collections: CollectionView[] }>(METHOD.catalog),
    ]);
    if (mine !== loadSeq) {
      return;
    }
    setLoadError(null);
    setPlugins(list.plugins);
    setSkills(list.skills);
    setMarkets(list.marketplaces);
    setDirs({ userDir: list.userDir, pluginsDir: list.pluginsDir, bundledDir: list.bundledDir });
    setCollections(cat.collections);
  } catch (e) {
    // a quiet reload keeps the list on screen; with nothing loaded yet its failure must still show
    if ((!quiet || plugins() === null) && mine === loadSeq) {
      // known reasons in the UI language (S2-06), anything else with the server's text
      setLoadError(errorText(e));
    }
  } finally {
    if (mine === loadSeq) {
      setLoading(false);
    }
  }
}

/** `replace`: the user agreed to replace a plugin of the same name from another source (`NAME_TAKEN`). */
export const installRef = (ref: string, replace = false) => call<InstallResult>(METHOD.install, { ref, ...(replace ? { replace } : {}) });
export const importFrom = (source: { path: string } | { url: string }, replace = false) =>
  call<InstallResult>(METHOD.install, { ...source, ...(replace ? { replace } : {}) });
/** `removeServers`: also delete the MCP servers imported from the plugin. The answer names those that stay. */
export const uninstallPlugin = (name: string, removeServers = false) =>
  call<{ mcpServersLeft?: string[] }>(METHOD.uninstall, { name, ...(removeServers ? { removeServers } : {}) });
export const setPluginEnabled = (name: string, enabled: boolean) => call(METHOD.setEnabled, { kind: "plugin", key: name, enabled });
export const setSkillEnabled = (key: string, enabled: boolean) => call(METHOD.setEnabled, { kind: "skill", key, enabled });
export const addMarketplace = (source: { path: string } | { url: string }) => call<InstallResult>(METHOD.marketAdd, source);
export const removeMarketplace = (id: string) => call(METHOD.marketRemove, { id });
export const mcpPreview = (plugin: string) => call<{ servers: McpServerPreview[] }>(METHOD.mcpPreview, { plugin });
/** `confirmedCommands`: the command lines the user saw. The server refuses (`commands_changed`) when these, an address
 * or a variable are not what its last `mcpPreview` showed this window. */
export const mcpImport = (plugin: string, names: string[], confirmedCommands: string[]) =>
  call<{ servers: { name: string; state: string; error?: string | null; toolCount: number }[]; errors: { name: string; message: string }[] }>(METHOD.mcpImport, {
    plugin,
    names,
    confirmed: true,
    confirmedCommands,
  });
