// POLYMIND: `/model <name>`: find the model the user meant in the chat's model catalog before the chat is switched, so
// a typo is answered at once (with suggestions) instead of failing on the next message.
import { foldSearchText } from "../../lib/search-fold.ts";

export type ModelCatalogEntry = {
  id: string;
  provider?: string;
  name?: string;
  available?: boolean;
  manualSelectionAllowed?: boolean;
};

export type ModelArgResult =
  | { kind: "ok"; ref: string; available: boolean }
  | { kind: "unknown"; suggestions: string[] }
  | { kind: "ambiguous"; suggestions: string[] };

const GENERIC = new Set(["model", "models", "chat", "latest", "preview", "instruct", "free", "beta"]);

const PASS_THROUGH = /^(@\S+|auto|free|fast|polymind\/(auto|free)|preset\/\S+)$/i;

function refOf(e: ModelCatalogEntry): string {
  return e.provider && !e.id.startsWith(`${e.provider}/`) ? `${e.provider}/${e.id}` : e.id;
}

/** The `provider/model` ref `/model` accepts for a catalog entry (a bare id is ambiguous across providers). */
export function modelRefOf(e: ModelCatalogEntry): string {
  return refOf(e);
}

/** Aliases (`@name`), auto / free and presets are resolved by the server and pass through unchanged. */
export function resolveModelArg(models: readonly ModelCatalogEntry[], arg: string): ModelArgResult {
  const want = arg.trim();
  if (PASS_THROUGH.test(want)) {
    return { kind: "ok", ref: want, available: true };
  }
  const list = models.filter((m) => m.manualSelectionAllowed !== false);
  if (list.length === 0) {
    // no catalog (not loaded yet, or every provider is off): nothing to check against, the server decides
    return { kind: "ok", ref: want, available: true };
  }
  const low = foldSearchText(want);
  const ok = (m: ModelCatalogEntry): ModelArgResult => ({ kind: "ok", ref: refOf(m), available: m.available !== false });
  const exact = list.filter((m) => foldSearchText(refOf(m)) === low);
  if (exact.length >= 1) {
    return ok(exact[0]!);
  }
  const byId = list.filter((m) => foldSearchText(m.id) === low || foldSearchText(m.name) === low);
  if (byId.length === 1) {
    return ok(byId[0]!);
  }
  const part = byId.length > 1 ? byId : list.filter((m) => foldSearchText(refOf(m)).includes(low) || foldSearchText(m.name).includes(low));
  if (part.length === 1) {
    return ok(part[0]!);
  }
  if (part.length > 1) {
    // usable ones first
    const sorted = [...part].sort((a, b) => Number(b.available !== false) - Number(a.available !== false));
    return { kind: "ambiguous", suggestions: sorted.slice(0, 6).map(refOf) };
  }
  // nothing contains the text: suggest models that share a word with it ("gpt-x" -> other "gpt" models); generic
  // words such as "model" say nothing
  const words = low.split(/[/:.\s_-]+/).filter((w) => w.length >= 3 && !GENERIC.has(w));
  const tokens = (m: ModelCatalogEntry) => foldSearchText(refOf(m)).split(/[/:.\s_-]+/);
  const near = words.length > 0 ? list.filter((m) => tokens(m).some((t) => words.some((w) => t.startsWith(w)))) : [];
  const pool = near.length > 0 ? near : list.filter((m) => m.available !== false);
  return { kind: "unknown", suggestions: pool.slice(0, 6).map(refOf) };
}
