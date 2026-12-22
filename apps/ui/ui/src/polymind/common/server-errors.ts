// POLYMIND: one shared mapping for error texts the user should not see raw.
// - Transport errors of the gateway client ("gateway not connected", "gateway closed (4000): inbound silence probe
//   timeout", "Not connected") become a plain sentence in English and Turkish: they are jargon in both languages.
// - Common Polymind server errors (crates/pm-ui-server: wire.rs, PmError and the frequent per-method texts) are shown
//   in Turkish when the UI is Turkish. Texts nobody can translate safely (a provider's own error, an OS error) stay as
//   they are. Long echoed input (a 60k-character key in "session not found: ...") is clipped.
// Feature-specific tables (meetings/server-i18n.ts, channels) still handle their own texts first; this is the fallback
// every page can use through `localizeServerError` (or `errText` in ./rpc.ts).
import { gatewayTransportErrorCode } from "@openclaw/gateway-client/browser";
import { getLocale } from "../../lib/reactive/i18n.ts";

export type ErrorLang = "en" | "tr";

/** Longest part of the user's own input that is echoed back inside an error text. */
const MAX_ECHO = 80;
/** Longest error text shown at all (a server can answer with a whole JSON blob). */
const MAX_TEXT = 500;

function clip(text: string, max: number): string {
  const chars = [...text];
  return chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : text;
}

type Text = readonly [en: string, tr: string];
type Rule = readonly [RegExp, (m: RegExpExecArray, lang: ErrorLang) => string];

const NOT_CONNECTED: Text = [
  "Polymind is not connected right now. It reconnects by itself; try again in a moment.",
  "Polymind'e şu an bağlı değil. Bağlantı kendiliğinden yeniden kurulur; birazdan yeniden deneyin.",
];
const CONNECTION_LOST: Text = [
  "The connection to Polymind was interrupted. It reconnects by itself; try again in a moment.",
  "Polymind ile bağlantı kesildi. Bağlantı kendiliğinden yeniden kurulur; birazdan yeniden deneyin.",
];
// The server refuses a connection with close code 1013 when too many windows are connected (S2-78).
const TOO_MANY_WINDOWS: Text = [
  "Too many Polymind windows are open. Close one, then try again.",
  "Çok fazla Polymind penceresi açık. Birini kapatıp yeniden deneyin.",
];
const ABORTED: Text = ["The request was cancelled.", "İstek iptal edildi."];

const pick = (text: Text, lang: ErrorLang) => (lang === "tr" ? text[1] : text[0]);

/** Transport errors: rewritten in every language. */
const TRANSPORT: readonly (readonly [RegExp, Text])[] = [
  [/^(?:gateway not connected|not connected|gateway client stopped|gateway connection retired)\.?$/i, NOT_CONNECTED],
  [/^gateway closed \(1013\)/i, TOO_MANY_WINDOWS],
  [/^gateway closed \(\d+\)/i, CONNECTION_LOST],
  [/^gateway transient pre-hello clean close$/i, CONNECTION_LOST],
  [/^gateway request aborted\b/i, ABORTED],
];

const echo = (m: RegExpExecArray, i = 1) => clip((m[i] ?? "").trim(), MAX_ECHO);
const withEcho = (base: string, m: RegExpExecArray, i = 1) => (m[i] ? `${base}: ${echo(m, i)}` : `${base}.`);

/** Exact server texts (Turkish only). */
const EXACT_TR: Record<string, string> = {
  "params must be a JSON object": "İstek parametreleri bir JSON nesnesi olmalı.",
  "path is not allowed": "Bu yola izin verilmiyor.",
  "path not found in this project": "Bu yol projede bulunamadı.",
  "the .git folder cannot be changed here": ".git klasörü burada değiştirilemez.",
  "content is larger than 8 MB": "İçerik 8 MB'tan büyük.",
  "invalid search pattern": "Geçersiz arama deseni.",
  "file not found": "Dosya bulunamadı.",
  "not a file": "Bu bir dosya değil.",
  "invalid file name": "Geçersiz dosya adı.",
  "target exists": "Hedef zaten var.",
  "terminal not found": "Terminal bulunamadı.",
  "unknown project": "Böyle bir proje yok.",
  "unknown role": "Böyle bir rol yok.",
  "unknown run": "Böyle bir çalıştırma yok.",
  "unknown runtime": "Böyle bir çalışma ortamı yok.",
  "unknown council session": "Böyle bir konsey oturumu yok.",
  "session belongs to another project": "Bu oturum başka bir projeye ait.",
  "port must be between 1024 and 65535": "Port 1024 ile 65535 arasında olmalı.",
  "keys are not available": "Anahtarlar kullanılamıyor.",
  "meetings are not available": "Toplantılar kullanılamıyor.",
  "no home directory": "Kullanıcı klasörü bulunamadı.",
  "that does not look like an API key (no spaces or line breaks allowed)":
    "Bu bir API anahtarına benzemiyor (boşluk veya satır sonu olamaz).",
  "this key comes from an environment variable; remove it there":
    "Bu anahtar bir ortam değişkeninden geliyor; onu orada kaldırın.",
  "That channel no longer exists.": "Bu kanal artık yok.",
  "The local API server is not part of this build.": "Yerel API sunucusu bu sürümde yok.",
  "trigger scripts are not supported in Polymind": "Tetikleyici betikler Polymind'de desteklenmiyor.",
  "this device is not connected any more": "Bu cihaz artık bağlı değil.",
  "the prompt is required": "Bir istem yazın.",
  "prompt required": "Bir istem yazın.",
  "import must be confirmed (`confirmed: true`)": "İçe aktarmanın onaylanması gerekiyor.",
  "nothing is being recorded": "Şu an kayıt yapılmıyor.",
  "the recording is already finishing": "Kayıt zaten bitiriliyor.",
  "runId already used": "Bu çalıştırma kimliği zaten kullanılmış.",
  "request failed": "İstek başarısız oldu.",
  cancelled: "İptal edildi.",
};

/** Patterned server texts (Turkish only). The first match wins. */
const RULES_TR: readonly Rule[] = [
  [/^unknown agent(?::\s*(.+))?$/s, (m) => withEcho("Böyle bir ajan yok", m)],
  [/^unknown method(?::\s*(.+))?$/s, (m) => (m[1] ? `Bu Polymind sürümü bu işlemi desteklemiyor: ${echo(m)}` : "Bu Polymind sürümü bu işlemi desteklemiyor.")],
  [/^session not found(?::\s*(.+))?$/s, (m) => withEcho("Oturum bulunamadı", m)],
  [/^path not found:\s*(.+)$/s, (m) => withEcho("Yol bulunamadı", m)],
  [/^not found:\s*(.+)$/s, (m) => withEcho("Bulunamadı", m)],
  [/^unknown catalog entry:\s*(.+)$/s, (m) => withEcho("Katalogda böyle bir öğe yok", m)],
  [/^`?([A-Za-z][\w.]*)`? (?:is )?required(?: \(.*\))?$/, (m) => `Eksik bilgi: ${echo(m)}.`],
  [/^invalid params:\s*(.+)$/s, (m) => withEcho("Geçersiz istek parametreleri", m)],
  [/^(.+) is not installed$/s, (m) => `${echo(m)} kurulu değil.`],
  [/^could not read the file:\s*(.+)$/s, (m) => withEcho("Dosya okunamadı", m)],
  [/^cannot write the file:\s*(.+)$/s, (m) => withEcho("Dosya yazılamadı", m)],
  [/^could not create the folder:\s*(.+)$/s, (m) => withEcho("Klasör oluşturulamadı", m)],
  [/^trash is not available:\s*(.+)$/s, (m) => withEcho("Çöp kutusu kullanılamıyor", m)],
  [/^(.+) is already downloading$/s, (m) => `${echo(m)} zaten indiriliyor.`],
  [/^invalid:\s*(.+)$/s, (m, lang) => `Geçersiz istek: ${localizeServerError(m[1] ?? "", lang)}`],
];

/** User-facing text for an error message from the gateway or the Polymind server, in `lang` (default: the UI language). */
export function localizeServerError(message: string, lang: ErrorLang = getLocale() === "tr" ? "tr" : "en"): string {
  const text = (message ?? "").trim();
  if (!text) {
    return text;
  }
  for (const [re, out] of TRANSPORT) {
    if (re.test(text)) {
      return pick(out, lang);
    }
  }
  if (lang === "tr") {
    const exact = EXACT_TR[text];
    if (exact) {
      return exact;
    }
    for (const [re, fn] of RULES_TR) {
      const m = re.exec(text);
      if (m) {
        return clip(fn(m, lang), MAX_TEXT);
      }
    }
  } else {
    // English stays as the server wrote it, but echoed input is still clipped.
    const m = /^(unknown agent|unknown method|session not found|not found|path not found):\s*(.+)$/s.exec(text);
    if (m) {
      return `${m[1]}: ${echo(m, 2)}`;
    }
  }
  return clip(text, MAX_TEXT);
}

/**
 * User-facing text for any thrown value. A gateway transport error is matched by its `code` first (the client gives
 * GATEWAY_NOT_CONNECTED, GATEWAY_CLIENT_STOPPED and GATEWAY_CLOSED), so no English text needs to be parsed.
 */
export function localizeErrorValue(error: unknown, lang: ErrorLang = getLocale() === "tr" ? "tr" : "en"): string {
  const code = gatewayTransportErrorCode(error);
  if (code === "GATEWAY_CLOSED") {
    return pick((error as { closeCode?: number }).closeCode === 1013 ? TOO_MANY_WINDOWS : CONNECTION_LOST, lang);
  }
  if (code) {
    return pick(NOT_CONNECTED, lang);
  }
  const message = error instanceof Error ? error.message : typeof error === "string" ? error : String(error ?? "");
  return localizeServerError(message, lang);
}

/** True for a gateway transport error, by code or by its text. */
export function isConnectionErrorValue(error: unknown): boolean {
  if (gatewayTransportErrorCode(error)) {
    return true;
  }
  return isConnectionError(error instanceof Error ? error.message : typeof error === "string" ? error : "");
}

/** True for the transport errors above (the page can show a "reconnecting" state instead of a failure). */
export function isConnectionError(message: string): boolean {
  const text = (message ?? "").trim();
  return TRANSPORT.some(([re, out]) => out !== ABORTED && out !== TOO_MANY_WINDOWS && re.test(text));
}
