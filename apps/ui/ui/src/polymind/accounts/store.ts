// POLYMIND: Accounts & models state + gateway calls (`polymind.providers/keys/cli/models/aliases/routing.*`).
// Module level so the lists survive tab switches; reloaded when the server says `polymind.accounts.changed`.
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { serverCodeText } from "../common/server-errors.ts";
import { deleteNotice, type DeleteResult } from "./delete-result.ts";
import { ta } from "./strings.ts";

export type Tier = "free" | "local" | "subscription" | "paid";
export type Health = "unknown" | "ok" | "no_key" | "auth_error" | "rate_limited" | "down" | "not_installed";

export type KeyView = {
  label: string;
  masked: string;
  priority: number;
  enabled: boolean;
  cooldownUntil: number | null;
  lastError: string | null;
  fromEnv: boolean;
};

export type ProviderView = {
  id: string;
  displayName: string;
  kind: string;
  tier: Tier;
  /** "trial": a one-time or time-limited allowance. Sent by newer servers only; see logic.providerAllowance. */
  allowance?: "free" | "trial" | "paid" | null;
  /** An experimental CLI bridge. Sent by newer servers only; see logic.providerExperimental. */
  experimental?: boolean;
  /** Models this provider listed before and no longer lists, newest first (ms since epoch). Newer servers only. */
  delisted?: { id: string; since: number }[] | null;
  /** The same list as the server sends it (polymind_accounts.rs `delistedModels`); see logic.delistedSummary. */
  delistedModels?: { id: string; ref?: string; since: number }[] | null;
  /** Catalog providers for Studio only (image, video, speech): no chat models. Newer servers only; see logic.providerMediaOnly. */
  mediaOnly?: boolean;
  auth: "api_key" | "none" | "cli_login";
  baseUrl: string | null;
  signupUrl: string | null;
  docsUrl: string | null;
  description: string | null;
  apiKeyEnv: string | null;
  freeTier: { rpm?: number | null; rpd?: number | null; tpm?: number | null; tpd?: number | null; notes?: string | null } | null;
  builtin: boolean;
  enabled: boolean;
  health: Health;
  keys: KeyView[];
  modelCount: number;
  requestsToday: number;
  tokensToday: number;
  lastError: string | null;
  cli?: { command: string; loginSteps: string[]; interactiveLogin: boolean };
};

export type CliProblem = "sign_in_again" | "not_eligible";

export type CliView = {
  provider: string;
  displayName: string;
  command: string;
  installed: boolean;
  loggedIn: boolean | null;
  /** Why it is signed out, when known: an expired login or an account the service does not serve. */
  problem?: CliProblem | null;
  /** The check did not finish in time: nothing is known ("couldn't check"). */
  checkTimedOut?: boolean;
  version: string | null;
  loginSteps: string[];
  interactiveLogin: boolean;
  installUrl: string | null;
  docsUrl: string | null;
};

export type ModelView = {
  ref: string;
  id: string;
  provider: string;
  providerName: string;
  name: string;
  description: string | null;
  contextWindow: number | null;
  tools: boolean;
  vision: boolean;
  reasoning: boolean;
  free: boolean;
  /** "custom": a remote endpoint the user added; its terms are unknown. */
  kind: "free" | "local" | "subscription" | "paid" | "custom";
  tags: string[];
  providerEnabled: boolean;
  usable: boolean;
  /** The provider answered 404 / 410 for this model (retired or unknown): not offered for now. */
  unavailable?: boolean;
  pricePerMillion?: { input: number; output: number };
  stats?: { requests: number; errors: number; successRate: number | null; p50TtftMs: number | null; p50TokensPerSec: number | null };
};

export type Target = { ref: string; target: unknown };
export type Defaults = { model: Target; planModel: Target | null };

export type AliasView = {
  handle: string;
  kind: "model" | "auto" | "preset";
  target: string;
  fallbacks: string[];
  tags: string[];
  resolved: string | null;
};

export type RoutingPrefs = {
  sort: "free_first" | "price" | "throughput" | "latency" | "quality";
  order: string[];
  only: string[];
  ignore: string[];
  allowFallbacks: boolean;
  requireCapabilities: boolean;
  maxPriceInput: number | null;
  maxPriceOutput: number | null;
  freeOnly: boolean;
  /** Auto may use signed-in subscription CLIs. Absent on older servers (off). */
  autoSubscriptions?: boolean;
  /** Auto may use trial allowances. Absent on older servers (off). */
  autoTrial?: boolean;
};

export type PresetView = {
  slug: string;
  name: string;
  description?: string | null;
  models: string[];
  routing: RoutingPrefs;
  systemPrompt?: string | null;
  temperature?: number | null;
  maxTokens?: number | null;
  version: number;
  updatedAt: number;
};

export const METHOD = {
  providers: "polymind.providers.list",
  setEnabled: "polymind.providers.setEnabled",
  test: "polymind.providers.test",
  saveCustom: "polymind.providers.saveCustom",
  deleteCustom: "polymind.providers.deleteCustom",
  keyAdd: "polymind.keys.add",
  keyRemove: "polymind.keys.remove",
  keyPriority: "polymind.keys.setPriority",
  cli: "polymind.cli.detect",
  models: "polymind.models.list",
  modelsRefresh: "polymind.models.refresh",
  defaultsSet: "polymind.models.defaults.set",
  aliases: "polymind.aliases.list",
  aliasesSet: "polymind.aliases.set",
  aliasesReset: "polymind.aliases.reset",
  routing: "polymind.routing.get",
  routingSet: "polymind.routing.set",
  presetSave: "polymind.routing.presets.save",
  presetDelete: "polymind.routing.presets.delete",
  localRecommend: "polymind.local.recommend",
} as const;

let appRef: ApplicationContext | undefined;
let eventsBound = false;

export const [providers, setProviders] = createSignal<ProviderView[] | null>(null);
export const [clis, setClis] = createSignal<CliView[] | null>(null);
export const [models, setModels] = createSignal<ModelView[] | null>(null);
export const [defaults, setDefaults] = createSignal<Defaults | null>(null);
export const [aliases, setAliases] = createSignal<AliasView[] | null>(null);
export const [prefs, setPrefs] = createSignal<RoutingPrefs | null>(null);
export const [presets, setPresets] = createSignal<PresetView[]>([]);
export const [loadError, setLoadError] = createSignal<string | null>(null);
export const [notice, setNotice] = createSignal<{ tone: "success" | "danger"; text: string } | null>(null);

export function bindApp(app: ApplicationContext) {
  appRef = app;
  trackGateway(app);
  if (!eventsBound) {
    eventsBound = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    app.gateway.subscribeEvents((e) => {
      if ((e as { event?: string }).event !== "polymind.accounts.changed") {
        return;
      }
      clearTimeout(timer);
      timer = setTimeout(() => void reloadAll(true), 250);
    });
  }
}

export function advertised(method: string): boolean {
  gatewayRevision(); // re-evaluate when the gateway `hello` arrives
  return appRef ? isGatewayMethodAdvertised(appRef.gateway.snapshot, method) === true : false;
}

function call<T>(method: string, params: unknown = {}): Promise<T> {
  const client = appRef?.gateway.snapshot.client;
  if (!client) {
    return Promise.reject(new Error(ta("notConnected")));
  }
  return client.request<T>(method, params);
}

export function say(tone: "success" | "danger", text: string) {
  setNotice({ tone, text });
  if (tone === "success") {
    setTimeout(() => setNotice((n) => (n?.text === text ? null : n)), 3500);
  }
}

/** Text for a failed call: a known detail code (key_exists, provider_exists, key_*, unknown_model...) in the UI language
 * first, then the shared mapping of the server's text. */
export function errorText(e: unknown): string {
  const coded = serverCodeText(e);
  if (coded) {
    return coded;
  }
  const text = formatUiError(e);
  // the transport's own English text when the gateway is away: show the translated one
  return /\bgateway not connected\b/i.test(text) ? ta("notConnected") : text;
}

export function fail(e: unknown) {
  say("danger", errorText(e));
}

export async function loadProviders() {
  const r = await call<{ providers: ProviderView[] }>(METHOD.providers);
  setProviders(r.providers);
}

export async function loadClis() {
  const r = await call<{ clis: CliView[] }>(METHOD.cli);
  setClis(r.clis);
}

export async function loadModels() {
  const r = await call<{ models: ModelView[]; defaults: Defaults }>(METHOD.models);
  setModels(r.models);
  setDefaults(r.defaults);
}

export async function loadAliases() {
  const r = await call<{ aliases: AliasView[] }>(METHOD.aliases);
  setAliases(r.aliases);
}

export async function loadRouting(): Promise<RoutingPrefs> {
  const r = await call<{ prefs: RoutingPrefs; presets: PresetView[] }>(METHOD.routing);
  setPrefs(r.prefs);
  setPresets(r.presets);
  return r.prefs;
}

export async function reloadAll(quiet = false) {
  try {
    setLoadError(null);
    await Promise.all([loadProviders(), loadModels(), loadAliases(), loadRouting()]);
  } catch (e) {
    if (!quiet) {
      setLoadError(formatUiError(e));
    }
  }
}

function replaceProvider(p: ProviderView) {
  setProviders((list) => list?.map((x) => (x.id === p.id ? p : x)) ?? list);
}

/**
 * Switches a provider on or off. The switch moves at once; when saving fails it moves back to the saved state. (Only
 * re-reading the list did not move it back: the saved value had not changed, so the switch kept the user's click.)
 */
export async function setEnabled(id: string, enabled: boolean) {
  const before = providers()?.find((x) => x.id === id);
  if (before) {
    replaceProvider({ ...before, enabled });
  }
  try {
    replaceProvider(await call<ProviderView>(METHOD.setEnabled, { provider: id, enabled }));
  } catch (e) {
    fail(e);
    if (before) {
      replaceProvider(before);
    }
    await loadProviders().catch(() => undefined);
  }
}

export async function testProvider(id: string): Promise<{ ok: boolean; latencyMs: number; error: string | null }> {
  const r = await call<{ provider: ProviderView; ok: boolean; latencyMs: number; error: string | null }>(METHOD.test, { provider: id });
  replaceProvider(r.provider);
  return r;
}

/** The add forms send `isNew: true`, so the server refuses a label that is already taken (key_exists) instead of
 * silently replacing that key. */
export function keyAddParams(provider: string, apiKey: string, label: string) {
  return { provider, apiKey, isNew: true, ...(label.trim() ? { label: label.trim() } : {}) };
}

export async function addKey(provider: string, apiKey: string, label: string) {
  await call(METHOD.keyAdd, keyAddParams(provider, apiKey, label));
  await loadProviders();
}

export async function removeKey(provider: string, label: string) {
  await call(METHOD.keyRemove, { provider, label });
  await loadProviders();
}

export async function reorderKeys(provider: string, order: string[]) {
  replaceProvider(await call<ProviderView>(METHOD.keyPriority, { provider, order }));
}

type CustomInput = { id: string; displayName: string; baseUrl: string; apiKey: string; models: string[] };

/** "Add a server" sends `isNew: true`, so the server refuses an id that is already saved (provider_exists). */
export function saveCustomParams(input: CustomInput) {
  return { ...input, apiKey: input.apiKey || undefined, isNew: true };
}

export async function saveCustom(input: CustomInput) {
  await call(METHOD.saveCustom, saveCustomParams(input));
  await Promise.all([loadProviders(), loadModels()]);
}

/**
 * Loads again what a delete can change, then says what else it changed. That notice stays until it is closed: it is
 * about settings the user did not touch. The delete itself is done, so a failed load is shown as one.
 */
async function afterDelete(what: "provider" | "preset", name: string, result: DeleteResult, loads: Promise<unknown>[]) {
  const routing = loadRouting();
  await Promise.all([routing, ...loads]).catch((e: unknown) => setLoadError(formatUiError(e)));
  const text = deleteNotice(what, name, result, await routing.then((r) => r.only, () => undefined));
  if (text) {
    setNotice({ tone: "success", text });
  }
}

/** Deletes a custom provider; `name` is how the page shows it. */
export async function deleteCustom(id: string, name: string) {
  const result = await call<DeleteResult>(METHOD.deleteCustom, { id });
  // the server takes the provider out of the defaults, aliases, presets and routing lists that used it
  await afterDelete("provider", name, result, [loadProviders(), loadModels(), loadAliases()]);
}

/** Re-reads every provider's model list; resolves to the number of models now in the catalog. */
export async function refreshModels(): Promise<number> {
  const r = await call<{ models: ModelView[]; defaults: Defaults }>(METHOD.modelsRefresh);
  setModels(r.models);
  setDefaults(r.defaults);
  await loadProviders();
  return r.models.length;
}

export async function setDefaultModel(patch: { model?: string; planModel?: string | null }) {
  const d = await call<Defaults>(METHOD.defaultsSet, patch);
  setDefaults(d);
}

export type AliasInput = { handle: string; kind: AliasView["kind"]; target: string; fallbacks: string[]; tags: string[] };

export async function saveAliases(list: AliasInput[]) {
  const r = await call<{ aliases: AliasView[] }>(METHOD.aliasesSet, { aliases: list });
  setAliases(r.aliases);
}

export async function resetAliases() {
  const r = await call<{ aliases: AliasView[] }>(METHOD.aliasesReset);
  setAliases(r.aliases);
}

export async function saveRouting(next: RoutingPrefs) {
  const r = await call<{ prefs: RoutingPrefs; presets: PresetView[] }>(METHOD.routingSet, { prefs: next });
  setPrefs(r.prefs);
  setPresets(r.presets);
}

export async function savePreset(input: {
  slug: string;
  name: string;
  description: string;
  models: string[];
  routing: RoutingPrefs;
  systemPrompt: string;
  temperature: number | null;
  maxTokens: number | null;
}) {
  await call(METHOD.presetSave, {
    ...input,
    description: input.description || undefined,
    systemPrompt: input.systemPrompt || undefined,
    temperature: input.temperature ?? undefined,
    maxTokens: input.maxTokens ?? undefined,
  });
  await loadRouting();
}

/** Deletes a preset; `name` is how the page shows it. */
export async function deletePreset(slug: string, name: string) {
  const result = await call<DeleteResult>(METHOD.presetDelete, { slug });
  // the server puts a default or plan model that used it back, and aliases to it stop being usable
  await afterDelete("preset", name, result, [loadModels(), loadAliases()]);
}

export function formatCount(n: number): string {
  if (n >= 1_000_000) {
    return `${+(n / 1_000_000).toFixed(n >= 10_000_000 ? 0 : 1)}M`;
  }
  if (n >= 1000) {
    return `${Math.round(n / 1000)}K`;
  }
  return String(n);
}
