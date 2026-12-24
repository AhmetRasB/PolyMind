// POLYMIND: what the server changed when a custom provider or a preset was deleted (`defaultsReset` and the lists next
// to it, polymind_accounts.rs `delete_custom` and `presets_delete`), as sentences for the notice of the page.
import { getLocale } from "../../lib/reactive/i18n.ts";

/** The answer of `polymind.providers.deleteCustom` and `polymind.routing.presets.delete`. Older servers send less. */
export type DeleteResult = {
  /** "model" and "planModel": defaults that used what was deleted. */
  defaultsReset?: string[];
  /** Defaults that only lost a fallback model. */
  fallbacksCleaned?: string[];
  /** Provider lists of the routing settings it was in: "only", "ignore", "order". */
  routingCleaned?: string[];
  aliasesChanged?: string[];
  aliasesRemoved?: string[];
  presetsChanged?: string[];
  presetsWithoutModel?: string[];
  /** Names of what still uses its models (or the preset) and was left as it is. */
  automationsUsing?: string[];
  channelsUsing?: string[];
  templatesUsing?: string[];
  agentsUsing?: string[];
  /** Projects with a council role on one of its models; the server names the default roles too. */
  councilProjectsUsing?: string[];
  /** Command-line agents of the council whose pinned model is one of its models. */
  councilPinsUsing?: string[];
};

type Entry = readonly [en: string, tr: string];
const TEXT = {
  deleted: ["“{name}” was deleted.", "“{name}” silindi."],
  model: ["The default model is Auto (free first) again.", "Varsayılan model yeniden Otomatik (önce ücretsiz) oldu."],
  planModel: ["Plan mode uses the default model again.", "Plan modu yeniden varsayılan modeli kullanıyor."],
  fallbacks: ["Its models were taken out of the fallbacks of the default models.", "Modelleri, varsayılan modellerin yedeklerinden çıkarıldı."],
  routing: ["It was taken out of the provider lists on the Routing tab.", "Yönlendirme sekmesindeki sağlayıcı listelerinden çıkarıldı."],
  onlyEmpty: ["The “only these providers” list is empty now, so every provider can be used.", "“Yalnızca bu sağlayıcılar” listesi artık boş; bu yüzden her sağlayıcı kullanılabilir."],
  aliasesChanged: ["These aliases go on with their other models: {names}.", "Bu takma adlar öteki modelleriyle devam ediyor: {names}."],
  aliasesRemoved: ["These aliases had no other model and were removed: {names}.", "Bu takma adların başka modeli yoktu, kaldırıldılar: {names}."],
  presetsChanged: ["These presets were changed too: {names}.", "Bu ön ayarlar da değişti: {names}."],
  presetsWithoutModel: ["These presets have no usable model now; edit them: {names}.", "Bu ön ayarların artık kullanılabilir modeli yok; onları düzenleyin: {names}."],
  automationsUsing: ["These automations still use its models; pick another model for them: {names}.", "Bu otomasyonlar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: {names}."],
  channelsUsing: ["These channels still use its models; pick another model for them: {names}.", "Bu kanallar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: {names}."],
  templatesUsing: ["These templates still use its models; pick another model for them: {names}.", "Bu şablonlar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: {names}."],
  agentsUsing: ["These agents still use its models; pick another model for them: {names}.", "Bu ajanlar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: {names}."],
  automationsPreset: ["These automations still use this preset; pick a model for them: {names}.", "Bu otomasyonlar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: {names}."],
  channelsPreset: ["These channels still use this preset; pick a model for them: {names}.", "Bu kanallar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: {names}."],
  templatesPreset: ["These templates still use this preset; pick a model for them: {names}.", "Bu şablonlar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: {names}."],
  agentsPreset: ["These agents still use this preset; pick a model for them: {names}.", "Bu ajanlar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: {names}."],
  councilProjectsUsing: ["Council roles still use its models; pick another model for the roles of: {names}.", "Konsey rolleri hâlâ onun modellerini kullanıyor; şunların rolleri için başka bir model seçin: {names}."],
  councilPinsUsing: ["These council agents are pinned to one of its models; check their model: {names}.", "Bu konsey ajanları onun modellerinden birine sabitlenmiş; modellerini kontrol edin: {names}."],
  askAliases: [
    "Aliases that use it go on with their other models, or are removed when they have none: {names}.",
    "Onu kullanan takma adlar öteki modelleriyle devam eder; başka modeli olmayanlar kaldırılır: {names}.",
  ],
} satisfies Record<string, Entry>;

/** Most names listed in one sentence. */
const MAX_NAMES = 8;

function say(key: keyof typeof TEXT, values: Record<string, string> = {}): string {
  return TEXT[key][getLocale() === "tr" ? 1 : 0].replace(/\{(\w+)\}/gu, (all, k: string) => values[k] ?? all);
}

const list = (value: unknown): string[] => (Array.isArray(value) ? value.filter((v): v is string => typeof v === "string" && v !== "") : []);

function nameList(names: readonly string[]): string {
  const rest = names.length - MAX_NAMES;
  return names.slice(0, MAX_NAMES).join(", ") + (rest > 0 ? ` +${rest}` : "");
}

/**
 * The notice after a delete, or null when nothing else changed (the row is gone, that says enough). `only` is the
 * "only these providers" list as it is now.
 */
export function deleteNotice(what: "provider" | "preset", name: string, result: DeleteResult | null | undefined, only: readonly string[] | undefined): string | null {
  const preset = what === "preset";
  const reset = list(result?.defaultsReset);
  const routing = list(result?.routingCleaned);
  const named = (
    key:
      | "aliasesChanged"
      | "aliasesRemoved"
      | "presetsChanged"
      | "presetsWithoutModel"
      | "automationsUsing"
      | "channelsUsing"
      | "templatesUsing"
      | "agentsUsing"
      | "councilProjectsUsing"
      | "councilPinsUsing",
    mark = "",
    text: keyof typeof TEXT = key,
  ) => {
    const names = list(result?.[key]);
    return names.length > 0 ? [say(text, { names: nameList(names.map((n) => mark + n)) })] : [];
  };
  const notes = [
    ...(reset.includes("model") ? [say("model")] : []),
    ...(reset.includes("planModel") ? [say("planModel")] : []),
    ...(list(result?.fallbacksCleaned).length > 0 ? [say("fallbacks")] : []),
    ...(routing.length > 0 ? [say("routing")] : []),
    ...(routing.includes("only") && only?.length === 0 ? [say("onlyEmpty")] : []),
    ...named("aliasesChanged", "@"),
    ...named("aliasesRemoved", "@"),
    ...named("presetsChanged"),
    ...named("presetsWithoutModel"),
    // a preset has no models of its own to speak of
    ...named("automationsUsing", "", preset ? "automationsPreset" : undefined),
    ...named("channelsUsing", "", preset ? "channelsPreset" : undefined),
    ...named("templatesUsing", "", preset ? "templatesPreset" : undefined),
    ...named("agentsUsing", "", preset ? "agentsPreset" : undefined),
    ...named("councilProjectsUsing"),
    ...named("councilPinsUsing"),
  ];
  return notes.length > 0 ? [say("deleted", { name }), ...notes].join(" ") : null;
}

/** The sentence of the delete question for the aliases (with their @) that use a custom provider. */
export function aliasesQuestion(names: readonly string[]): string {
  return say("askAliases", { names: nameList(names) });
}
