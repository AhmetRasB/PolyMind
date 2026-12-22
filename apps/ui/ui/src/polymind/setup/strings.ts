// POLYMIND: setup wizard strings (EN + TR); other locales fall back to English.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Pair = readonly [en: string, tr: string];

export const L = (p: Pair): string => (String(getLocale()).toLowerCase().startsWith("tr") ? p[1] : p[0]);

export const SS = {
  title: ["Set up your models", "Modellerinizi kurun"],
  subtitle: ["Get free API keys step by step. Takes a few minutes and you can redo it any time.", "Ücretsiz API anahtarlarını adım adım alın. Birkaç dakika sürer, istediğiniz zaman tekrar yapabilirsiniz."],
  unavailable: ["Setup is not available on this gateway.", "Kurulum bu ağ geçidinde kullanılamıyor."],
  reconnecting: ["Connecting to Polymind… Setup shows again when the connection is back.", "Polymind'e bağlanılıyor… Bağlantı gelince kurulum yeniden görünür."],
  loading: ["Loading providers…", "Sağlayıcılar yükleniyor…"],
  noProviders: ["This gateway offers no free providers that need a key.", "Bu ağ geçidinde anahtar isteyen ücretsiz sağlayıcı yok."],
  retry: ["Retry", "Yeniden dene"],
  welcomeTitle: ["Welcome to Polymind", "Polymind'e hoş geldiniz"],
  welcomeBody: [
    "Polymind routes your requests to free models first. Some providers need nothing at all; others give a free key after a short sign-up. We will go through the ones you pick, one at a time.",
    "Polymind isteklerinizi önce ücretsiz modellere yönlendirir. Bazı sağlayıcılar hiçbir şey istemez; diğerleri kısa bir kayıttan sonra ücretsiz anahtar verir. Seçtiklerinizi tek tek birlikte kuracağız.",
  ],
  keylessNow: ["Already usable without a key:", "Anahtarsız hemen kullanılabilir:"],
  privacy: [
    "You sign up on each provider's own website. Polymind never pays, bills or creates accounts for you, and keys are stored only on this computer.",
    "Her sağlayıcıya kendi sitesinden kaydolursunuz. Polymind sizin adınıza ödeme yapmaz, ücret almaz, hesap açmaz; anahtarlar yalnızca bu bilgisayarda saklanır.",
  ],
  start: ["Start", "Başla"],
  later: ["Later", "Sonra"],
  pickTitle: ["Which providers do you want?", "Hangi sağlayıcıları istiyorsunuz?"],
  pickBody: [
    "The first few are the easiest. You can add the rest later from Accounts & models.",
    "İlk birkaçı en kolayıdır. Kalanları sonra Hesaplar ve modeller'den ekleyebilirsiniz.",
  ],
  hasKey: ["key added", "anahtar var"],
  needsCard: ["extra sign-up step", "ek kayıt adımı"],
  keyAria: ["{name} API key", "{name} API anahtarı"],
  advanced: ["advanced", "ileri düzey"],
  continue: ["Continue", "Devam"],
  noneSelected: ["Continue without any", "Hiçbiri olmadan devam"],
  back: ["Back", "Geri"],
  stepOf: ["Step", "Adım"],
  cardWarning: [
    "This provider asks for extra account details on its own website before the key works. Polymind never sees or handles them. Skip this one if you prefer.",
    "Bu sağlayıcı, anahtar çalışmadan önce kendi sitesinde ek hesap bilgisi ister. Polymind bunları görmez ve işlemez. İstemiyorsanız bunu atlayın.",
  ],
  openSite: ["Open the sign-up page", "Kayıt sayfasını aç"],
  pasteKey: ["Paste your API key", "API anahtarınızı yapıştırın"],
  show: ["Show or hide the key", "Anahtarı göster veya gizle"],
  prefixHint: ["This key usually starts with", "Bu anahtar genelde şununla başlar:"],
  saveTest: ["Save and test", "Kaydet ve test et"],
  testing: ["Testing…", "Test ediliyor…"],
  skip: ["Skip", "Atla"],
  next: ["Next provider", "Sonraki sağlayıcı"],
  finish: ["Finish", "Bitir"],
  works: ["Works", "Çalışıyor"],
  failed: ["The test failed:", "Test başarısız:"],
  failedGeneric: ["Check the key and try again.", "Anahtarı kontrol edip tekrar deneyin."],
  failedShort: ["failed", "başarısız"],
  skipped: ["skipped", "atlandı"],
  doneTitle: ["All set", "Hazır"],
  doneBody: [
    "You can add or change keys any time in Accounts & models.",
    "Anahtarları istediğiniz zaman Hesaplar ve modeller'den ekleyip değiştirebilirsiniz.",
  ],
  startChat: ["Start chatting", "Sohbete başla"],
  addMore: ["Add more providers", "Daha fazla sağlayıcı ekle"],
} satisfies Record<string, Pair>;
