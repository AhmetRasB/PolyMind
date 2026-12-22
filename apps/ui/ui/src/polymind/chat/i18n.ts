// POLYMIND: strings of the chat additions (slash commands, run errors, message actions, token counts).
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
  "err.noKey": "No key is added for this model yet. Add one under Accounts & models.",
  "err.noKeyNamed": "No key is added for {model} yet. Add one under Accounts & models.",
  "err.rateLimited": "The provider is rate limiting this model right now. Try again in a moment or pick another model.",
  "err.auth": "The provider rejected the key. Check it under Accounts & models.",
  "err.routing": "The model you picked cannot handle this chat: it may not read images, may lack tool support, or is unavailable right now. In a chat with images pick a model that supports them, or switch back to Auto.",
  "err.noLocal": "No local model is available. Start a local runtime in Settings and download a model, then try again.",
  "err.noModel": "No usable model matches your request. Enable a provider and add a key in Settings, or start a local runtime.",
  "msg.retry": "Try again",
  "msg.retryTitle": "Send the last message again",
  "msg.edit": "Edit and resend",
  "msg.editTitle": "Edit this message and send it again",
  "msg.tokens": "{count} tokens",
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
  "stop.nothing": "Nothing is running in this chat.",
  "export.done": "Chat exported as a Markdown file (look in your downloads).",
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
  "err.noKey": "Bu model için henüz anahtar eklenmemiş. Hesaplar ve modeller'den ekleyin.",
  "err.noKeyNamed": "{model} için anahtar eklenmemiş: Hesaplar ve modeller'den ekleyin.",
  "err.rateLimited": "Sağlayıcı bu modeli şu an sınırlıyor. Biraz sonra yeniden deneyin ya da başka bir model seçin.",
  "err.auth": "Sağlayıcı anahtarı kabul etmedi. Hesaplar ve modeller'den kontrol edin.",
  "err.routing": "Seçtiğiniz model bu sohbeti işleyemiyor: görselleri okuyamıyor, araç desteği yok ya da şu an kullanılamıyor. Görselli bir sohbette görsel destekli bir model seçin ya da modeli Otomatik'e alın.",
  "err.noLocal": "Yerel model bulunamadı. Ayarlar'dan bir yerel çalışma zamanı başlatın ve bir model indirin, sonra tekrar deneyin.",
  "err.noModel": "İsteğinize uyan kullanılabilir bir model yok. Ayarlar'dan bir sağlayıcıyı etkinleştirip anahtar ekleyin ya da yerel bir çalışma zamanı başlatın.",
  "msg.retry": "Yeniden dene",
  "msg.retryTitle": "Son mesajı yeniden gönder",
  "msg.edit": "Düzenle ve yeniden gönder",
  "msg.editTitle": "Bu mesajı düzenleyip yeniden gönder",
  "msg.tokens": "{count} token",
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
  "stop.nothing": "Bu sohbette çalışan bir şey yok.",
  "export.done": "Sohbet Markdown dosyası olarak dışa aktarıldı (indirilenlere bak).",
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
