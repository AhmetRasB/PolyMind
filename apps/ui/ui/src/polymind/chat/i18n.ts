// POLYMIND: strings of the chat additions (slash commands, run errors, message actions, token counts) and of chat
// notices upstream left as fixed English text (`ui.*`).
// English is the source; Turkish is complete. Other locales fall back to English.
import { getLocale } from "../../lib/reactive/i18n.ts";

const en = {
  "cmd.plan": "Switch to Plan mode (read-only: explore and propose, change nothing)",
  "cmd.act": "Switch to Act mode (make changes, with your approvals)",
  "cmd.compact": "Summarize older turns to free up context",
  "cmd.deepPlanning": "Explore the project thoroughly and write an implementation plan",
  "cmd.newtask": "Summarize this chat into a new sub-chat",
  "cmd.review": "Review the uncommitted git changes",
  "cmd.init": "Create AGENTS.md from the project",
  "cmd.council": "Ask several models and compare their answers",
  "cmd.team": "Run a team of agents on one task",
  "cmd.model": "Show or switch this chat's model",
  "cmd.help": "List the available commands",
  "cmd.new": "Start a new chat",
  "cmd.clear": "Clear this conversation",
  "cmd.stop": "Stop the current run",
  "cmd.btw": "Ask a side question in a side chat (a copy of this one), without interrupting the run",
  "cmd.exportSession": "Export this chat as Markdown",
  "cmd.fork": "Continue from here in a new chat",
  "cmd.modeSet.plan": "Plan mode on: Polymind reads and plans, nothing is changed.",
  "cmd.modeSet.act": "Act mode on: Polymind can make changes with your approval.",
  "cmd.modeFailed": "Could not change the mode: {error}",
  "cmd.unknown": "There is no command /{command}. Type / to see the list. Nothing was sent.",
  "err.noKey": "No key is added for this model yet. Add one under Accounts & models.",
  "err.noKeyNamed": "No key is added for {model} yet. Add one under Accounts & models.",
  "err.rateLimited": "The provider is rate limiting this model right now. Try again in a moment or pick another model.",
  "err.auth": "The provider rejected the key. Check it under Accounts & models.",
  "err.routing": "The model you picked cannot handle this chat: it may not read images, may lack tool support, or is unavailable right now. In a chat with images pick a model that supports them, or switch back to Auto.",
  "err.noLocal": "No local model is available. Start a local runtime in Settings and download a model, then try again.",
  "err.noModel": "No usable model matches your request. Enable a provider and add a key in Settings, or start a local runtime.",
  "msg.retry": "Send again",
  "msg.retryTitle": "Send this message again as a new message at the end of the chat",
  "msg.edit": "Edit a copy",
  "msg.editTitle": "Put this message into the message box to edit it and send it as a new message (the original stays)",
  "edit.replaceTitle": "Replace your draft?",
  "edit.replaceBody": "The message box has text you have not sent. Editing this message puts its text there instead.",
  "edit.replaceConfirm": "Replace",
  "msg.tokens": "{count} tokens",
  "route.answeredBy": "Answered by {model}",
  "route.skipped": "{requested} was skipped because {reason}.",
  "route.why.rate_limit": "it hit a rate limit or its quota",
  "route.why.cooling_down": "it is paused for a while after an earlier rate limit",
  "route.why.no_key": "it has no usable key",
  "route.why.auth": "its key was refused",
  "route.why.model_unavailable": "the provider does not offer it right now",
  "route.why.network": "it could not be reached in time",
  "route.why.server_error": "its provider returned a server error",
  "route.why.unsupported": "it cannot handle this request",
  "route.why.unavailable": "it was not available",
  "route.short.rate_limit": "rate limited",
  "route.short.cooling_down": "first choice paused",
  "route.short.no_key": "no key for first choice",
  "route.short.auth": "key refused",
  "route.short.model_unavailable": "model not offered",
  "route.short.network": "first choice not reachable",
  "route.short.server_error": "provider error",
  "route.short.unsupported": "request not supported",
  "route.short.unavailable": "first choice unavailable",
  "session.main": "Main session",
  "session.new": "New session",
  "session.group": "{channel} group",
  "session.channel": "{channel} session",
  "tool.denied": "Denied",
  "tool.planBlocked": "Blocked in Plan mode",
  "tool.stopped": "Stopped",
  "clear.title": "Clear this conversation?",
  "clear.body": "Every message in this chat is removed and cannot be brought back.",
  "clear.confirm": "Clear",
  "model.unknown": "There is no model called {model}. Did you mean: {suggestions}? Type /model to see the list.",
  "model.unknownBare": "There is no model called {model}. Type /model to see the list.",
  "model.ambiguous": "{model} matches several models: {suggestions}. Type the full provider/model name.",
  "model.setNoKey": "Model set to {model}. No key is added for it yet: add one under Accounts & models, or pick another model.",
  "model.gone": "No longer offered by the provider",
  "stop.nothing": "Nothing is running in this chat.",
  "export.done": "Chat exported as a Markdown file (look in your downloads).",
  "ui.clearUnavailable":
    "Couldn’t clear the conversation. The Gateway was unavailable before clearing started. Reconnect and try again.",
  "ui.clearUncertainRefreshed":
    "The clear request may have completed. Current history was refreshed; review it before resuming queued messages.",
  "ui.clearUncertainStale":
    "The clear request may have completed. Cached history was cleared, but current history could not be refreshed; reconnect and review it before resuming queued messages.",
  "ui.clearPreceding": "A preceding /clear may have completed. Review the current conversation before retrying.",
  "ui.connectionChanged": "The Gateway connection changed. Retry the command.",
  "ui.conversationChanged": "The conversation changed. Review this message before retrying.",
  "ui.sendOnReconnect": "Message will send when the Gateway reconnects.",
  "ui.retrySoon": "The Gateway asked us to retry this message shortly.",
  "ui.revealFailed": "Couldn’t show the session workspace. Open the folder manually on the Gateway device.",
  "ui.fileLoadFailed": "Couldn’t load {path}. Check that the file still exists.",
  "ui.artifactLoadFailed": "Couldn’t load artifact {id}. Check that the artifact is still available.",
  "ui.documentMoved": "The document’s workspace changed. Reopen the document before following its links.",
  "ui.continueRun": "Continue from where you stopped. Check which actions already completed before retrying anything.",
} as const;

const tr: Record<keyof typeof en, string> = {
  "cmd.plan": "Plan moduna geç (salt okunur: inceler ve plan önerir, hiçbir şeyi değiştirmez)",
  "cmd.act": "Uygula moduna geç (onaylarınızla değişiklik yapar)",
  "cmd.compact": "Eski konuşmayı özetleyerek bağlamda yer aç",
  "cmd.deepPlanning": "Projeyi etraflıca inceleyip bir uygulama planı yaz",
  "cmd.newtask": "Bu sohbeti özetleyip yeni bir alt sohbete taşı",
  "cmd.review": "Commit edilmemiş git değişikliklerini incele",
  "cmd.init": "Projeden AGENTS.md dosyası oluştur",
  "cmd.council": "Birkaç modele sor ve yanıtları karşılaştır",
  "cmd.team": "Bir görev için ajan takımı çalıştır",
  "cmd.model": "Bu sohbetin modelini göster veya değiştir",
  "cmd.help": "Kullanılabilir komutları listele",
  "cmd.new": "Yeni sohbet başlat",
  "cmd.clear": "Bu konuşmayı temizle",
  "cmd.stop": "Çalışan işlemi durdur",
  "cmd.btw": "Yan bir soruyu yan sohbette (bu sohbetin kopyası) sor; çalışan iş bölünmez",
  "cmd.exportSession": "Bu sohbeti Markdown olarak dışa aktar",
  "cmd.fork": "Buradan yeni bir sohbette devam et",
  "cmd.modeSet.plan": "Plan modu açık: Polymind okur ve plan yapar, hiçbir şeyi değiştirmez.",
  "cmd.modeSet.act": "Uygula modu açık: Polymind onayınızla değişiklik yapabilir.",
  "cmd.modeFailed": "Mod değiştirilemedi: {error}",
  "cmd.unknown": "/{command} diye bir komut yok. Listeyi görmek için / yazın. Hiçbir şey gönderilmedi.",
  "err.noKey": "Bu model için henüz anahtar eklenmemiş. Hesaplar ve modeller'den ekleyin.",
  "err.noKeyNamed": "{model} için anahtar eklenmemiş: Hesaplar ve modeller'den ekleyin.",
  "err.rateLimited": "Sağlayıcı bu modeli şu an sınırlıyor. Biraz sonra yeniden deneyin ya da başka bir model seçin.",
  "err.auth": "Sağlayıcı anahtarı kabul etmedi. Hesaplar ve modeller'den kontrol edin.",
  "err.routing": "Seçtiğiniz model bu sohbeti işleyemiyor: görselleri okuyamıyor, araç desteği yok ya da şu an kullanılamıyor. Görselli bir sohbette görsel destekli bir model seçin ya da modeli Otomatik'e alın.",
  "err.noLocal": "Yerel model bulunamadı. Ayarlar'dan bir yerel çalışma zamanı başlatın ve bir model indirin, sonra tekrar deneyin.",
  "err.noModel": "İsteğinize uyan kullanılabilir bir model yok. Ayarlar'dan bir sağlayıcıyı etkinleştirip anahtar ekleyin ya da yerel bir çalışma zamanı başlatın.",
  "msg.retry": "Yeniden gönder",
  "msg.retryTitle": "Bu mesajı sohbetin sonuna yeni bir mesaj olarak yeniden gönder",
  "msg.edit": "Kopyasını düzenle",
  "msg.editTitle": "Bu mesajı düzenlemek için mesaj kutusuna koy ve yeni bir mesaj olarak gönder (asıl mesaj kalır)",
  "edit.replaceTitle": "Taslağınız değiştirilsin mi?",
  "edit.replaceBody": "Mesaj kutusunda gönderilmemiş bir metin var. Bu mesajı düzenlerseniz onun yerine bu mesajın metni gelir.",
  "edit.replaceConfirm": "Değiştir",
  "msg.tokens": "{count} token",
  "route.answeredBy": "Yanıtlayan: {model}",
  "route.skipped": "{requested} atlandı, çünkü {reason}.",
  "route.why.rate_limit": "hız sınırına ya da kotasına takıldı",
  "route.why.cooling_down": "önceki bir hız sınırı yüzünden bir süre bekletiliyor",
  "route.why.no_key": "kullanılabilir bir anahtarı yok",
  "route.why.auth": "anahtarı reddedildi",
  "route.why.model_unavailable": "sağlayıcı bu modeli şu an sunmuyor",
  "route.why.network": "zamanında ulaşılamadı",
  "route.why.server_error": "sağlayıcısı bir sunucu hatası verdi",
  "route.why.unsupported": "bu isteği işleyemiyor",
  "route.why.unavailable": "kullanılamıyordu",
  "route.short.rate_limit": "hız sınırı",
  "route.short.cooling_down": "ilk seçim bekletiliyor",
  "route.short.no_key": "ilk seçimin anahtarı yok",
  "route.short.auth": "anahtar reddedildi",
  "route.short.model_unavailable": "model sunulmuyor",
  "route.short.network": "ilk seçime ulaşılamadı",
  "route.short.server_error": "sağlayıcı hatası",
  "route.short.unsupported": "istek desteklenmiyor",
  "route.short.unavailable": "ilk seçim kullanılamıyordu",
  "session.main": "Ana oturum",
  "session.new": "Yeni oturum",
  "session.group": "{channel} grubu",
  "session.channel": "{channel} oturumu",
  "tool.denied": "Reddedildi",
  "tool.planBlocked": "Plan modunda engellendi",
  "tool.stopped": "Durduruldu",
  "clear.title": "Bu konuşma temizlensin mi?",
  "clear.body": "Bu sohbetteki tüm mesajlar silinir ve geri getirilemez.",
  "clear.confirm": "Temizle",
  "model.unknown": "{model} adında bir model yok. Bunlardan biri mi: {suggestions}? Listeyi görmek için /model yaz.",
  "model.unknownBare": "{model} adında bir model yok. Listeyi görmek için /model yaz.",
  "model.ambiguous": "{model} birden çok modelle eşleşiyor: {suggestions}. Tam sağlayıcı/model adını yaz.",
  "model.setNoKey": "Model {model} olarak ayarlandı. Bunun için henüz anahtar eklenmedi: Hesaplar ve modeller altından ekle ya da başka bir model seç.",
  "model.gone": "Sağlayıcı artık sunmuyor",
  "stop.nothing": "Bu sohbette çalışan bir şey yok.",
  "export.done": "Sohbet Markdown dosyası olarak dışa aktarıldı (indirilenlere bak).",
  "ui.clearUnavailable":
    "Konuşma temizlenemedi. Temizleme başlamadan önce Gateway'e ulaşılamadı. Yeniden bağlanıp tekrar deneyin.",
  "ui.clearUncertainRefreshed":
    "Temizleme isteği tamamlanmış olabilir. Güncel geçmiş yenilendi; sıradaki mesajları sürdürmeden önce gözden geçirin.",
  "ui.clearUncertainStale":
    "Temizleme isteği tamamlanmış olabilir. Önbellekteki geçmiş temizlendi ama güncel geçmiş yenilenemedi; sıradaki mesajları sürdürmeden önce yeniden bağlanıp gözden geçirin.",
  "ui.clearPreceding": "Önceki bir /clear tamamlanmış olabilir. Yeniden denemeden önce güncel konuşmayı gözden geçirin.",
  "ui.connectionChanged": "Gateway bağlantısı değişti. Komutu yeniden deneyin.",
  "ui.conversationChanged": "Konuşma değişti. Yeniden denemeden önce bu mesajı gözden geçirin.",
  "ui.sendOnReconnect": "Mesaj, Gateway yeniden bağlanınca gönderilecek.",
  "ui.retrySoon": "Gateway bu mesajın birazdan yeniden denenmesini istedi.",
  "ui.revealFailed": "Oturumun çalışma alanı gösterilemedi. Klasörü Gateway'in çalıştığı cihazda elle açın.",
  "ui.fileLoadFailed": "{path} yüklenemedi. Dosyanın hâlâ var olduğunu kontrol edin.",
  "ui.artifactLoadFailed": "{id} çıktısı yüklenemedi. Hâlâ erişilebilir olduğunu kontrol edin.",
  "ui.documentMoved": "Belgenin çalışma alanı değişti. Bağlantılarını izlemeden önce belgeyi yeniden açın.",
  "ui.continueRun": "Kaldığın yerden devam et. Bir şeyi yeniden denemeden önce hangi adımların zaten tamamlandığını kontrol et.",
};

export type ChatKey = keyof typeof en;

/** Both tables, for the completeness test. */
export const chatStringTables = { en, tr } as const;

function table(): Record<ChatKey, string> {
  const locale = String(getLocale() ?? "en").toLowerCase();
  return locale === "tr" || locale.startsWith("tr-") ? tr : en;
}

/** Translate a chat-addition key (reactive: reads the UI locale). */
export function ct(key: ChatKey, params?: Record<string, string | number>): string {
  const text = table()[key] ?? en[key];
  if (!params) {
    return text;
  }
  return text.replace(/\{(\w+)\}/g, (_, name: string) => String(params[name] ?? `{${name}}`));
}

const ARG_TR: Record<string, string> = {
  title: "başlık",
  model: "model",
  message: "mesaj",
  question: "soru",
  task: "görev",
  text: "metin",
  name: "ad",
  path: "yol",
  focus: "odak",
  level: "düzey",
  mode: "kip",
  instructions: "yönergeler",
};

/** Argument hints of the slash menu ("[title]", "<model>") in the UI language. */
export function localizeSlashArgs(args: string): string {
  if (table() !== tr) {
    return args;
  }
  return args.replace(/([<[])([a-z][a-z-]*)([>\]])/giu, (all, open: string, name: string, close: string) => {
    const word = ARG_TR[name.toLowerCase()];
    return word ? `${open}${word}${close}` : all;
  });
}
