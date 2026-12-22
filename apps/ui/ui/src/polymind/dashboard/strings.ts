// POLYMIND: Dashboard strings (EN + TR).
import { makeTranslator, type Entry } from "../common/translate.ts";

const S = {
  title: ["Dashboard", "Pano"],
  subtitle: ["What is happening on this computer right now: sessions, models and today's activity.", "Bu bilgisayarda şu an olanlar: oturumlar, modeller ve bugünkü etkinlik."],
  unavailable: ["This version of Polymind has no dashboard.", "Polymind'in bu sürümünde pano yok."],
  loading: ["Loading…", "Yükleniyor…"],
  refresh: ["Refresh", "Yenile"],
  refreshing: ["Refreshing…", "Yenileniyor…"],
  retry: ["Retry", "Yeniden dene"],
  close: ["Close", "Kapat"],
  // setup nudge
  noModelsTitle: ["No model is ready yet", "Henüz hazır bir model yok"],
  noModelsText: [
    "Add a free API key or install a local model, then you can start chatting.",
    "Ücretsiz bir API anahtarı ekleyin ya da yerel bir model kurun, sonra sohbete başlayabilirsiniz.",
  ],
  setupGuide: ["Setup guide", "Kurulum rehberi"],
  // tiles
  tileModels: ["Free models ready", "Hazır ücretsiz model"],
  tileModelsHint: ["{n} keys stored", "{n} anahtar kayıtlı"],
  tileModelsHint_one: ["1 key stored", "1 anahtar kayıtlı"],
  tileProviders: ["Providers working", "Çalışan sağlayıcı"],
  tileProvidersHint: ["{n} enabled", "{n} etkin"],
  tileProvidersAttention: ["{n} need attention", "{n} dikkat istiyor"],
  tileProvidersAttention_one: ["1 needs attention", "1 dikkat istiyor"],
  tileRequests: ["Requests today", "Bugünkü istek"],
  tileErrors: ["{n} failed", "{n} başarısız"],
  tileTokens: ["Tokens today", "Bugünkü token"],
  tileTokensHint: ["{in} in · {out} out", "{in} giriş · {out} çıkış"],
  tileRunning: ["Running now", "Şu an çalışan"],
  tileSessions: ["{n} sessions in total", "Toplam {n} oturum"],
  tileSessionOne: ["1 session in total", "Toplam 1 oturum"],
  // quick actions
  quickTitle: ["Quick actions", "Hızlı işlemler"],
  qNewChat: ["New chat", "Yeni sohbet"],
  qCouncil: ["Council", "Konsey"],
  qStudio: ["Studio", "Stüdyo"],
  qAccounts: ["Accounts & models", "Hesaplar ve modeller"],
  qLocal: ["Local models", "Yerel modeller"],
  qTemplates: ["Templates", "Şablonlar"],
  qWorktrees: ["Worktrees", "Çalışma ağaçları"],
  qSystems: ["Systems", "Sistemler"],
  // running
  runningTitle: ["Running now", "Şu an çalışanlar"],
  runningDesc: ["Chats and agents that are answering right now.", "Şu anda yanıt veren sohbetler ve ajanlar."],
  runningEmpty: ["Nothing is running.", "Çalışan bir şey yok."],
  untitled: ["Untitled session", "Adsız oturum"],
  // recent
  recentTitle: ["Recent sessions", "Son oturumlar"],
  recentDesc: ["Pick up where you left off.", "Kaldığınız yerden devam edin."],
  recentEmpty: ["No sessions yet. Start a new chat to see it here.", "Henüz oturum yok. Yeni bir sohbet başlatın, burada görünür."],
  tokensN: ["{n} tokens", "{n} token"],
  tokensN_one: ["1 token", "1 token"],
  runningBadge: ["Running", "Çalışıyor"],
  // providers
  provTitle: ["Providers and keys", "Sağlayıcılar ve anahtarlar"],
  provDesc: ["Health of the providers you turned on or added a key for.", "Açtığınız veya anahtar eklediğiniz sağlayıcıların durumu."],
  provEmpty: ["No provider is turned on yet. Open Accounts & models to add a free one.", "Henüz açık bir sağlayıcı yok. Ücretsiz birini eklemek için Hesaplar ve modeller'i açın."],
  provManage: ["Manage", "Yönet"],
  healthOk: ["Working", "Çalışıyor"],
  healthNoKey: ["No key", "Anahtar yok"],
  healthAuth: ["Key rejected", "Anahtar reddedildi"],
  healthRate: ["Rate limited", "Hız sınırında"],
  healthDown: ["Not reachable", "Ulaşılamıyor"],
  healthNotInstalled: ["Not installed", "Kurulu değil"],
  healthUnknown: ["Not tested yet", "Henüz denenmedi"],
  disabled: ["Off", "Kapalı"],
  keysN: ["{n} keys", "{n} anahtar"],
  keyOne: ["1 key", "1 anahtar"],
  reqToday: ["{n} requests today", "bugün {n} istek"],
  reqToday_one: ["1 request today", "bugün 1 istek"],
  // council + studio
  councilTitle: ["Council", "Konsey"],
  councilDesc: ["Latest council sessions.", "Son konsey oturumları."],
  councilEmpty: ["No council session yet.", "Henüz konsey oturumu yok."],
  roundsN: ["{n} rounds", "{n} tur"],
  roundsN_one: ["1 round", "1 tur"],
  studioTitle: ["Studio", "Stüdyo"],
  studioDesc: ["Latest images, audio and video jobs.", "Son görsel, ses ve video işleri."],
  studioEmpty: ["Nothing generated yet.", "Henüz üretilen bir şey yok."],
  open: ["Open", "Aç"],
  st_completed: ["Completed", "Tamamlandı"],
  st_failed: ["Failed", "Başarısız"],
  st_cancelled: ["Cancelled", "İptal edildi"],
  st_queued: ["Queued", "Sırada"],
  st_running: ["Running", "Çalışıyor"],
  st_succeeded: ["Done", "Bitti"],
  k_image: ["Image", "Görsel"],
  k_video: ["Video", "Video"],
  k_speech: ["Speech", "Konuşma"],
  k_transcription: ["Transcription", "Yazıya dökme"],
  k_music: ["Music", "Müzik"],
  loadFailed: ["Could not load the dashboard: {e}", "Pano yüklenemedi: {e}"],
} as const satisfies Record<string, Entry>;

export type DashKey = keyof typeof S;
export const td = makeTranslator<DashKey>(S);

/** `td` for a counted text: uses the `<key>_one` form when `count` is exactly 1 and that form exists. */
export function tdn(key: DashKey, count: number, params?: Record<string, string | number>): string {
  const one = `${key}_one`;
  return td(count === 1 && Object.hasOwn(S, one) ? (one as DashKey) : key, { n: count, ...params });
}
