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
// The server refuses a connection with close code 1013 and this reason when too many windows are connected (S2-78).
// Another 1013 close ("slow consumer") is a lost connection like any other. The same check as
// isTooManyConnectionsClose in api/gateway-connect-errors.ts, which imports this file.
const TOO_MANY_WINDOWS_CLOSE = /^gateway closed \(1013\):\s*too many connections\s*$/i;
const TOO_MANY_WINDOWS: Text = [
  "Too many Polymind windows are open. Close one, then try again.",
  "Çok fazla Polymind penceresi açık. Birini kapatıp yeniden deneyin.",
];
const ABORTED: Text = ["The request was cancelled.", "İstek iptal edildi."];

const pick = (text: Text, lang: ErrorLang) => (lang === "tr" ? text[1] : text[0]);

/** Transport errors: rewritten in every language. */
const TRANSPORT: readonly (readonly [RegExp, Text])[] = [
  [/^(?:gateway not connected|not connected|gateway client stopped|gateway connection retired)\.?$/i, NOT_CONNECTED],
  [TOO_MANY_WINDOWS_CLOSE, TOO_MANY_WINDOWS],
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
    "Leave user names, passwords and keys out of the address. Put the key in the key field.",
    "Adrese kullanıcı adı, parola ya da anahtar yazmayın. Anahtarı anahtar alanına girin.",
  ],
  url_hidden_chars: [
    "The address contains invisible or text-direction characters. Type it again.",
    "Adreste görünmeyen ya da yazı yönünü değiştiren karakterler var. Adresi yeniden yazın.",
  ],
  url_invalid: [
    "The address must start with http:// or https:// and have no spaces.",
    "Adres http:// ya da https:// ile başlamalı ve boşluk içermemeli.",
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
  key_label_invalid: [
    "The name of a key can have at most 40 characters, no invisible characters, and cannot be \"env\".",
    "Anahtarın adı en çok 40 karakter olabilir, görünmeyen karakter içeremez ve \"env\" olamaz.",
  ],
  address_masked: [
    "Part of this address is hidden (••••••), so a changed address cannot be saved. Type the whole address again.",
    "Bu adresin bir bölümü gizli (••••••); bu yüzden değiştirilen adres kaydedilemiyor. Adresin tamamını yeniden yazın.",
  ],
  MCP_VALUE_NEEDED: [
    "Part of what you changed is hidden (••••••). Type the hidden values again.",
    "Değiştirdiğiniz yerin bir bölümü gizli (••••••). Gizli değerleri yeniden yazın.",
  ],
  MCP_REVIEW_STALE: [
    "What will run is not what you reviewed. Review it again.",
    "Çalışacak olan, gözden geçirdiğinizle aynı değil. Yeniden gözden geçirin.",
  ],
  MODEL_NAME_TAKEN: [
    "A model with that name is already installed. Pick another name.",
    "Bu adda bir model zaten kurulu. Başka bir ad seçin.",
  ],
  NOT_AUDIO: ["This file is not audio or video.", "Bu dosya ses ya da video değil."],
  TRANSCRIPTION_CANCELLED: ["The transcription was cancelled.", "Yazıya dökme iptal edildi."],
  installed_copy: [
    "This folder is the installed copy of a plugin. Choose the folder the plugin came from.",
    "Bu klasör, kurulu bir eklentinin kopyası. Eklentinin geldiği klasörü seçin.",
  ],
  server_name_empty: ["A server in the JSON has no name.", "JSON'daki bir sunucunun adı yok."],
  server_name_hidden: [
    "A server's name has invisible or text-direction characters. Rename it.",
    "Bir sunucunun adında görünmeyen ya da yazı yönünü değiştiren karakterler var. Adını değiştirin.",
  ],
  server_name_duplicate: [
    "There is already a tool server with that name. Spaces around a name do not count.",
    "Bu adda bir araç sunucusu zaten var. Adın başındaki ve sonundaki boşluklar sayılmaz.",
  ],
  server_name_too_long: ["The name of the tool server is too long. Shorten it.", "Araç sunucusunun adı çok uzun. Kısaltın."],
  server_bad_address: [
    "A server's address must start with https:// or http:// and name a host.",
    "Bir sunucunun adresi https:// ya da http:// ile başlamalı ve bir sunucu adı içermeli.",
  ],
  server_not_saved: ["A tool server could not be saved. Try again.", "Bir araç sunucusu kaydedilemedi. Yeniden deneyin."],
  server_address_too_long: ["The address of the tool server is too long.", "Araç sunucusunun adresi çok uzun."],
  server_no_command: ["The tool server has no command to run.", "Araç sunucusunun çalıştıracağı bir komut yok."],
  demo_no_start: ["Demo mode does not start MCP servers.", "Demo kipinde MCP sunucuları başlatılmaz."],
  bad_number: ["One of the numbers is not valid. Check the form.", "Sayılardan biri geçerli değil. Formu denetleyin."],
  server_not_object: ["A server in the JSON is not a server entry.", "JSON'daki bir kayıt, sunucu kaydı değil."],
  server_no_command_or_url: [
    "A server needs a \"command\" (the program to run) or a \"url\" (the address to connect to).",
    "Bir sunucuda \"command\" (çalışacak program) ya da \"url\" (bağlanılacak adres) olmalı.",
  ],
  bad_fallback: [
    "One of the fallback models is not written as provider/model.",
    "Yedek modellerden biri sağlayıcı/model biçiminde yazılmamış.",
  ],
  key_not_ascii: [
    "That does not look like an API key: keys use only plain English letters, digits and signs.",
    "Bu bir API anahtarına benzemiyor: anahtarlarda yalnızca İngilizce harfler, rakamlar ve işaretler bulunur.",
  ],
  key_not_used: [
    "This local runtime uses no key. If your server asks for one, add it as a custom provider.",
    "Bu yerel çalışma ortamı anahtar kullanmaz. Sunucunuz anahtar istiyorsa onu özel sağlayıcı olarak ekleyin.",
  ],
  text_too_long: ["That text is too long. Shorten it and try again.", "Bu metin çok uzun. Kısaltıp yeniden deneyin."],
  too_many_models: ["There are too many models in the list. Remove some.", "Listede çok fazla model var. Bazılarını kaldırın."],
  bad_model_name: ["One of the model names is not valid. Check the list.", "Model adlarından biri geçerli değil. Listeyi denetleyin."],
  too_many_aliases: ["There are too many aliases. Remove some.", "Çok fazla takma ad var. Bazılarını kaldırın."],
  bad_alias_tags: [
    "An alias has too many tags, or a tag that is too long or has invisible characters.",
    "Bir takma adda çok fazla etiket ya da çok uzun veya görünmeyen karakter içeren bir etiket var.",
  ],
  name_required: ["Enter a name.", "Bir ad yazın."],
  name_too_long: ["The name is too long. Shorten it.", "Ad çok uzun. Kısaltın."],
  name_invisible: [
    "The name has no visible characters. Type another one.",
    "Adda görünen bir karakter yok. Başka bir ad yazın.",
  ],
  DEVICE_LABEL_INVALID: [
    "Use at most 80 characters, without line breaks or invisible characters.",
    "En çok 80 karakter kullanın; satır sonu ya da görünmeyen karakter olmasın.",
  ],
  approvals_not_removed: [
    "The earlier approvals for this server's tools could not be removed, so nothing was changed. Try again.",
    "Bu sunucunun araçları için önceki onaylar kaldırılamadı, bu yüzden hiçbir şey değiştirilmedi. Yeniden deneyin.",
  ],
  folder_not_found: [
    "This folder does not exist right now. Check the path, or a drive or link that is not there.",
    "Bu klasör şu anda yok. Yolu ya da yerinde olmayan bir sürücüyü veya bağlantıyı denetleyin.",
  ],
  folder_no_answer: [
    "The drive with the folder of this chat is not answering, so nothing was started. Check the drive, then try again.",
    "Bu sohbetin klasörünün bulunduğu sürücü yanıt vermiyor, bu yüzden hiçbir şey başlatılmadı. Sürücüyü denetleyip yeniden deneyin.",
  ],
  project_not_found: [
    "This project no longer exists. It may have been removed in another window.",
    "Bu proje artık yok. Başka bir pencerede kaldırılmış olabilir.",
  ],
  fork_needs_parent: ["A fork needs the chat it is made from.", "Çatal için kaynak sohbet gerekli."],
  main_session_not_deletable: [
    "The Main chat cannot be deleted. Reset it to clear it.",
    "Ana sohbet silinemez. Boşaltmak için sıfırlayın.",
  ],
  unknown_command: ["Unknown command. Type /help to see the commands.", "Bilinmeyen komut. Komutları görmek için /help yazın."],
  wrong_type: ["The request had a value of the wrong type.", "İstekte türü yanlış bir değer vardı."],
  bad_mode: ["That mode does not exist. Choose Plan or Act.", "Böyle bir mod yok. Plan ya da Uygula'yı seçin."],
  bad_allowlist: [
    "The list of MCP tools that run without asking is not valid: it is too long, or a tool name is empty, too long or has invisible characters.",
    "Sormadan çalışan MCP araçlarının listesi geçerli değil: liste çok uzun ya da bir araç adı boş, çok uzun veya görünmeyen karakter içeriyor.",
  ],
  // the page asks first (config-yolo-acknowledgement.ts); this is read when the user said no, or the page cannot ask
  YOLO_NOT_ACKNOWLEDGED: [
    "Nothing was changed. YOLO also approves dangerous actions, so it is turned on only after you confirm it.",
    "Hiçbir şey değiştirilmedi. YOLO tehlikeli işlemleri de onaylar; bu yüzden yalnızca siz onaylayınca açılır.",
  ],
  locale_required: ["The language is missing from the request.", "İstekte dil belirtilmemiş."],
  collection_exists: ["A collection with that name already exists.", "Bu adda bir koleksiyon zaten var."],
  collection_name: ["A collection name must be 1-80 characters.", "Koleksiyon adı 1-80 karakter olmalı."],
  collection_indexing: ["This collection is already being indexed.", "Bu koleksiyon zaten dizine ekleniyor."],
  unknown_collection: [
    "This collection no longer exists. It may have been deleted in another window.",
    "Bu koleksiyon artık yok. Başka bir pencerede silinmiş olabilir.",
  ],
};

const AT_MOST = [/\bat most\b/u, /en çok/u] as const;
/**
 * Codes whose server text says more than the fixed text above: the field, the limit or the name that was refused. That
 * text is kept when it is already in the UI language (the pattern of that language matches).
 */
const SERVER_SAYS_MORE: Record<string, readonly [en: RegExp, tr: RegExp]> = {
  text_too_long: AT_MOST,
  too_many_models: AT_MOST,
  too_many_aliases: AT_MOST,
  bad_alias_tags: AT_MOST,
  name_too_long: AT_MOST,
  bad_model_name: [/is not a model name$/u, /bir model adı değil$/u],
  collection_exists: [/already exists$/u, /zaten var\.?$/u],
  wrong_type: [/ must be /u, / olmalı$/u],
  bad_number: [/ must be /u, / olmalı$/u],
  server_name_duplicate: [/ already a tool server named /u, / adında bir araç sunucusu zaten var$/u],
  server_name_too_long: AT_MOST,
  // not the usual case: the change is saved, and the servers it names are switched off
  approvals_not_removed: [/^The change was saved, but /u, /^Değişiklik kaydedildi/u],
  server_not_saved: [/could not be saved: /u, /kaydedilemedi: /u],
};

/** A server text of a code, and what the user reads instead. `{1}` is the first group of the pattern. */
type Reason = readonly [server: RegExp, text: Text];
/**
 * Codes that stand for several reasons, where only the server's English text says which. The first match wins; the
 * last entry of a code matches every other text.
 */
const CODE_REASONS: Record<string, readonly Reason[]> = {
  // feat_system.rs worktrees_create. The English text is the server's own: worktrees/logic.ts reads the name from it.
  BAD_BRANCH: [
    [
      /^'(.+)' is not a valid branch name\. Use /su,
      [
        "'{1}' is not a valid branch name. Use letters, digits, '-', '_', '.' and '/', without spaces.",
        "'{1}' geçerli bir dal adı değil. Harf, rakam, '-', '_', '.' ve '/' kullanın; boşluk olmasın.",
      ],
    ],
    [/^'(.+)' is not a valid branch name/su, ["'{1}' is not a valid branch name.", "'{1}' geçerli bir dal adı değil."]],
    [/^/u, ["The branch name is not valid.", "Dal adı geçerli değil."]],
  ],
  // feat_system.rs custom_worktree_path
  BAD_PATH: [
    [/must be an absolute path/u, ["The worktree folder must be a full path.", "Çalışma ağacı klasörü tam yol olarak yazılmalı."]],
    [/must not contain '\.\.'/u, ["The worktree folder must not contain '..'.", "Çalışma ağacı klasörünün yolunda '..' olamaz."]],
    [/disk that does not exist/u, ["The worktree folder is on a disk that does not exist.", "Çalışma ağacı klasörü var olmayan bir diskte."]],
    [
      /invisible characters/u,
      [
        "The worktree folder's name has line breaks or invisible characters.",
        "Çalışma ağacı klasörünün adında satır sonu ya da görünmeyen karakter var.",
      ],
    ],
    [/^/u, ["The folder path is not valid.", "Klasör yolu geçerli değil."]],
  ],
  // pm-remote control.rs, pairing.rs and core.rs (a relay's refusal starts with the relay's own code)
  REMOTE_BAD_REQUEST: [
    [/^the name must be/u, ["The name must have 1 to 64 visible characters.", "Ad 1-64 karakter olmalı; görünmeyen karakter olmamalı."]],
    [/^enter a valid e-mail/u, ["Enter a valid e-mail address.", "Geçerli bir e-posta adresi yazın."]],
    [/^CODE_INVALID\b/u, ["The code is not correct.", "Kod doğru değil."]],
    [/^(?:enter the code|the code has)/u, ["Enter the whole code from the e-mail.", "E-postadaki kodun tamamını yazın."]],
    [/^unknown sign-in request/u, ["This sign-in is no longer open. Start again.", "Bu giriş isteği artık açık değil. Yeniden başlayın."]],
    [/^already signed in/u, ["You are already signed in. Sign out first.", "Zaten giriş yapılmış. Önce çıkış yapın."]],
    [/^sign out before changing/u, ["Sign out before you change the relay address.", "Aktarıcı adresini değiştirmeden önce çıkış yapın."]],
    [/^the relay address must use https/u, ["The relay address must start with https://.", "Aktarıcı adresi https:// ile başlamalı."]],
    [/^this pairing /u, ["This pairing is no longer open. Start a new one.", "Bu eşleştirme artık açık değil. Yenisini başlatın."]],
    [/^/u, ["Remote access refused this request: a value is missing or not valid.", "Uzaktan erişim bu isteği kabul etmedi: bir değer eksik ya da geçerli değil."]],
  ],
};

const UNKNOWN_PROVIDER: Text = [
  "Polymind does not know this provider. Use provider ids, for example groq or gemini.",
  "Polymind bu sağlayıcıyı tanımıyor. Sağlayıcı kimliklerini kullanın, örneğin groq ya da gemini.",
];
const UNKNOWN_PROVIDER_IDS: Text = [
  "Polymind does not know these providers: {refs}. Use provider ids, for example groq or gemini.",
  "Polymind bu sağlayıcıları tanımıyor: {refs}. Sağlayıcı kimliklerini kullanın, örneğin groq ya da gemini.",
];

const INVALID_CONFIG: Text = [
  "The settings were not saved: a value is not valid or not known.",
  "Ayarlar kaydedilmedi: bir değer geçerli değil ya da tanınmıyor.",
];
const INVALID_CONFIG_AT: Text = [
  "The settings were not saved: the value of {refs} is not valid, or Polymind does not know that setting.",
  "Ayarlar kaydedilmedi: {refs} değeri geçerli değil ya da Polymind bu ayarı tanımıyor.",
];

const UNKNOWN_MODEL: Text = [
  "That model is not known to Polymind. Pick one from the list.",
  "Bu model Polymind'de tanınmıyor. Listeden bir model seçin.",
];
const UNKNOWN_MODEL_REFS: Text = [
  "Polymind does not know these models: {refs}. Pick models from the list.",
  "Polymind bu modelleri tanımıyor: {refs}. Listeden model seçin.",
];

/** `named` with the refused names of `raw` in it, or `bare` when the server named none. */
function namingText(raw: unknown, bare: Text, named: Text, lang: ErrorLang): string {
  const names = Array.isArray(raw) ? raw.filter((r): r is string => typeof r === "string" && r.length > 0) : [];
  if (names.length === 0) {
    return pick(bare, lang);
  }
  const list = clip(names.map((r) => clip(r, MAX_ECHO)).join(", "), MAX_TEXT - 120);
  return pick(named, lang).replace("{refs}", () => list);
}

/**
 * Text for a shared detail code of a failed call (see CODE_TEXT; `unknown_model` names `details.refs` and
 * `unknown_provider` names `details.providers` when the server sends them). Null when the error has no code this table knows: the caller then uses its own text.
 */
export function serverCodeText(error: unknown, lang: ErrorLang = getLocale() === "tr" ? "tr" : "en"): string | null {
  const code = serverDetailCode(error);
  if (!code) {
    return null;
  }
  const details = (error as { details: { refs?: unknown; providers?: unknown; issues?: unknown } }).details;
  if (code === "unknown_model") {
    return namingText(details.refs, UNKNOWN_MODEL, UNKNOWN_MODEL_REFS, lang);
  }
  if (code === "unknown_provider") {
    return namingText(details.providers, UNKNOWN_PROVIDER, UNKNOWN_PROVIDER_IDS, lang);
  }
  if (code === "invalid_config") {
    const paths = Array.isArray(details.issues) ? details.issues.map((i) => (i as { path?: unknown } | null)?.path) : null;
    return namingText(paths, INVALID_CONFIG, INVALID_CONFIG_AT, lang);
  }
  const more = SERVER_SAYS_MORE[code];
  const message = (error as { message?: unknown }).message;
  for (const [server, text] of CODE_REASONS[code] ?? []) {
    const m = server.exec(typeof message === "string" ? message.trim() : "");
    if (m) {
      return pick(text, lang).replace("{1}", () => echo(m));
    }
  }
  if (more && typeof message === "string" && more[lang === "tr" ? 1 : 0].test(message.trim())) {
    return clip(message.trim(), MAX_TEXT);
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
    const { message } = error as { message?: unknown };
    return pick(typeof message === "string" && TOO_MANY_WINDOWS_CLOSE.test(message) ? TOO_MANY_WINDOWS : CONNECTION_LOST, lang);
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
