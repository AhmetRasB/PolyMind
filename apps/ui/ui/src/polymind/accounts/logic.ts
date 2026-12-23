// POLYMIND: pure helpers for the Accounts & models page (no Solid, no i18n: easy to test).

/** Sentences that talk about money: amounts, credits, balances, cards, billing. Polymind does not feature billing. */
const MONEY =
  /[$€£]\s?\d|\d\s?(?:usd|eur|dollars?|euros?)\b|\b(?:usd|eur)\b|\bcredits?\b|\bbalance\b|\bpurchase[sd]?\b|\bpayments?\b|\bbill(?:ed|ing|s)?\b|\bcards?\b|\bpay[- ]as[- ]you[- ]go\b|\bpay per use\b|\bpaid plans?\b|\bprepaid\b|\btop[- ]?ups?\b|\bHTTP\s*40[0-9]\b|\d\s?\$|kredi|bakiye|ödeme|fatura|\bkart|ücretli|kullandıkça öde/i;

/**
 * Remove the sentences of a provider description that mention money, so the card shows what the provider is for
 * and not what it costs. Returns null when nothing is left.
 */
export function sanitizeDescription(text: string | null | undefined): string | null {
  if (!text) {
    return null;
  }
  const parts = text
    .split(/(?<=[.;!?])\s+|\s+[—–]\s+/)
    .map((s) => s.trim().replace(/\bPaid API key\b/i, "API key"))
    .filter(Boolean);
  const kept = parts.filter((s) => !MONEY.test(s));
  return kept.length === 0 ? null : joinSentences(kept, "en");
}

/** Joins kept sentences; one that now follows a full stop (its predecessor was dropped) starts with a capital. */
export function joinSentences(parts: string[], locale: string): string | null {
  const out: string[] = [];
  for (const part of parts) {
    const prev = out[out.length - 1];
    out.push(prev !== undefined && /[.!?]$/.test(prev) ? part.charAt(0).toLocaleUpperCase(locale) + part.slice(1) : part);
  }
  return tidyEnd(out.join(" "));
}

/** A sentence cut at a semicolon (its second half was dropped) ends with a full stop instead. */
export function tidyEnd(text: string): string | null {
  const out = text.trim().replace(/;$/, ".");
  return out.length > 0 ? out : null;
}

/** The "Free tier" note: drop a duplicated "Free tier:" prefix (the label is added by the UI) and any money talk. */
export function cleanFreeTierNote(note: string | null | undefined): string | null {
  const stripped = (note ?? "").replace(/^\s*(?:free tier\s*[:\-–]\s*)+/i, "");
  return sanitizeDescription(stripped);
}

export type CliLike =
  | { installed: boolean; loggedIn: boolean | null; problem?: "sign_in_again" | "not_eligible" | null; checkTimedOut?: boolean }
  | undefined;
export type ProviderLike = {
  enabled: boolean;
  health: string;
  auth: "api_key" | "none" | "cli_login";
  keys: { cooldownUntil: number | null; enabled: boolean }[];
  lastError?: string | null;
};

/** The health detail pm-router writes when a saved key is in the store but the keychain does not give it back (S1-30). */
const KEY_UNREADABLE_PREFIX = "key_unreadable";

/** A saved key the system keychain could not give back: not the same as "no key added" (S1-30). */
export function keyUnreadable(p: { health: string; keys: readonly unknown[]; lastError?: string | null }): boolean {
  return p.health === "no_key" && p.keys.length > 0 && (p.lastError ?? "").trimStart().startsWith(KEY_UNREADABLE_PREFIX);
}
export type StatusKey =
  | "off"
  | "cooling"
  | "working"
  | "rejected"
  | "rate_limited"
  | "down"
  | "no_key"
  | "key_unreadable"
  | "not_installed"
  | "key_saved"
  | "needs_sign_in"
  | "sign_in_again"
  | "not_eligible"
  | "signed_in"
  | "sign_in_unknown"
  | "check_timed_out"
  | "ready";

/** When every enabled key is cooling down: the earliest moment one comes back. A disabled key never counts. */
export function coolingUntil(p: ProviderLike, now = Date.now()): number | null {
  const enabled = p.keys.filter((k) => k.enabled);
  const active = enabled.filter((k) => k.cooldownUntil && k.cooldownUntil > now);
  return active.length > 0 && active.length === enabled.length ? Math.min(...active.map((k) => k.cooldownUntil as number)) : null;
}

/**
 * Keys the user can reorder (environment keys are fixed) and the new order after moving `label` one step.
 * Returns null when the move is not possible (unknown key, environment key, already at the edge).
 */
export function movedKeyOrder(keys: { label: string; fromEnv: boolean }[], label: string, dir: -1 | 1): string[] | null {
  const order = keys.filter((k) => !k.fromEnv).map((k) => k.label);
  const i = order.indexOf(label);
  const j = i + dir;
  if (i < 0 || j < 0 || j >= order.length) {
    return null;
  }
  [order[i], order[j]] = [order[j]!, order[i]!];
  return order;
}

/**
 * One status for the list row. A CLI provider takes it from the same detection the opened panel shows
 * (installed / signed in), so the row and the panel can never disagree.
 */
export function providerStatus(p: ProviderLike, cli: CliLike, now = Date.now()): StatusKey {
  if (!p.enabled && p.health !== "no_key" && p.health !== "not_installed") {
    return "off";
  }
  if (p.auth === "cli_login") {
    if (!cli) {
      return "sign_in_unknown";
    }
    // a slow tool that did not answer: say "couldn't check", never "not installed" or "signed out"
    if (cli.checkTimedOut && cli.loggedIn === null) {
      return "check_timed_out";
    }
    if (!cli.installed) {
      return "not_installed";
    }
    if (cli.problem === "sign_in_again" || cli.problem === "not_eligible") {
      return cli.problem;
    }
    if (cli.loggedIn === false) {
      return "needs_sign_in";
    }
  }
  if (coolingUntil(p, now)) {
    return "cooling";
  }
  switch (p.health) {
    case "ok":
      return p.auth === "cli_login" ? (cli?.loggedIn === true ? "signed_in" : "sign_in_unknown") : "working";
    case "auth_error":
      return "rejected";
    case "rate_limited":
      return "rate_limited";
    case "down":
      return "down";
    case "no_key":
      return keyUnreadable(p) ? "key_unreadable" : "no_key";
    case "not_installed":
      return "not_installed";
    default:
      break;
  }
  if (p.auth === "api_key") {
    return p.keys.length > 0 ? "key_saved" : "no_key";
  }
  if (p.auth === "cli_login") {
    return cli?.loggedIn === true ? "signed_in" : "sign_in_unknown";
  }
  return "ready";
}

/** Failed "Test connection": the server's message, else a meaningful fallback (never a bare "?"). */
export function testFailureText(error: string | null | undefined, fallback: string): string {
  const e = (error ?? "").trim();
  return e && e !== "?" ? e : fallback;
}

export type RoutingLike = {
  sort: string;
  order: string[];
  only: string[];
  ignore: string[];
  allowFallbacks: boolean;
  requireCapabilities: boolean;
  maxPriceInput: number | null;
  maxPriceOutput: number | null;
  freeOnly: boolean;
  /** Auto may use signed-in subscription CLIs (older servers do not send it: off). */
  autoSubscriptions?: boolean;
  /** Auto may use trial allowances (older servers do not send it: off). */
  autoTrial?: boolean;
};

export function sameRouting(a: RoutingLike | null | undefined, b: RoutingLike | null | undefined): boolean {
  if (!a || !b) {
    return a === b;
  }
  const list = (x: string[], y: string[]) => x.length === y.length && x.every((v, i) => v === y[i]);
  return (
    a.sort === b.sort &&
    a.allowFallbacks === b.allowFallbacks &&
    a.requireCapabilities === b.requireCapabilities &&
    a.freeOnly === b.freeOnly &&
    Boolean(a.autoSubscriptions) === Boolean(b.autoSubscriptions) &&
    Boolean(a.autoTrial) === Boolean(b.autoTrial) &&
    a.maxPriceInput === b.maxPriceInput &&
    a.maxPriceOutput === b.maxPriceOutput &&
    list(a.order, b.order) &&
    list(a.only, b.only) &&
    list(a.ignore, b.ignore)
  );
}

/** Does this provider need a key at all? Key-less providers show "No key needed" instead of "Get a key". */
export function needsKey(p: { auth: "api_key" | "none" | "cli_login" }): boolean {
  return p.auth === "api_key";
}

/** The ref an alias resolves to, or null when that model cannot run now (its provider is not set up): "no usable target". */
export function usableResolved(
  ref: string | null,
  models: { ref: string; usable: boolean; provider: string; kind: string }[] | null | undefined,
  clis: { provider: string; installed: boolean; loggedIn: boolean | null }[] | null | undefined,
): string | null {
  if (!ref) {
    return null;
  }
  const m = models?.find((x) => x.ref === ref);
  return m && !modelPickable(m, clis) ? null : ref;
}

/**
 * A model is offered as a default only when it can actually run now: its provider is set up and, for a command line
 * tool, the tool is installed and not known to be signed out.
 */
export function modelPickable(
  m: { usable: boolean; provider: string; kind: string; unavailable?: boolean },
  clis: { provider: string; installed: boolean; loggedIn: boolean | null }[] | null | undefined,
): boolean {
  if (!m.usable || m.unavailable) {
    return false;
  }
  if (m.kind !== "subscription") {
    return true;
  }
  const cli = clis?.find((c) => c.provider === m.provider);
  return cli ? cli.installed && cli.loggedIn !== false : true;
}

export type NotReadyReason = "modelGone" | "providerOff" | "cliNotReady" | "needsSetup";

/**
 * Why a model cannot be picked now, for the hint next to it: the provider retired it, its provider is switched off
 * (the key is still there), its command line tool is missing or signed out, or the provider is not set up.
 */
export function notReadyReason(
  m: { usable: boolean; provider: string; kind: string; unavailable?: boolean; providerEnabled?: boolean },
  clis: { provider: string; installed: boolean; loggedIn: boolean | null }[] | null | undefined,
): NotReadyReason | null {
  if (modelPickable(m, clis)) {
    return null;
  }
  if (m.unavailable) {
    return "modelGone";
  }
  if (m.kind === "subscription") {
    const cli = clis?.find((c) => c.provider === m.provider);
    if (cli && (!cli.installed || cli.loggedIn === false)) {
      return "cliNotReady";
    }
  }
  if (m.providerEnabled === false) {
    return "providerOff";
  }
  return "needsSetup";
}

/**
 * Search text folded so a Turkish keyboard and accents do not get in the way: "İ", "I", "ı" and "i" all match, and
 * "Ücretsiz" is found by "ucretsiz".
 */
export function foldSearch(text: string): string {
  return text
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replace(/ı/g, "i")
    .toLowerCase()
    .replace(/\s+/g, " ")
    .trim();
}

/** Does `haystack` contain the folded `query`? An empty query matches everything. */
export function searchMatches(haystack: string, query: string): boolean {
  const q = foldSearch(query);
  return q === "" || foldSearch(haystack).includes(q);
}

/** The next moment a key's cooldown ends (any key, enabled or not), so the page can refresh its status then. */
export function nextCooldownEnd(keys: { cooldownUntil: number | null }[], now = Date.now()): number | null {
  const ends = keys.map((k) => k.cooldownUntil).filter((t): t is number => typeof t === "number" && t > now);
  return ends.length > 0 ? Math.min(...ends) : null;
}

// ------------------------------------------------------------------ form checks
// They mirror the rules of the server (`polymind.keys.add`, `providers.saveCustom`, `aliases.set`,
// `routing.presets.save` in pm-ui-server polymind_accounts.rs and pm-router) so the reader gets a translated message
// before the call, and they stop an "add" form from silently replacing something that already exists.

const KEY_LABEL_RE = /^[A-Za-z0-9 ._-]{1,40}$/;
const ID_RE = /^[A-Za-z0-9._-]{1,48}$/;
const HANDLE_RE = /^[A-Za-z0-9_-]{1,32}$/;

export type KeyFormProblem = "keyValueBad" | "keyLabelBad" | "keyLabelTaken";

/** The "Add key" form. An empty key is not a problem here: the button stays disabled. */
export function keyFormProblem(input: { value: string; label: string; existingLabels: readonly string[] }): KeyFormProblem | null {
  const key = input.value.trim();
  if (key.length > 4096 || /\s/.test(key)) {
    return "keyValueBad";
  }
  const label = input.label.trim();
  if (label) {
    if (label === "env" || !KEY_LABEL_RE.test(label)) {
      return "keyLabelBad";
    }
    if (input.existingLabels.includes(label)) {
      return "keyLabelTaken";
    }
  }
  return null;
}

export type CustomFormProblem = "customIdBad" | "customIdReserved" | "customIdTaken" | "customUrlBad" | "customUrlLogin";

/** First parts of a model ref that already mean something else ("polymind/auto", "preset/<slug>"). */
const RESERVED_IDS: ReadonlySet<string> = new Set(["polymind", "preset", "auto"]);

/** The "Add endpoint" form. The server lowercases the id, so "My-Server" and "my-server" are the same endpoint. */
export function customEndpointProblem(input: { id: string; baseUrl: string; existingIds: readonly string[] }): CustomFormProblem | null {
  const id = input.id.trim();
  if (!ID_RE.test(id)) {
    return "customIdBad";
  }
  const lower = id.toLowerCase();
  if (RESERVED_IDS.has(lower) || /^\.+$/.test(lower)) {
    return "customIdReserved";
  }
  if (input.existingIds.some((x) => x.toLowerCase() === lower)) {
    return "customIdTaken";
  }
  const url = URL.parse(input.baseUrl.trim().replace(/\/+$/, ""));
  if (!url || (url.protocol !== "http:" && url.protocol !== "https:") || !url.hostname) {
    return "customUrlBad";
  }
  // A password in the address would be saved as plain text and shown in every window: it belongs in the key field.
  if (url.username || url.password) {
    return "customUrlLogin";
  }
  return null;
}

/** Text typed as a list: commas, semicolons, spaces or line breaks separate the items; duplicates are dropped. */
export function splitList(text: string): string[] {
  return [...new Set(text.split(/[\s,;]+/).filter(Boolean))];
}

/**
 * Provider ids typed as a list, in lower case. Ids are plain ASCII, so the capitals of a Turkish keyboard fold to "i":
 * "GEMİNİ" is "gemini" (toLowerCase alone leaves an invisible combining dot behind, an id that never matches).
 */
export function providerIdList(text: string): string[] {
  return splitList(text.replace(/[İı]/g, "i").toLowerCase());
}

/** The ids of a routing list that are no provider Polymind knows. Empty while the providers are not loaded. */
export function unknownProviderIds(ids: readonly string[], providers: readonly { id: string }[] | null | undefined): string[] {
  if (!providers || providers.length === 0) {
    return [];
  }
  const known = new Set(providers.map((p) => p.id.toLowerCase()));
  return ids.filter((id) => !known.has(id));
}

/** What the "Auto (free first)" entry saves: Auto limited to free models, the setting of a fresh install. */
export const AUTO_FREE_REF = "polymind/free";
/** Auto over every model. Never offered, only shown when it is what is saved (older versions saved it by mistake). */
export const AUTO_ANY_REF = "polymind/auto";

/**
 * The menu value of a saved default. The server may write both kinds of Auto as "polymind/auto": the tags of the saved
 * target tell them apart, so picking "Auto (free first)" again really brings the free-only Auto back.
 */
export function defaultMenuValue(saved: { ref: string; target?: unknown } | null | undefined): string {
  if (!saved?.ref) {
    return AUTO_FREE_REF;
  }
  if (saved.ref !== AUTO_ANY_REF) {
    return saved.ref;
  }
  const tags = (saved.target as { tags?: unknown } | null | undefined)?.tags;
  return Array.isArray(tags) && !tags.includes("free") ? AUTO_ANY_REF : AUTO_FREE_REF;
}

/** "provider/model" with both halves present, like `ModelRef::from_str`. */
export function isModelRef(text: string): boolean {
  const s = text.trim();
  const i = s.indexOf("/");
  return i > 0 && i < s.length - 1;
}

export type AliasDraftLike = { handle: string; kind: "model" | "auto" | "preset"; target: string; fallbacks: string[] };
export type AliasProblem =
  | { key: "aliasHandleEmpty" }
  | { key: "aliasHandleBad"; handle: string }
  | { key: "aliasHandleTaken"; handle: string }
  | { key: "aliasTargetBad"; handle: string; ref: string }
  | { key: "aliasFallbackBad"; handle: string; ref: string }
  | { key: "aliasPresetMissing"; handle: string };

/** First problem of the alias list. Handles compare like the server stores them: without "@", lowercased. */
export function aliasProblem(list: readonly AliasDraftLike[]): AliasProblem | null {
  const seen = new Set<string>();
  for (const a of list) {
    const handle = a.handle.trim().replace(/^@/, "").toLowerCase();
    if (!handle) {
      return { key: "aliasHandleEmpty" };
    }
    if (!HANDLE_RE.test(handle)) {
      return { key: "aliasHandleBad", handle: a.handle.trim() };
    }
    if (seen.has(handle)) {
      return { key: "aliasHandleTaken", handle };
    }
    seen.add(handle);
    if (a.kind === "model") {
      if (!isModelRef(a.target)) {
        return { key: "aliasTargetBad", handle, ref: a.target.trim() };
      }
      // The server silently drops a fallback it cannot parse; say so instead.
      const bad = a.fallbacks.find((f) => !isModelRef(f));
      if (bad !== undefined) {
        return { key: "aliasFallbackBad", handle, ref: bad };
      }
    } else if (a.kind === "preset" && !a.target.trim().replace(/^preset\//, "")) {
      return { key: "aliasPresetMissing", handle };
    }
  }
  return null;
}

export type PresetProblem =
  | { key: "presetSlugBad" }
  | { key: "presetSlugTaken" }
  | { key: "presetModelsMissing" }
  | { key: "presetModelBad"; ref: string }
  | { key: "presetTemperatureBad" }
  | { key: "presetMaxTokensBad" };

/** Parses a decimal typed with either "." or "," ("0,7"). Empty is null; anything else that is not a number is NaN. */
export function parseDecimal(text: string): number | null {
  const s = text.trim();
  if (s === "") {
    return null;
  }
  return /^[+]?(\d+([.,]\d*)?|[.,]\d+)$/.test(s) ? Number(s.replace(",", ".")) : Number.NaN;
}

/** The preset editor. A new preset may not reuse a saved slug: saving would replace that preset. */
export function presetProblem(input: {
  isNew: boolean;
  slug: string;
  models: readonly string[];
  temperature: string;
  maxTokens: string;
  existingSlugs: readonly string[];
}): PresetProblem | null {
  const slug = input.slug.trim();
  if (!ID_RE.test(slug)) {
    return { key: "presetSlugBad" };
  }
  if (input.isNew && input.existingSlugs.includes(slug)) {
    return { key: "presetSlugTaken" };
  }
  if (input.models.length === 0) {
    return { key: "presetModelsMissing" };
  }
  const bad = input.models.find((m) => !isModelRef(m));
  if (bad !== undefined) {
    return { key: "presetModelBad", ref: bad };
  }
  const t = parseDecimal(input.temperature);
  if (t !== null && (Number.isNaN(t) || t < 0 || t > 2)) {
    return { key: "presetTemperatureBad" };
  }
  const m = parseDecimal(input.maxTokens);
  if (m !== null && (Number.isNaN(m) || !Number.isInteger(m) || m < 1 || m > 4_294_967_295)) {
    return { key: "presetMaxTokensBad" };
  }
  return null;
}

/** Labels the router puts in a model's tags (pm_types::model_label), in display order. */
export type ModelLabel = "trial" | "experimental" | "best-effort" | "unverified";
const MODEL_LABELS: readonly ModelLabel[] = ["trial", "experimental", "best-effort", "unverified"];

export function modelLabels(m: { tags?: readonly string[] | null }): ModelLabel[] {
  const tags = m.tags ?? [];
  return MODEL_LABELS.filter((l) => tags.includes(l));
}

/** The date a free model was last checked (`verified:YYYY-MM-DD` tag), if any. */
export function verifiedDate(m: { tags?: readonly string[] | null }): string | null {
  const tag = (m.tags ?? []).find((t) => /^verified:\d{4}-\d{2}-\d{2}$/.test(t));
  return tag ? tag.slice("verified:".length) : null;
}

/**
 * A provider's allowance: what the server says (`allowance`, or a `tier` of "trial"), else whether its models carry
 * the "trial" label. Older servers send neither: then it follows the tier.
 */
export function providerAllowance(
  p: { id: string; tier: string; allowance?: string | null },
  models: readonly { provider: string; tags?: readonly string[] | null }[] | null | undefined,
): "free" | "trial" | "paid" | null {
  if (p.allowance === "free" || p.allowance === "trial" || p.allowance === "paid") {
    return p.allowance;
  }
  if (p.tier === "trial" || (models ?? []).some((m) => m.provider === p.id && (m.tags ?? []).includes("trial"))) {
    return "trial";
  }
  return p.tier === "free" ? "free" : p.tier === "paid" ? "paid" : null;
}

/** An experimental CLI bridge: the server says so, or its models carry the "experimental" label. */
export function providerExperimental(
  p: { id: string; experimental?: boolean | null },
  models: readonly { provider: string; tags?: readonly string[] | null }[] | null | undefined,
): boolean {
  return p.experimental === true || (models ?? []).some((m) => m.provider === p.id && (m.tags ?? []).includes("experimental"));
}

/** Built-in catalog providers marked `"mediaOnly": true` (catalog/providers.json), for servers that do not say so. */
const MEDIA_ONLY_IDS: ReadonlySet<string> = new Set(["fal", "replicate", "runway", "elevenlabs"]);

/** A provider for Studio only (S2-127): the server says so, or it is one of the built-in media-only catalog entries. */
export function providerMediaOnly(p: { id: string; builtin: boolean; mediaOnly?: boolean | null }): boolean {
  return p.mediaOnly === true || (p.mediaOnly == null && p.builtin && MEDIA_ONLY_IDS.has(p.id));
}

/** How many delisted model names the provider card shows before "N more". */
const DELISTED_SHOWN = 5;

/**
 * The models a provider no longer lists (S1-60), newest first, as one short line: the first DELISTED_SHOWN names
 * and how many more are hidden. Null when there are none or the server does not send them.
 */
export function delistedSummary(
  p: { delisted?: readonly { id: string; since: number }[] | null; delistedModels?: readonly { id: string; since: number }[] | null },
): { names: string[]; more: number } | null {
  // the server sends `delistedModels: [{ id, ref, since }]` (polymind_accounts.rs provider_with); `delisted` is the older name
  const list = (p.delistedModels ?? p.delisted ?? []).filter((d) => typeof d?.id === "string" && d.id.trim() !== "");
  if (list.length === 0) {
    return null;
  }
  const sorted = [...list].sort((a, b) => (b.since ?? 0) - (a.since ?? 0) || a.id.localeCompare(b.id));
  return { names: sorted.slice(0, DELISTED_SHOWN).map((d) => d.id), more: Math.max(0, sorted.length - DELISTED_SHOWN) };
}

/**
 * What still points at preset `slug` (aliases, the default and plan models), so deleting it can warn first: those
 * would stop working. Targets read `preset/<slug>` (convert.rs target_to_string).
 */
export function presetUsers(
  slug: string,
  aliases: readonly { handle: string; target: string; fallbacks?: readonly string[] }[] | null,
  defaults: { model: { ref: string }; planModel: { ref: string } | null } | null,
): { aliases: string[]; defaultModel: boolean; planModel: boolean } {
  return usersOf((ref) => ref === `preset/${slug}`, aliases, defaults);
}

/** The same for a custom provider: everything that points at one of its models (`<id>/<model>`). */
export function providerUsers(id: string, aliases: Parameters<typeof presetUsers>[1], defaults: Parameters<typeof presetUsers>[2]): ReturnType<typeof presetUsers> {
  return usersOf((ref) => ref.startsWith(`${id}/`), aliases, defaults);
}

function usersOf(uses: (ref: string) => boolean, aliases: Parameters<typeof presetUsers>[1], defaults: Parameters<typeof presetUsers>[2]): ReturnType<typeof presetUsers> {
  return {
    aliases: (aliases ?? []).filter((a) => uses(a.target) || (a.fallbacks ?? []).some(uses)).map((a) => `@${a.handle}`),
    defaultModel: defaults ? uses(defaults.model.ref) : false,
    planModel: defaults?.planModel ? uses(defaults.planModel.ref) : false,
  };
}

/** The aliases (as typed) that use one of the models or presets the server refused, so the message can name the rows. */
export function aliasesUsing(refs: unknown, list: readonly { handle: string; kind: string; target: string; fallbacks: readonly string[] }[]): string[] {
  const refused = new Set(Array.isArray(refs) ? refs.filter((r): r is string => typeof r === "string") : []);
  // a preset is typed as its slug alone, or as preset/<slug>
  const target = (a: { kind: string; target: string }) => (a.kind === "preset" ? `preset/${a.target.replace(/^preset\//, "")}` : a.target);
  return list.filter((a) => refused.has(target(a)) || a.fallbacks.some((f) => refused.has(f))).map((a) => `@${a.handle}`);
}
