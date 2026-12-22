// POLYMIND: Secrets strings (EN + TR).
import { makeTranslator, type Entry } from "../common/translate.ts";

const S = {
  title: ["Secrets", "Gizli Bilgiler"],
  subtitle: [
    "API keys kept in this computer's secure keychain. Only names and status are shown here, never the values.",
    "Bu bilgisayarın güvenli anahtar zincirinde tutulan API anahtarları. Burada yalnızca adlar ve durum görünür, değerler asla.",
  ],
  unavailable: ["Secrets are not available on this gateway.", "Gizli bilgiler bu ağ geçidinde kullanılamıyor."],
  reconnecting: ["Connecting to Polymind… Secrets show again when the connection is back.", "Polymind'e bağlanılıyor… Bağlantı gelince gizli bilgiler yeniden görünür."],
  loading: ["Loading…", "Yükleniyor…"],
  retry: ["Retry", "Yeniden dene"],
  refresh: ["Refresh", "Yenile"],
  close: ["Close", "Kapat"],
  cancel: ["Cancel", "Vazgeç"],
  loadFailed: ["Could not load the secrets: {e}", "Gizli bilgiler yüklenemedi: {e}"],
  offline: ["Not connected to Polymind. Wait for the connection to come back, then try again.", "Polymind'e bağlı değil. Bağlantı geri gelince yeniden deneyin."],
  keyGone: ["This key no longer exists. It was probably deleted in another window.", "Bu anahtar artık yok. Büyük olasılıkla başka bir pencerede silindi."],
  actionFailed: ["Something went wrong: {e}", "Bir sorun oluştu: {e}"],
  addSecret: ["Add a key", "Anahtar ekle"],
  storeNote: [
    "A key is sent once to the keychain and never comes back to this screen. To change it, replace it.",
    "Anahtar anahtar zincirine bir kez gönderilir ve bu ekrana asla geri gelmez. Değiştirmek için üzerine yazın.",
  ],
  // sections
  storedTitle: ["Stored keys", "Kayıtlı anahtarlar"],
  storedDesc: ["Providers that have at least one key.", "En az bir anahtarı olan sağlayıcılar."],
  storedEmpty: ["No key is stored yet. Add one to use a provider's models.", "Henüz kayıtlı anahtar yok. Bir sağlayıcının modellerini kullanmak için ekleyin."],
  missingTitle: ["Not set", "Ayarlanmamış"],
  missingDesc: ["Providers that accept an API key and do not have one yet.", "API anahtarı kabul eden ve henüz anahtarı olmayan sağlayıcılar."],
  // row
  statusSet: ["Set", "Ayarlı"],
  statusNotSet: ["Not set", "Ayarlı değil"],
  keyOk: ["Working", "Çalışıyor"],
  keyDisabled: ["Disabled", "Devre dışı"],
  keyCooldown: ["Cooling down", "Dinleniyor"],
  keyError: ["Last use failed", "Son kullanım başarısız"],
  fromEnv: ["From the {name} environment variable", "{name} ortam değişkeninden"],
  fromEnvUnnamed: ["From an environment variable", "Bir ortam değişkeninden"],
  updated: ["Updated {t}", "Güncellendi: {t}"],
  updatedUnknown: ["Added earlier, date unknown", "Daha önce eklendi, tarih bilinmiyor"],
  providerOff: ["Provider is off", "Sağlayıcı kapalı"],
  custom: ["Custom", "Özel"],
  getKey: ["Get a key", "Anahtar al"],
  // actions
  test: ["Test", "Dene"],
  testing: ["Testing…", "Deneniyor…"],
  testOk: ["Works ({ms} ms)", "Çalışıyor ({ms} ms)"],
  testFail: ["Did not work: {e}", "Çalışmadı: {e}"],
  testFailNoText: ["Did not work.", "Çalışmadı."],
  add: ["Add a key", "Anahtar ekle"],
  addFor: ["Add a key for {provider}", "{provider} için anahtar ekle"],
  testFor: ["Test the keys of {provider}", "{provider} anahtarlarını dene"],
  replaceFor: ["Replace the key \"{label}\" of {provider}", "{provider} sağlayıcısının \"{label}\" anahtarını değiştir"],
  removeFor: ["Delete the key \"{label}\" of {provider}", "{provider} sağlayıcısının \"{label}\" anahtarını sil"],
  getKeyFor: ["Get a key for {provider} (opens in a new window)", "{provider} için anahtar al (yeni pencerede açılır)"],
  replace: ["Replace", "Değiştir"],
  remove: ["Delete", "Sil"],
  // dialog
  dlgAddTitle: ["Add a key", "Anahtar ekle"],
  dlgReplaceTitle: ["Replace key", "Anahtarı değiştir"],
  dlgProvider: ["Provider", "Sağlayıcı"],
  dlgLabel: ["Name of the key", "Anahtarın adı"],
  dlgLabelHint: ["Optional. Use it to tell several keys of one provider apart.", "İsteğe bağlı. Aynı sağlayıcının birden çok anahtarını ayırt etmek için."],
  dlgValue: ["API key", "API anahtarı"],
  dlgValuePh: ["Paste the key here", "Anahtarı buraya yapıştırın"],
  dlgShow: ["Show or hide the key", "Anahtarı göster veya gizle"],
  dlgSave: ["Save to keychain", "Anahtar zincirine kaydet"],
  dlgSaving: ["Saving…", "Kaydediliyor…"],
  dlgReplaceNote: ["The old value is overwritten and cannot be shown again.", "Eski değerin üzerine yazılır ve bir daha gösterilemez."],
  dlgPickProvider: ["Choose a provider", "Bir sağlayıcı seçin"],
  dlgValueSpace: [
    "That does not look like an API key: it may not contain spaces or line breaks.",
    "Bu bir API anahtarına benzemiyor: boşluk veya satır sonu içeremez.",
  ],
  dlgValueLong: [
    "That is too long for an API key (at most 4096 characters). Check that only the key was pasted.",
    "Bu bir API anahtarı için fazla uzun (en çok 4096 karakter). Yalnızca anahtarın yapıştırıldığını kontrol edin.",
  ],
  dlgValueChars: [
    "That does not look like an API key: keys use only plain Latin letters, digits and symbols.",
    "Bu bir API anahtarına benzemiyor: anahtarlar yalnızca düz Latin harfleri, rakamlar ve simgeler içerir.",
  ],
  dlgLabelBad: [
    "The name may use Latin letters (a-z), digits, space, '-', '_' and '.' (at most 40), and cannot be \"env\".",
    "Ad yalnızca Latin harfleri (a-z, Türkçe karakter olmadan), rakam, boşluk, '-', '_' ve '.' içerebilir (en çok 40) ve \"env\" olamaz.",
  ],
  dlgLabelTaken: [
    "This provider already has a key with that name. Pick another name, or use Replace on that key.",
    "Bu sağlayıcının bu adda bir anahtarı zaten var. Başka bir ad seçin ya da o anahtarda Değiştir'i kullanın.",
  ],
  dlgReplaceGone: [
    "This key was deleted in the meantime (perhaps in another window). Close this dialog and add it again.",
    "Bu anahtar bu arada silindi (belki başka bir pencerede). Bu pencereyi kapatıp yeniden ekleyin.",
  ],
  dlgCliProvider: [
    "This provider signs in through its own command-line tool, so it takes no API key here.",
    "Bu sağlayıcı kendi komut satırı aracıyla oturum açar; burada API anahtarı almaz.",
  ],
  saved: ["Saved. The key is in the keychain.", "Kaydedildi. Anahtar, anahtar zincirinde."],
  // delete
  delTitle: ["Delete this key?", "Bu anahtar silinsin mi?"],
  delText: [
    "\"{label}\" of {provider} will be removed from the keychain. Chats that use this provider will stop working until you add a key again.",
    "{provider} sağlayıcısının \"{label}\" anahtarı anahtar zincirinden silinecek. Yeni bir anahtar ekleyene kadar bu sağlayıcıyı kullanan sohbetler çalışmaz."
  ],
  delConfirm: ["Delete key", "Anahtarı sil"],
  deleted: ["The key was deleted.", "Anahtar silindi."],
} as const satisfies Record<string, Entry>;

export type SecKey = keyof typeof S;
export const tsec = makeTranslator<SecKey>(S);
