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
  "project name is too long (120 characters at most)": "Proje adı çok uzun (en çok 120 karakter).",
  "project name cannot contain line breaks or control characters": "Proje adında satır sonu veya denetim karakteri olamaz.",
  "display name is too long (80 characters at most)": "Görünen ad çok uzun (en çok 80 karakter).",
  "display name cannot contain line breaks or control characters": "Görünen adda satır sonu veya denetim karakteri olamaz.",
  "this collection is already being indexed": "Bu koleksiyon zaten dizine ekleniyor.",
  "collection name must be 1-80 characters": "Koleksiyon adı 1-80 karakter olmalı.",
  "memory content is empty": "Anı metni boş.",
  "runId already used": "Bu çalıştırma kimliği zaten kullanılmış.",
  "request failed": "İstek başarısız oldu.",
  cancelled: "İptal edildi.",
};

/** Patterned server texts (Turkish only). The first match wins. */
const RULES_TR: readonly Rule[] = [
  [/^unknown agent(?::\s*(.+))?$/s, (m) => withEcho("Böyle bir ajan yok", m)],
  [/^unknown method(?::\s*(.+))?$/s, (m) => (m[1] ? `Bu Polymind sürümü bu işlemi desteklemiyor: ${echo(m)}` : "Bu Polymind sürümü bu işlemi desteklemiyor.")],
  [/^session not found(?::\s*(.+))?$/s, (m) => withEcho("Oturum bulunamadı", m)],
  [/^project not found(?::\s*(.+))?$/s, (m) => withEcho("Proje bulunamadı", m)],
  [/^unknown collection(?::\s*(.+))?$/s, (m) => withEcho("Böyle bir koleksiyon yok", m)],
  [/^collection [`'"]?(.+?)[`'"]? already exists$/s, (m) => `Bu adda bir koleksiyon zaten var: ${echo(m)}.`],
  [/^memory too long \(max (\d+) characters\)/s, (m) => `Anı çok uzun (en çok ${m[1]} karakter).`],
  [/^the webhook address is on this computer or a private network/s, () => "Webhook adresi bu bilgisayarda ya da özel bir ağda."],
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

/** The server's stable detail code of a failed call (`error.details.code`), when there is one. */
export function serverDetailCode(error: unknown): string | null {
  const details = (error as { details?: unknown } | null)?.details;
  const code = details && typeof details === "object" ? (details as { code?: unknown }).code : undefined;
  return typeof code === "string" && code ? code : null;
}

/**
 * Detail codes several pages share (crates/pm-ui-server: auth.rs key_problem, polymind_accounts.rs, polymind_studio.rs,
 * feat_channels.rs). Matched by code, so the text is right whatever language the server guessed for its own message.
 */
const CODE_TEXT: Record<string, Text> = {
  key_exists: [
    "A key with that name already exists. Pick another name, or use Replace on the existing key.",
    "Bu adla bir anahtar zaten var. Başka bir ad seçin ya da mevcut anahtarda Değiştir'i kullanın.",
  ],
  provider_exists: [
    "A provider with that id already exists. Pick another id, or edit the existing one.",
    "Bu kimlikle bir sağlayıcı zaten var. Başka bir kimlik seçin ya da mevcut olanı düzenleyin.",
  ],
  provider_id_reserved: ["That id is reserved by Polymind. Pick another id.", "Bu kimlik Polymind'e ayrılmış. Başka bir kimlik seçin."],
  url_has_password: [
    "Leave the user name and password out of the address. Put the key in the key field.",
    "Adrese kullanıcı adı ve parola yazmayın. Anahtarı anahtar alanına girin.",
  ],
  name_hidden_chars: [
    "The name contains invisible or text-direction characters. Type it again.",
    "Adda görünmeyen ya da yazı yönünü değiştiren karakterler var. Adı yeniden yazın.",
  ],
  MCP_UNKNOWN_TOOL: [
    "The server does not list this tool, so it cannot be auto-approved. Start the server and try again.",
    "Sunucu bu aracı listelemiyor; bu yüzden otomatik onaylanamaz. Sunucuyu açıp yeniden deneyin.",
  ],
  APPROVAL_DECISION_NOT_OFFERED: ["This approval does not offer that answer.", "Bu onay isteği o yanıtı sunmuyor."],
  key_empty: ["Paste an API key.", "Bir API anahtarı yapıştırın."],
  key_has_spaces: [
    "That does not look like an API key: it may not contain spaces or line breaks.",
    "Bu bir API anahtarına benzemiyor: boşluk veya satır sonu içeremez.",
  ],
  key_too_long: [
    "That does not look like an API key: it can be at most 4096 characters long.",
    "Bu bir API anahtarına benzemiyor: en çok 4096 karakter olabilir.",
  ],
  key_invisible_chars: [
    "That key contains invisible characters (such as a zero-width space). Copy it again from the provider's page.",
    "Bu anahtarda görünmeyen karakterler var (ör. sıfır genişlikli boşluk). Anahtarı sağlayıcının sayfasından yeniden kopyalayın.",
  ],
  FILE_NOT_ALLOWED: [
    "This file cannot be used: only files in your own folders can be opened or shown.",
    "Bu dosya kullanılamaz: yalnızca kendi klasörlerinizdeki dosyalar açılabilir ya da gösterilebilir.",
  ],
  FILE_TYPE_NOT_OPENABLE: [
    "Only documents, images, audio and video can be opened from here. Use \"Show in folder\" instead.",
    "Buradan yalnızca belge, görsel, ses ve video açılabilir. Bunun yerine \"Klasörde göster\"i kullanın.",
  ],
  private_network_url: [
    "The outgoing address must be on the public internet, not this computer or a private network.",
    "Giden adres genel internette olmalı; bu bilgisayar ya da özel bir ağ olamaz.",
  ],
};

const UNKNOWN_MODEL: Text = [
  "That model is not known to Polymind. Pick one from the list.",
  "Bu model Polymind'de tanınmıyor. Listeden bir model seçin.",
];
const UNKNOWN_MODEL_REFS: Text = [
  "Polymind does not know these models: {refs}. Pick models from the list.",
  "Polymind bu modelleri tanımıyor: {refs}. Listeden model seçin.",
];

/**
 * Text for a shared detail code of a failed call (see CODE_TEXT; `unknown_model` names `details.refs` when the server
 * sends them). Null when the error has no code this table knows: the caller then uses its own text.
 */
export function serverCodeText(error: unknown, lang: ErrorLang = getLocale() === "tr" ? "tr" : "en"): string | null {
  const code = serverDetailCode(error);
  if (!code) {
    return null;
  }
  if (code === "unknown_model") {
    const raw = (error as { details?: { refs?: unknown } }).details?.refs;
    const refs = Array.isArray(raw) ? raw.filter((r): r is string => typeof r === "string" && r.length > 0) : [];
    if (refs.length === 0) {
      return pick(UNKNOWN_MODEL, lang);
    }
    const list = clip(refs.map((r) => clip(r, MAX_ECHO)).join(", "), MAX_TEXT - 80);
    return pick(UNKNOWN_MODEL_REFS, lang).replace("{refs}", list);
  }
  const text = CODE_TEXT[code];
  return text ? pick(text, lang) : null;
}

/**
 * User-facing text for any thrown value. A gateway transport error is matched by its `code` first (the client gives
 * GATEWAY_NOT_CONNECTED, GATEWAY_CLIENT_STOPPED and GATEWAY_CLOSED), so no English text needs to be parsed. A shared
 * server detail code (serverCodeText) comes next.
 */
export function localizeErrorValue(error: unknown, lang: ErrorLang = getLocale() === "tr" ? "tr" : "en"): string {
  const coded = serverCodeText(error, lang);
  if (coded) {
    return coded;
  }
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
