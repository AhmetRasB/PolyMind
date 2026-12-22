// POLYMIND: honest labels in the chat model picker. The router puts them in a model's `tags`
// (pm_types::model_label): subscription, trial, experimental, best-effort, unverified. A model that cannot be used
// right now carries a reason: the server sends `unavailableReason: "model-gone"` (or `unavailable: true`) for a model
// the provider no longer offers, and `cliProblem` ("sign_in_again" / "not_eligible") for a signed-in CLI with a
// problem. Older servers send none of these; then nothing is added.
import { getLocale } from "../../../lib/reactive/i18n.ts";

export type PolymindModelBadge = "subscription" | "trial" | "experimental" | "best-effort" | "unverified";
export type PolymindBlockReason = "model-gone" | "sign_in_again" | "not_eligible";

const BADGES: readonly PolymindModelBadge[] = ["subscription", "trial", "experimental", "best-effort", "unverified"];

type Entry = readonly [en: string, tr: string];

const S = {
  subscription: ["subscription", "abonelik"],
  trial: ["trial", "deneme"],
  experimental: ["experimental", "deneysel"],
  "best-effort": ["best effort", "garantisiz"],
  unverified: ["unverified", "doğrulanmadı"],
  "subscription.help": [
    "Runs on the plan of the app you signed in to. Auto uses it only if you allow it under Accounts & models, Routing.",
    "Oturum açtığınız uygulamanın planıyla çalışır. Otomatik seçim onu yalnızca Hesaplar ve modeller, Yönlendirme'de izin verirseniz kullanır.",
  ],
  "trial.help": [
    "Trial: a one-time or time-limited allowance. It may need a payment method at the provider.",
    "Deneme: tek seferlik ya da süreli bir kullanım hakkı. Sağlayıcı bir ödeme yöntemi isteyebilir.",
  ],
  "experimental.help": [
    "Experimental bridge: not checked as well as Claude, Codex and Gemini. Auto never uses it.",
    "Deneysel köprü: Claude, Codex ve Gemini kadar denetlenmedi. Otomatik seçim onu hiç kullanmaz.",
  ],
  "best-effort.help": [
    "Works without a key, with small shared limits that may change or stop.",
    "Anahtarsız çalışır; ortak sınırları düşüktür, değişebilir ya da kalkabilir.",
  ],
  "unverified.help": [
    "Nobody has checked lately that this model is still free.",
    "Bu modelin hâlâ ücretsiz olduğu yakın zamanda denetlenmedi.",
  ],
  "model-gone": ["No longer offered by the provider", "Sağlayıcı artık sunmuyor"],
  sign_in_again: ["Sign in to this app again", "Bu uygulamada yeniden oturum açın"],
  not_eligible: ["Not available for this account", "Bu hesap için kullanılamıyor"],
} as const satisfies Record<string, Entry>;

export type PolymindPickerLabelKey = keyof typeof S;

export function pickerLabel(key: PolymindPickerLabelKey): string {
  const entry: Entry = S[key];
  return getLocale() === "tr" ? entry[1] : entry[0];
}

/** The labels to show for a model, in display order. Unknown tags are ignored. */
export function polymindModelBadges(tags: readonly unknown[] | null | undefined): PolymindModelBadge[] {
  const list = Array.isArray(tags) ? tags : [];
  return BADGES.filter((b) => list.includes(b));
}

/** The date a free model was last checked (`verified:YYYY-MM-DD` tag). */
export function polymindVerifiedDate(tags: readonly unknown[] | null | undefined): string | undefined {
  const tag = (Array.isArray(tags) ? tags : []).find(
    (t): t is string => typeof t === "string" && /^verified:\d{4}-\d{2}-\d{2}$/.test(t),
  );
  return tag?.slice("verified:".length);
}

/**
 * Why a model cannot be picked, from the optional fields a newer server sends. `available: false` with an
 * `unavailableReason` of "model-gone", or `unavailable: true`, means the provider no longer offers it; a `cliProblem`
 * (or the same value as `unavailableReason`) means the signed-in CLI has to be fixed first.
 */
export function polymindBlockReason(entry: unknown): PolymindBlockReason | undefined {
  if (!entry || typeof entry !== "object") {
    return undefined;
  }
  const e = entry as { available?: unknown; unavailable?: unknown; unavailableReason?: unknown; cliProblem?: unknown };
  const reason = typeof e.unavailableReason === "string" ? e.unavailableReason.replaceAll("-", "_") : undefined;
  const cli = typeof e.cliProblem === "string" ? e.cliProblem.replaceAll("-", "_") : undefined;
  if (e.unavailable === true || (e.available === false && reason === "model_gone")) {
    return "model-gone";
  }
  for (const r of [cli, reason]) {
    if (r === "sign_in_again" || r === "not_eligible") {
      return r;
    }
  }
  return undefined;
}

/** The POLYMIND fields of a picker option, read from a catalog entry (all optional). */
export function polymindOptionFields(entry: unknown): {
  badges?: PolymindModelBadge[];
  verified?: string;
  blockReason?: PolymindBlockReason;
} {
  const tags = entry && typeof entry === "object" ? (entry as { tags?: unknown }).tags : undefined;
  const list = Array.isArray(tags) ? tags : undefined;
  const badges = polymindModelBadges(list);
  const verified = polymindVerifiedDate(list);
  const blockReason = polymindBlockReason(entry);
  return {
    ...(badges.length > 0 ? { badges } : {}),
    ...(verified ? { verified } : {}),
    ...(blockReason ? { blockReason } : {}),
  };
}

/** The short text shown for a blocked picker row ("" when it is not blocked for one of these reasons). */
export function polymindBlockText(entry: {
  disabled?: boolean;
  blockReason?: PolymindBlockReason;
  unavailableReason?: unknown;
}): string {
  if (!entry.disabled) {
    return "";
  }
  if (entry.blockReason === "model-gone" || entry.unavailableReason === "model-gone") {
    return pickerLabel("model-gone");
  }
  return entry.blockReason ? pickerLabel(entry.blockReason) : "";
}
