// POLYMIND: setup wizard strings (EN + TR); other locales fall back to English.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Pair = readonly [en: string, tr: string];

export const L = (p: Pair): string => (String(getLocale()).toLowerCase().startsWith("tr") ? p[1] : p[0]);

export const SS = {
  title: ["Set up your models", "Modellerini kur"],
  subtitle: ["Get free API keys step by step. Takes a few minutes and you can redo it any time.", "Ücretsiz API anahtarlarını adım adım al. Birkaç dakika sürer, istediğin zaman tekrar yapabilirsin."],
  unavailable: ["Setup is not available on this gateway.", "Kurulum bu ağ geçidinde kullanılamıyor."],
  welcomeTitle: ["Welcome to Polymind", "Polymind'e hoş geldin"],
  welcomeBody: [
    "Polymind routes your requests to free models first. Some providers need nothing at all; others give a free key after a short sign-up. We will go through the ones you pick, one at a time.",
    "Polymind isteklerini önce ücretsiz modellere yönlendirir. Bazı sağlayıcılar hiçbir şey istemez; diğerleri kısa bir kayıttan sonra ücretsiz anahtar verir. Seçtiklerini tek tek birlikte yapacağız.",
  ],
  keylessNow: ["Already usable without a key:", "Anahtarsız hemen kullanılabilir:"],
  privacy: [
    "You sign up on each provider's own website. Polymind never pays, bills or creates accounts for you, and keys are stored only on this computer.",
    "Her sağlayıcıya kendi sitesinden kaydolursun. Polymind senin adına ödeme yapmaz, ücret almaz, hesap açmaz; anahtarlar yalnızca bu bilgisayarda saklanır.",
  ],
  start: ["Start", "Başla"],
  later: ["Later", "Sonra"],
  pickTitle: ["Which providers do you want?", "Hangi sağlayıcıları istiyorsun?"],
  pickBody: [
    "The first few are the easiest: no card needed. You can add the rest later from Accounts & models.",
    "İlk birkaçı en kolayı: kart gerekmez. Kalanları sonra Hesaplar ve modeller'den ekleyebilirsin.",
  ],
  hasKey: ["key added", "anahtar var"],
  needsCard: ["needs a card", "kart gerekir"],
  advanced: ["advanced", "ileri düzey"],
  continue: ["Continue", "Devam"],
  noneSelected: ["Continue without any", "Hiçbiri olmadan devam"],
  back: ["Back", "Geri"],
  stepOf: ["Step", "Adım"],
  cardWarning: [
    "This provider asks for a payment method before it grants its trial credit. Skip it if you do not want that.",
    "Bu sağlayıcı deneme kredisini vermeden önce ödeme yöntemi ister. İstemiyorsan atla.",
  ],
  openSite: ["Open the sign-up page", "Kayıt sayfasını aç"],
  pasteKey: ["Paste your API key", "API anahtarını yapıştır"],
  show: ["Show or hide the key", "Anahtarı göster veya gizle"],
  prefixHint: ["This key usually starts with", "Bu anahtar genelde şununla başlar:"],
  saveTest: ["Save and test", "Kaydet ve test et"],
  testing: ["Testing…", "Test ediliyor…"],
  skip: ["Skip", "Atla"],
  next: ["Next provider", "Sonraki sağlayıcı"],
  finish: ["Finish", "Bitir"],
  works: ["Works", "Çalışıyor"],
  failed: ["The test failed:", "Test başarısız:"],
  failedGeneric: ["Check the key and try again.", "Anahtarı kontrol edip tekrar dene."],
  failedShort: ["failed", "başarısız"],
  skipped: ["skipped", "atlandı"],
  doneTitle: ["All set", "Hazır"],
  doneBody: [
    "You can add or change keys any time in Accounts & models.",
    "Anahtarları istediğin zaman Hesaplar ve modeller'den ekleyip değiştirebilirsin.",
  ],
  startChat: ["Start chatting", "Sohbete başla"],
  addMore: ["Add more providers", "Daha fazla sağlayıcı ekle"],
} satisfies Record<string, Pair>;
