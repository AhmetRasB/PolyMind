// POLYMIND: Debug page strings that Polymind adds to the upstream page (EN + TR). Read through `td()`, which follows the UI
// locale reactively and falls back to English for locales other than Turkish.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Entry = readonly [en: string, tr: string];

const S = {
  errorsTitle: ["Recent errors", "Son hatalar"],
  errorsSubtitle: [
    "Requests the app could not answer, and methods the interface asked for that do not exist yet. The newest come first.",
    "Uygulamanın yanıtlayamadığı istekler ve arayüzün istediği ama henüz var olmayan yöntemler. En yeniler en üstte.",
  ],
  errorsEmpty: ["No failed requests since the app started.", "Uygulama başladığından beri başarısız istek yok."],
  errorsNotTracked: [
    "Request errors are not being recorded by this build.",
    "Bu sürüm istek hatalarını kaydetmiyor.",
  ],
  unknownTitle: ["Unknown methods", "Bilinmeyen yöntemler"],
  unknownCount: ["{count} calls", "{count} çağrı"],
  unknownCountOne: ["1 call", "1 çağrı"],
  requestStats: ["{calls} requests, {failed} failed", "{calls} istek, {failed} başarısız"],
  logsTitle: ["Log capture", "Günlük kaydı"],
  logsValue: ["{buffered} of {capacity} lines kept in memory", "Bellekte {buffered} / {capacity} satır tutuluyor"],
  logsNotInstalled: [
    "Log capture is not installed in this build, so the Logs page only shows a few messages.",
    "Bu sürümde günlük kaydı kurulu değil; Günlükler sayfası yalnızca birkaç ileti gösterir.",
  ],
  logLevelCounts: ["{error} errors · {warn} warnings", "{error} hata · {warn} uyarı"],
  logsDropped: ["{count} older lines were dropped", "{count} eski satır silindi"],
  logsDroppedOne: ["1 older line was dropped", "1 eski satır silindi"],
  callRowTitle: ["Send the request", "İsteği gönder"],
  readOnlyNote: [
    "Only read-only methods are listed here. Anything that changes data is not available in this box.",
    "Burada yalnızca salt okunur yöntemler listelenir. Veri değiştiren hiçbir şey bu kutuda yok.",
  ],
} as const satisfies Record<string, Entry>;

export type DebugStringKey = keyof typeof S;

export function td(key: DebugStringKey, params?: Record<string, string | number>): string {
  const entry: Entry = S[key];
  const text = getLocale() === "tr" ? entry[1] : entry[0];
  return params ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? `{${k}}`)) : text;
}
