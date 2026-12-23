// POLYMIND: shell strings (English + Turkish) for the pages Polymind does not have, the token screen and notifications.
import { getLocale } from "../../lib/reactive/i18n.ts";

const en = {
  "hidden.title": "This page isn't part of Polymind.",
  "hidden.description": "Polymind does not have this page. Go back to chat to keep working.",
  "hidden.goToChat": "Back to chat",
  "attention.addKey.title": "Add a key to get more models",
  "attention.addKey.detail": "Free models work without a key. Add one to unlock more.",
  "attention.addKey.action": "Open Accounts & models",
  "link.missing.title": "Polymind needs its access link",
  "link.missing.summary":
    "This window was opened without a valid link, so Polymind cannot tell that it belongs to you.",
  "link.wrong.title": "This link does not match the running Polymind",
  "link.wrong.summary":
    "The access token is wrong or from an earlier run. Polymind creates a new one every time it starts.",
  "link.step.desktop":
    "Desktop app: quit Polymind and start it again. It opens with the right link by itself.",
  // The desktop app never prints an address (S0-11): only a server started from a terminal does, and a debug desktop
  // build after the user allows its QA link.
  "link.step.browser":
    "In a browser: open the whole link, including the part after #token=, that the Polymind server printed in the terminal it was started from. The desktop app prints no link (a debug build does only after you allow it).",
  "link.step.then": "Then reload this page. You can also paste the token into the field above and press Connect.",
  "link.network.title": "Polymind cannot be reached",
  "link.network.summary": "Nothing answered at {host}. Polymind may have been closed.",
  "link.network.step.desktop": "Desktop app: start Polymind again.",
  "link.network.step.browser":
    "In a browser: make sure the Polymind server is running, then open the link it printed in its terminal.",
  "link.help.title": "How do I get in?",
};

const tr: Record<keyof typeof en, string> = {
  "hidden.title": "Bu sayfa Polymind'de yok.",
  "hidden.description": "Polymind'de böyle bir sayfa bulunmuyor. Çalışmaya devam etmek için sohbete dönün.",
  "hidden.goToChat": "Sohbete dön",
  "attention.addKey.title": "Daha fazla model için bir anahtar ekleyin",
  "attention.addKey.detail": "Ücretsiz modeller anahtarsız çalışır. Daha fazlası için bir anahtar ekleyin.",
  "attention.addKey.action": "Hesaplar ve modeller'i aç",
  "link.missing.title": "Polymind'in erişim bağlantısı gerekiyor",
  "link.missing.summary":
    "Bu pencere geçerli bir bağlantı olmadan açıldı; Polymind de bunun size ait olduğunu doğrulayamıyor.",
  "link.wrong.title": "Bu bağlantı çalışan Polymind ile eşleşmiyor",
  "link.wrong.summary":
    "Gizli anahtar yanlış ya da önceki bir çalıştırmaya ait. Polymind her başladığında yenisini oluşturur.",
  "link.step.desktop":
    "Masaüstü uygulaması: Polymind'i kapatıp yeniden açın. Doğru bağlantıyla kendiliğinden açılır.",
  "link.step.browser":
    "Tarayıcıda: Polymind sunucusunun başlatıldığı terminale yazdığı bağlantıyı, #token= sonrasındaki kısım dahil tamamıyla açın. Masaüstü uygulaması bağlantı yazdırmaz (hata ayıklama sürümü yalnızca siz izin verince yazdırır).",
  "link.step.then":
    "Sonra bu sayfayı yenileyin. Gizli anahtarı yukarıdaki alana yapıştırıp Bağlan'a da basabilirsiniz.",
  "link.network.title": "Polymind'e ulaşılamıyor",
  "link.network.summary": "{host} adresinden yanıt gelmedi. Polymind kapatılmış olabilir.",
  "link.network.step.desktop": "Masaüstü uygulaması: Polymind'i yeniden başlatın.",
  "link.network.step.browser":
    "Tarayıcıda: Polymind sunucusunun çalıştığından emin olun, sonra terminaline yazdığı bağlantıyı açın.",
  "link.help.title": "Nasıl giriş yaparım?",
};

export type ShellKey = keyof typeof en;

export function pshell(key: ShellKey, params?: Record<string, string | number>): string {
  const dict: Record<ShellKey, string> = getLocale() === "tr" ? tr : en;
  let s = dict[key] ?? en[key] ?? key;
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      s = s.split(`{${k}}`).join(String(v));
    }
  }
  return s;
}
