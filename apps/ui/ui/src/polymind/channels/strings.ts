// POLYMIND: Channels page strings (EN + TR). Read through `tc()`, which follows the UI locale reactively and falls back to
// English for locales other than Turkish. The route title/subtitle used by the sidebar live in the regular catalogs
// (tabs.channels / subtitles.channels).
import { getLocale } from "../../lib/reactive/i18n.ts";
import { localizeBuiltinAgentName } from "../server-text.ts";

type Entry = readonly [en: string, tr: string];

const S = {
  unavailable: ["Channels are not available on this gateway.", "Kanallar bu ağ geçidinde kullanılamıyor."],
  reconnecting: ["Connecting to Polymind… Channels show again when the connection is back.", "Polymind'e bağlanılıyor… Bağlantı gelince kanallar yeniden görünür."],
  loading: ["Loading channels…", "Kanallar yükleniyor…"],
  retry: ["Retry", "Yeniden dene"],
  refresh: ["Refresh", "Yenile"],
  close: ["Close", "Kapat"],
  cancel: ["Cancel", "Vazgeç"],
  discardTitle: ["Discard changes?", "Değişiklikler silinsin mi?"],
  discardBody: ["The changes in this form are not saved yet.", "Bu formdaki değişiklikler henüz kaydedilmedi."],
  discardConfirm: ["Discard", "Sil"],
  keepEditing: ["Keep editing", "Düzenlemeye devam et"],
  show: ["Show", "Göster"],
  hide: ["Hide", "Gizle"],
  intro: [
    "Let people talk to your Polymind agents from Telegram, Discord, Slack or any service that can call a webhook. Tokens are never written to the settings file.",
    "İnsanların Polymind ajanlarınızla Telegram, Discord, Slack veya webhook çağırabilen herhangi bir servisten konuşmasını sağlayın. Anahtarlar asla ayar dosyasına yazılmaz.",
  ],
  detachedTitle: ["The channel service is not running in this session", "Kanal servisi bu oturumda çalışmıyor"],
  detachedBody: [
    "Your changes are saved, but channels only connect when Polymind runs with its background gateway (the desktop app). Tokens entered here are kept in memory only and the connection test is simulated.",
    "Değişiklikleriniz kaydedilir, ancak kanallar yalnızca Polymind arka plan ağ geçidiyle (masaüstü uygulaması) çalışırken bağlanır. Burada girilen anahtarlar yalnızca bellekte tutulur ve bağlantı testi simülasyondur.",
  ],
  // channels list
  listTitle: ["Your channels", "Kanallarınız"],
  listDesc: ["Each channel is one bot or endpoint. Turn it off to disconnect it without deleting it.", "Her kanal bir bot veya uç noktadır. Silmeden bağlantıyı kesmek için kapatın."],
  listEmpty: ["No channels yet. Add one below to let people reach your agents from a chat app.", "Henüz kanal yok. İnsanların ajanlarınıza bir sohbet uygulamasından ulaşabilmesi için aşağıdan ekleyin."],
  // states
  stateRunning: ["Connected", "Bağlı"],
  stateConnecting: ["Connecting…", "Bağlanıyor…"],
  stateError: ["Connection problem", "Bağlantı sorunu"],
  stateDisabled: ["Off", "Kapalı"],
  stateDetached: ["Saved, not connected", "Kaydedildi, bağlı değil"],
  stateWebhookReady: ["Ready for calls", "Çağrıya hazır"],
  // row facts
  factMessages: ["messages answered: {n}", "yanıtlanan mesaj: {n}"],
  factNoMessages: ["No messages yet", "Henüz mesaj yok"],
  factLast: ["last active {ago}", "son etkinlik {ago}"],
  factSenders: ["allowed senders: {n}", "izinli gönderen: {n}"],
  factNoSenders: ["nobody allowed yet", "henüz kimseye izin verilmedi"],
  factAllSenders: ["everyone allowed", "herkese izin verildi"],
  factAgent: ["answers as {name}", "{name} olarak yanıtlar"],
  factAgentMissing: ["its agent no longer exists, pick another", "ajanı artık yok, başka birini seçin"],
  factModel: ["model {model}", "model {model}"],
  factAutoModel: ["model chosen automatically", "model otomatik seçilir"],
  factPending: ["waiting for approval: {n}", "onay bekleyen: {n}"],
  tokenSet: ["token ending {hint}", "{hint} ile biten anahtar"],
  tokenMissing: ["no token", "anahtar yok"],
  hookSecretSet: ["secret ending {hint}", "{hint} ile biten gizli anahtar"],
  hookSecretMissing: ["no secret", "gizli anahtar yok"],
  toggleLabel: ["Turn {name} on or off", "{name} kanalını aç veya kapat"],
  // actions
  test: ["Test connection", "Bağlantıyı dene"],
  testing: ["Testing…", "Deneniyor…"],
  edit: ["Edit", "Düzenle"],
  remove: ["Delete", "Sil"],
  removeConfirm: ["Delete the channel {name}? Its token is deleted too and people can no longer reach your agents through it.", "{name} kanalı silinsin mi? Anahtarı da silinir ve insanlar artık ajanlarınıza bu kanal üzerinden ulaşamaz."],
  removed: ["Channel {name} deleted.", "{name} kanalı silindi."],
  testOk: ["Connection works.", "Bağlantı çalışıyor."],
  testOkAs: ["Connection works ({who}).", "Bağlantı çalışıyor ({who})."],
  testFail: ["Connection failed: {detail}", "Bağlantı kurulamadı: {detail}"],
  testFailBare: ["Connection failed.", "Bağlantı kurulamadı."],
  testSimulated: ["Simulated check, nothing was sent to the platform.", "Simülasyon denemesi, platforma hiçbir şey gönderilmedi."],
  testAt: ["checked {ago}", "{ago} denendi"],
  // add
  addTitle: ["Add a channel", "Kanal ekle"],
  addDesc: ["Pick where people will talk to Polymind.", "İnsanların Polymind ile nerede konuşacağını seçin."],
  add: ["Add", "Ekle"],
  notAvailable: ["Not available", "Kullanılamıyor"],
  // kind help
  helpTelegram: [
    "Create a bot with @BotFather in Telegram and paste the token it gives you. Polymind checks for new messages from this computer, so no public address is needed.",
    "Telegram'da @BotFather ile bir bot oluşturun ve verdiği anahtarı yapıştırın. Polymind yeni mesajları bu bilgisayardan kontrol eder, herkese açık bir adres gerekmez.",
  ],
  helpDiscord: [
    "In the Discord developer portal create an application, add a bot, turn on the Message Content intent and paste the bot token. Invite the bot to your server.",
    "Discord geliştirici portalında bir uygulama oluşturun, bir bot ekleyin, Message Content iznini açın ve bot anahtarını yapıştırın. Botu sunucunuza davet edin.",
  ],
  helpSlack: [
    "Create a Slack app with Socket Mode, install it to your workspace, then paste the bot token (xoxb-…) and the app-level token (xapp-…).",
    "Socket Mode açık bir Slack uygulaması oluşturun, çalışma alanınıza kurun, sonra bot anahtarını (xoxb-…) ve uygulama düzeyi anahtarı (xapp-…) yapıştırın.",
  ],
  helpWebhook: [
    "Any service can send a message by calling this channel's address (shown after you add it) with the secret in the X-Polymind-Hook-Secret header. The agent's answer is returned in the response.",
    "Herhangi bir servis, bu kanalın adresini (eklediğinizde gösterilir) gizli anahtar X-Polymind-Hook-Secret başlığında olacak şekilde çağırarak mesaj gönderebilir. Ajanın yanıtı cevapta döner.",
  ],
  // form
  formAddTitle: ["New {kind} channel", "Yeni {kind} kanalı"],
  formEditTitle: ["Edit {name}", "{name} kanalını düzenle"],
  fName: ["Name", "Ad"],
  fNameHint: ["Only shown to you.", "Yalnızca sizin göreceğiniz ad."],
  fToken: ["Bot token", "Bot anahtarı"],
  fTokenSecret: ["Webhook secret", "Webhook gizli anahtarı"],
  fAppToken: ["App-level token (Socket Mode)", "Uygulama düzeyi anahtar (Socket Mode)"],
  fSecretSet: ["Set (ends {hint}). Leave empty to keep it.", "Ayarlı ({hint} ile biter). Korumak için boş bırakın."],
  fSecretEmpty: ["Paste the token", "Anahtarı yapıştırın"],
  fSecretNone: ["Not set yet", "Henüz ayarlanmadı"],
  fHookSecretSet: ["Set (ends {hint}). Only creating a new one below changes it.", "Ayarlı ({hint} ile biter). Yalnızca aşağıdan yenisini oluşturmak değiştirir."],
  fAgent: ["Agent that answers", "Yanıtlayan ajan"],
  fAgentDefault: ["Default agent", "Varsayılan ajan"],
  fAgentMissing: ["Deleted agent", "Silinmiş ajan"],
  fModel: ["Model", "Model"],
  fModelAuto: ["Default model", "Varsayılan model"],
  fModelFree: ["Free models only", "Yalnızca ücretsiz modeller"],
  fModelAny: ["Automatic (any model)", "Otomatik (herhangi bir model)"],
  fAllow: ["Allowed senders", "İzinli göndericiler"],
  fAllowHint: [
    "One user id per line (a user name does not work: it can change). Anyone else who writes to the bot gets a pairing code that you approve below. Use * to allow everyone.",
    "Her satıra bir kullanıcı kimliği (kullanıcı adı geçmez: değişebilir). Bota yazan diğer herkes aşağıda onaylayacağınız bir eşleştirme kodu alır. Herkese izin vermek için * yazın.",
  ],
  fAllowEveryone: [
    "With * anyone who finds this bot can talk to your agent and use its tools. Only use it for a bot nobody else can reach.",
    "* ile bu botu bulan herkes ajanınızla konuşabilir ve araçlarını kullanabilir. Yalnızca başkasının ulaşamadığı bir bot için kullanın.",
  ],
  fMention: ["Only answer when mentioned in groups", "Gruplarda yalnızca anıldığında yanıtla"],
  fMentionDesc: ["Direct messages are always answered.", "Doğrudan mesajlar her zaman yanıtlanır."],
  fEnabled: ["Connect this channel", "Bu kanalı bağla"],
  fDefaultTo: ["Default destination (optional)", "Varsayılan hedef (isteğe bağlı)"],
  fDefaultToHint: ["Chat or channel id used when an automation sends here without a target.", "Bir otomasyon hedef belirtmeden buraya gönderdiğinde kullanılan sohbet veya kanal kimliği."],
  fUrl: ["Send answers to this address (optional)", "Yanıtları bu adrese gönder (isteğe bağlı)"],
  fUrlHint: ["Used by automations that deliver to this webhook channel.", "Bu webhook kanalına teslim eden otomasyonlar tarafından kullanılır."],
  fRotate: ["Create a new secret when saving", "Kaydederken yeni gizli anahtar oluştur"],
  fRotateHint: ["The old secret stops working immediately.", "Eski gizli anahtar hemen çalışmaz hale gelir."],
  save: ["Save", "Kaydet"],
  saveAdd: ["Add channel", "Kanalı ekle"],
  saved: ["Channel saved.", "Kanal kaydedildi."],
  added: ["Channel {name} added.", "{name} kanalı eklendi."],
  // webhook
  hookUrl: ["Address", "Adres"],
  hookPath: ["Path (the API server address is added when it runs)", "Yol (API sunucusu çalışınca adresi eklenir)"],
  hookHeader: ["Send the secret in the header X-Polymind-Hook-Secret.", "Gizli anahtarı X-Polymind-Hook-Secret başlığında gönderin."],
  hookApiOff: [
    "The local API server is off, so nothing can reach this address yet. Turn on \"Local API server\" on the Access page.",
    "Yerel API sunucusu kapalı, bu yüzden bu adrese henüz ulaşılamıyor. Erişim sayfasında \"Yerel API sunucusu\"nu açın.",
  ],
  hookDetached: [
    "Only the path is known here: the full address is this path after the address of the local API server (turn it on on the Access page; the desktop app shows its address there).",
    "Burada yalnızca yol biliniyor: tam adres, yerel API sunucusunun adresinin ardına bu yolun eklenmesiyle oluşur (Erişim sayfasından açın; masaüstü uygulaması adresi orada gösterir).",
  ],
  removeTitle: ["Delete channel", "Kanalı sil"],
  secretOnceTitle: ["Copy the webhook secret now", "Webhook gizli anahtarını şimdi kopyalayın"],
  secretOnceBody: ["It is shown only this once. Afterwards Polymind keeps only the last four characters on screen.", "Yalnızca bir kez gösterilir. Sonrasında ekranda yalnızca son dört karakter tutulur."],
  copy: ["Copy", "Kopyala"],
  // pairing
  pairTitle: ["Pairing requests", "Eşleştirme istekleri"],
  pairDesc: [
    "Someone who is not on a channel's allowed list wrote to the bot and received a code. Approve the person you know, deny the rest. Requests expire after {min} minutes.",
    "Bir kanalın izinli listesinde olmayan biri bota yazdı ve bir kod aldı. Tanıdığınız kişiyi onaylayın, diğerlerini reddedin. İstekler {min} dakika sonra sona erer.",
  ],
  pairEmpty: ["No one is waiting for approval.", "Onay bekleyen kimse yok."],
  pairEmptyDetached: ["Pairing requests appear here once channels are connected.", "Kanallar bağlandığında eşleştirme istekleri burada görünür."],
  pairFrom: ["Sender {sender} on {channel}", "{channel} üzerinde gönderen {sender}"],
  pairCode: ["code {code}", "kod {code}"],
  pairExpires: ["expires {ago}", "{ago} sona erer"],
  pairApprove: ["Approve", "Onayla"],
  pairDeny: ["Deny", "Reddet"],
  pairApproved: ["{sender} can now talk to your agent.", "{sender} artık ajanınızla konuşabilir."],
  pairDenied: ["Request from {sender} denied.", "{sender} isteği reddedildi."],
  pairLimit: ["At most {n} waiting requests per channel; extra ones are refused.", "Kanal başına en fazla {n} bekleyen istek; fazlası reddedilir."],
  fSubscriptionPublic: [
    "This model runs on your own signed-in account (a subscription CLI). With no allowed senders (or with *), anyone who reaches this bot uses your account. Add allowed senders, or pick another model.",
    "Bu model kendi oturum açtığınız hesabınızla çalışır (abonelik komut satırı aracı). İzinli gönderici yoksa (ya da * varsa) bu bota ulaşan herkes hesabınızı kullanır. İzinli göndericiler ekleyin ya da başka bir model seçin.",
  ],
  savedSubscriptionPublic: [
    "Channel saved. Note: its model runs on your own signed-in account and the bot has no allowed senders, so anyone who reaches it uses your account.",
    "Kanal kaydedildi. Not: modeli kendi oturum açtığınız hesabınızla çalışıyor ve botun izinli göndericisi yok; ona ulaşan herkes hesabınızı kullanır.",
  ],
  // errors
  errUnknownModel: ["That model is not known to Polymind. Pick one from the list.", "Bu model Polymind'de tanınmıyor. Listeden bir model seçin."],
  errPrivateUrl: [
    "The outgoing address must be on the public internet, not this computer or a private network.",
    "Giden adres genel internette olmalı; bu bilgisayar ya da özel bir ağ olamaz.",
  ],
  actionFailed: ["Something went wrong: {e}", "Bir sorun oluştu: {e}"],
  needName: ["Give the channel a name.", "Kanala bir ad verin."],
  offline: ["Polymind is not connected right now. Try again once it is back.", "Polymind şu anda bağlı değil. Bağlantı geri gelince yeniden deneyin."],
} as const satisfies Record<string, Entry>;

const REASONS_TR: Record<string, string> = {
  whatsapp: "WhatsApp için bağlı bir telefon oturumu gerekir; Polymind'de WhatsApp bağlayıcısı yok.",
  signal: "Polymind'de Signal bağlayıcısı yok (signal-cli hizmeti gerekir).",
  imessage: "Polymind'de iMessage bağlayıcısı yok.",
  matrix: "Polymind'de Matrix bağlayıcısı henüz yok.",
  msteams: "Polymind'de Microsoft Teams bağlayıcısı henüz yok.",
};

/** The reason a connector is unavailable (the server sends English; Turkish is looked up by connector id). */
export function kindReason(id: string, serverText: string | null): string {
  return getLocale() === "tr" ? (REASONS_TR[id] ?? serverText ?? "") : (serverText ?? "");
}

export type ChannelStringKey = keyof typeof S;

export function tc(key: ChannelStringKey, params?: Record<string, string | number>): string {
  const entry: Entry = S[key];
  const text = getLocale() === "tr" ? entry[1] : entry[0];
  return params ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? `{${k}}`)) : text;
}

/** An agent's name in the UI language. The server lists built-in agents (id `builtin:<name>`) in English. */
export function agentLabel(agent: { id: string; name: string }): string {
  return localizeBuiltinAgentName(agent.name, agent.id.startsWith("builtin:"));
}
