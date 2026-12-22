// POLYMIND: Local models page strings (EN + TR). Read through `tl()`, which follows the UI locale reactively and falls back
// to English for locales other than Turkish. The route title/subtitle used by the sidebar live in the regular catalogs
// (tabs.localModels / subtitles.localModels).
import { formatUiError } from "../../lib/format-error.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { serverCodeText } from "../common/server-errors.ts";
import { installReasonKey, localErrorKey } from "./logic.ts";

type Entry = readonly [en: string, tr: string];

const S = {
  unavailable: ["Local models are not available on this gateway.", "Yerel modeller bu ağ geçidinde kullanılamıyor."],
  reconnecting: ["Connecting to Polymind… Local models show again when the connection is back.", "Polymind'e bağlanılıyor… Bağlantı gelince yerel modeller yeniden görünür."],
  loading: ["Detecting your hardware…", "Donanımınız algılanıyor…"],
  retry: ["Retry", "Yeniden dene"],
  refresh: ["Refresh", "Yenile"],
  close: ["Close", "Kapat"],
  intro: [
    "Run models on this computer: nothing leaves it. Polymind checks your hardware and suggests models that fit, then downloads them through Ollama or LM Studio.",
    "Modelleri bu bilgisayarda çalıştırın: hiçbir veri dışarı çıkmaz. Polymind donanımınızı denetler, uygun modelleri önerir ve Ollama veya LM Studio üzerinden indirir.",
  ],
  // hardware
  hwTitle: ["This computer", "Bu bilgisayar"],
  hwDesc: ["Detected locally, nothing is sent anywhere.", "Yerel olarak algılandı, hiçbir yere gönderilmez."],
  hwCpu: ["Processor", "İşlemci"],
  hwCores: ["{p} cores · {l} threads", "{p} çekirdek · {l} iş parçacığı"],
  hwRam: ["Memory", "Bellek"],
  hwRamValue: ["{total} GB, {free} GB free", "{total} GB, {free} GB boş"],
  hwGpu: ["Graphics", "Grafik"],
  hwNoGpu: ["No dedicated GPU found: models run on the CPU.", "Ayrı bir GPU bulunamadı: modeller işlemcide çalışır."],
  hwUnified: ["{gb} GB unified memory", "{gb} GB birleşik bellek"],
  hwVram: ["{gb} GB video memory", "{gb} GB video belleği"],
  hwVramUnknown: ["video memory unknown", "video belleği bilinmiyor"],
  hwDisk: ["Free disk space", "Boş disk alanı"],
  hwDiskValue: ["{free} GB free of {total} GB", "{total} GB içinde {free} GB boş"],
  hwBudget: ["Room for models", "Modellere ayrılabilen yer"],
  budgetGpu: ["{g} GB on the GPU, up to {c} GB more in RAM (slower)", "GPU'da {g} GB, RAM'de {c} GB daha (daha yavaş)"],
  budgetUnified: ["{g} GB shared with the GPU, {c} GB more on the CPU", "GPU ile paylaşılan {g} GB, CPU'da {c} GB daha"],
  budgetCpu: ["{c} GB of RAM, CPU only", "{c} GB RAM, yalnızca CPU"],
  classGpu: ["GPU", "GPU"],
  classUnified: ["Unified memory", "Birleşik bellek"],
  classCpu: ["CPU", "CPU"],
  // runtimes
  rtTitle: ["Runtimes", "Çalışma ortamları"],
  rtDesc: ["Programs that run the models. Polymind never installs anything without your approval.", "Modelleri çalıştıran programlar. Polymind onayınız olmadan hiçbir şey kurmaz."],
  rtRunning: ["Running", "Çalışıyor"],
  rtStopped: ["Installed, not running", "Kurulu, çalışmıyor"],
  rtMissing: ["Not installed", "Kurulu değil"],
  rtVersion: ["version {v}", "sürüm {v}"],
  rtModels: ["{n} models", "{n} model"],
  rtStart: ["Start", "Başlat"],
  rtStarting: ["Starting…", "Başlatılıyor…"],
  rtInstall: ["Install…", "Kur…"],
  rtOfficial: ["Official page", "Resmi sayfa"],
  rtCommand: ["This exact command will run after you approve it:", "Bu komut, siz onayladıktan sonra aynen çalıştırılır:"],
  rtRunCommand: ["Install with approval", "Onayla ve kur"],
  rtManual: ["Install it from the official page, then refresh.", "Resmi sayfadan kurun, sonra yenileyin."],
  rtNoWinget: ["winget is not available here: install it from the official page, then refresh.", "Burada winget yok: resmi sayfadan kurun, sonra yenileyin."],
  rtNoBrew: ["Homebrew is not installed: install it from the official page, then refresh.", "Homebrew kurulu değil: resmi sayfadan kurun, sonra yenileyin."],
  rtLinuxScript: ["On Linux, use the official install script from the official page (it needs sudo), then refresh.", "Linux'ta resmi sayfadaki kurulum betiğini kullanın (sudo gerekir), sonra yenileyin."],
  rtWaiting: [
    "Waiting for your approval: open the notifications (bell) and choose Allow once or Deny.",
    "Onayınız bekleniyor: bildirimleri (zil) açıp Bir kez izin ver veya Reddet'i seçin.",
  ],
  rtApprovalAsked: [
    "Approval requested to install {name} with: {cmd}. Answer it in the notifications (bell).",
    "{name} kurulumu için onay istendi: {cmd}. Bildirimlerden (zil) yanıtlayın.",
  ],
  copy: ["Copy", "Kopyala"],
  copyCommand: ["Copy the command", "Komutu kopyala"],
  copied: ["Command copied.", "Komut kopyalandı."],
  copyFailed: ["Could not copy. Select the command and copy it by hand.", "Kopyalanamadı. Komutu seçip elle kopyalayın."],
  rtLmsHint: ["Open LM Studio once so it installs the `lms` command line tool, then refresh.", "`lms` komut satırı aracının kurulması için LM Studio'yu bir kez açın, sonra yenileyin."],
  ollamaDesc: ["Simple, runs in the background, many models.", "Basit, arka planda çalışır, çok sayıda model."],
  lmstudioDesc: ["Desktop app with its own model browser.", "Kendi model tarayıcısı olan masaüstü uygulaması."],
  // downloads
  dlTitle: ["Downloads", "İndirmeler"],
  dlCancel: ["Cancel", "Vazgeç"],
  dlDismiss: ["Dismiss", "Gizle"],
  dlRunning: ["Downloading…", "İndiriliyor…"],
  hide: ["Hide", "Gizle"],
  show: ["Show", "Göster"],
  dlDone: ["Done", "Tamamlandı"],
  dlCancelled: ["Cancelled", "Vazgeçildi"],
  dlDenied: ["Not approved", "Onaylanmadı"],
  dlFailed: ["Failed", "Başarısız"],
  dlAwaiting: ["Waiting for approval", "Onay bekleniyor"],
  dlInstalling: ["Installing {name}", "{name} kuruluyor"],
  dlInstallOf: ["Install of {name}", "{name} kurulumu"],
  dlPulling: ["Downloading {name}", "{name} indiriliyor"],
  // recommendations
  recTitle: ["Recommended for this computer", "Bu bilgisayar için önerilenler"],
  recDesc: ["Sizes and speeds are estimates for a context of {ctx} tokens. Pick a use case.", "Boyut ve hızlar {ctx} tokenlık bağlam için tahmindir. Bir kullanım seçin."],
  ucChat: ["Chat", "Sohbet"],
  ucCoding: ["Coding", "Kodlama"],
  ucVision: ["Vision", "Görsel"],
  ucEmbedding: ["Embeddings", "Gömme"],
  ucSmall: ["Small & fast", "Küçük ve hızlı"],
  ucUncensored: ["Uncensored", "Sansürsüz"],
  ucTablist: ["Use cases", "Kullanım alanları"],
  tierFast: ["Fast", "Hızlı"],
  tierBalanced: ["Balanced", "Dengeli"],
  tierBest: ["Best quality", "En iyi kalite"],
  tierFastDesc: ["Answers quickly, smaller model.", "Hızlı yanıtlar, daha küçük model."],
  tierBalancedDesc: ["Good quality and still comfortable speed.", "İyi kalite ve rahat hız."],
  tierBestDesc: ["Highest quality that fits, may be slower.", "Sığan en yüksek kalite, daha yavaş olabilir."],
  allModels: ["All models for this use case", "Bu kullanım için tüm modeller"],
  showMore: ["Show more", "Daha fazla göster"],
  noModels: ["No model fits this use case on this computer.", "Bu bilgisayarda bu kullanım için uygun model yok."],
  fitGpu: ["Runs great on GPU", "GPU'da çok iyi çalışır"],
  fitUnified: ["Fits in memory", "Belleğe sığar"],
  fitOffload: ["Fits with CPU offload", "CPU desteğiyle sığar"],
  fitCpu: ["Runs on CPU", "CPU'da çalışır"],
  fitTooBig: ["Too big", "Çok büyük"],
  speedSlow: ["slow", "yavaş"],
  capVision: ["vision", "görsel"],
  capTools: ["tools", "araçlar"],
  capThinking: ["reasoning", "akıl yürütme"],
  capMoe: ["MoE", "MoE"],
  installedBadge: ["Installed", "Kurulu"],
  tpsApprox: ["≈ {n} tok/s", "≈ {n} tok/sn"],
  memNeed: ["needs ≈ {gb} GB at {ctx} context", "{ctx} bağlamda ≈ {gb} GB gerekir"],
  diskShort: ["not enough free disk", "yeterli disk alanı yok"],
  gpuShare: ["{p}% on GPU", "%{p} GPU'da"],
  download: ["Download", "İndir"],
  downloadWith: ["Download with", "İndirme aracı"],
  needRuntime: ["Install Ollama or LM Studio first.", "Önce Ollama veya LM Studio kurun."],
  blockTooBig: ["Too big for this computer's memory.", "Bu bilgisayarın belleği için fazla büyük."],
  blockNoDisk: ["Not enough free disk space.", "Yeterli boş disk alanı yok."],
  blockInstalled: ["Already installed.", "Zaten kurulu."],
  details: ["Details", "Ayrıntılar"],
  quantAlt: ["Other quantizations", "Diğer nicelemeler"],
  license: ["License", "Lisans"],
  lmsSearch: ["LM Studio will search for “{q}”.", "LM Studio “{q}” için arama yapacak."],
  // installed
  instTitle: ["Installed local models", "Kurulu yerel modeller"],
  instDesc: ["Models that are ready to use. They appear in the model picker automatically.", "Kullanıma hazır modeller. Model seçicide kendiliğinden görünür."],
  instNone: ["No local models yet. Download one from the recommendations above.", "Henüz yerel model yok. Yukarıdaki önerilerden birini indirin."],
  instDelete: ["Delete", "Sil"],
  instDeleteConfirm: ["Delete {name} from {runtime}? The files are removed from disk.", "{name}, {runtime} içinden silinsin mi? Dosyalar diskten kaldırılır."],
  instDeleted: ["{name} deleted.", "{name} silindi."],
  instLmsDelete: ["Delete LM Studio models in the LM Studio app (My Models).", "LM Studio modellerini LM Studio uygulamasında (My Models) silin."],
  instTune: ["Larger context", "Daha büyük bağlam"],
  instTuneHint: ["Creates a copy with a {ctx} token context. Ollama's default is only 4K, so long chats are forgotten.", "{ctx} tokenlık bağlamlı bir kopya oluşturur. Ollama'nın varsayılanı yalnızca 4K olduğundan uzun sohbetler unutulur."],
  instTuned: ["Created {name}.", "{name} oluşturuldu."],
  // custom
  customTitle: ["Another local server", "Başka bir yerel sunucu"],
  customDesc: ["Any OpenAI-compatible server on this or another machine (llama.cpp, vLLM, Jan, LocalAI…).", "Bu veya başka bir makinedeki OpenAI uyumlu herhangi bir sunucu (llama.cpp, vLLM, Jan, LocalAI…)."],
  customAdd: ["Add server", "Sunucu ekle"],
  customId: ["Id", "Kimlik"],
  customName: ["Name", "Ad"],
  customUrl: ["Base URL", "Taban adres"],
  customKey: ["API key (optional)", "API anahtarı (isteğe bağlı)"],
  customModels: ["Model ids (one per line, optional)", "Model kimlikleri (her satıra bir, isteğe bağlı)"],
  customReplaceTitle: ["Replace this server?", "Bu sunucu değiştirilsin mi?"],
  customReplaceText: [
    "A server with the id \"{id}\" already exists. Saving replaces its address, name and model list.",
    "\"{id}\" kimlikli bir sunucu zaten var. Kaydetmek adresini, adını ve model listesini değiştirir.",
  ],
  customReplace: ["Replace", "Değiştir"],
  customCancel: ["Cancel", "Vazgeç"],
  customSave: ["Save server", "Sunucuyu kaydet"],
  customSaved: ["Server saved. Find it under Accounts & models.", "Sunucu kaydedildi. Hesaplar ve modeller bölümünde görünür."],
  // advanced
  advTitle: ["Advanced", "Gelişmiş"],
  advUncensored: ["Show uncensored community models", "Sansürsüz topluluk modellerini göster"],
  advUncensoredDesc: [
    "Community builds with the model maker's safety refusals removed. They are never recommended by default and may produce harmful or unreliable output. Do not use them for company work.",
    "Model üreticisinin güvenlik ret davranışının kaldırıldığı topluluk sürümleri. Varsayılan olarak asla önerilmez, zararlı veya güvenilmez çıktı üretebilir. Şirket işlerinde kullanmayın.",
  ],
  uncensoredWarn: [
    "These community models have their safety training removed. Use them only for your own experiments; they are not an approved company tool.",
    "Bu topluluk modellerinin güvenlik eğitimi kaldırılmıştır. Yalnızca kendi denemeleriniz için kullanın; onaylı bir şirket aracı değildir.",
  ],
  // download phases and units
  phManifest: ["Preparing", "Hazırlanıyor"],
  phVerify: ["Verifying", "Doğrulanıyor"],
  phFinalize: ["Finishing", "Tamamlanıyor"],
  unitH: ["h", " sa"],
  unitM: ["m", " dk"],
  unitS: ["s", " sn"],
  perSec: ["{v}/s", "{v}/sn"],
  instDeleteTitle: ["Delete model", "Modeli sil"],
  instDeleteCancel: ["Cancel", "Vazgeç"],
  // gateway errors (the gateway sends English; these keep Turkish users in Turkish)
  errNotConnected: ["Not connected to the gateway. Wait for it to reconnect, then retry.", "Ağ geçidine bağlı değil. Yeniden bağlanmasını bekleyip tekrar deneyin."],
  errCancelled: ["Cancelled.", "Vazgeçildi."],
  errOllamaTimeout: ["Ollama did not answer within {n} s.", "Ollama {n} sn içinde yanıt vermedi."],
  errLmsNoAnswer: ["LM Studio's server did not answer.", "LM Studio sunucusu yanıt vermedi."],
  errNotInstalled: ["{name} is not installed.", "{name} kurulu değil."],
  errAlreadyInstalled: ["{name} is already installed.", "{name} zaten kurulu."],
  errStalled: ["The download stalled (no data for {n} s).", "İndirme takıldı ({n} sn boyunca veri gelmedi)."],
  errLmsCli: ["The `lms` command line tool is not available: open LM Studio once, then retry.", "`lms` komut satırı aracı yok: LM Studio'yu bir kez açın, sonra tekrar deneyin."],
  errEndedEarly: ["The download ended before Ollama reported success.", "İndirme, Ollama başarılı olduğunu bildirmeden bitti."],
  errRemoteOllama: ["Ollama at {host} runs on another machine: start it there.", "{host} adresindeki Ollama başka bir makinede çalışıyor: orada başlatın."],
  errCannotReachAt: ["Cannot reach Ollama at {url}: {detail}", "{url} adresindeki Ollama'ya ulaşılamıyor: {detail}"],
  errCannotReach: ["Cannot reach Ollama: {detail}", "Ollama'ya ulaşılamıyor: {detail}"],
  errServeExited: ["ollama serve exited early ({detail}).", "ollama serve erken kapandı ({detail})."],
  errCannotStart: ["Cannot start {program}: {detail}", "{program} başlatılamadı: {detail}"],
  errLmsStart: ["Starting the LM Studio server failed: {detail}", "LM Studio sunucusu başlatılamadı: {detail}"],
  errModelNotFound: ["Model not found: {model}", "Model bulunamadı: {model}"],
  errLmsGetExit: ["lms get stopped with exit code {code}.", "lms get {code} çıkış koduyla durdu."],
  errInstallerExit: ["The installer stopped with exit code {code}.", "Kurulum programı {code} çıkış koduyla durdu."],
  errAlreadyDownloading: ["{model} is already downloading.", "{model} zaten indiriliyor."],
  errInstallBusy: ["An install is already in progress.", "Zaten süren bir kurulum var."],
  errLmsDeleteInApp: ["Delete LM Studio models in the LM Studio app (My Models).", "LM Studio modellerini LM Studio uygulamasında (My Models) silin."],
  errInvalidModel: ["Invalid model name (example: qwen3:8b).", "Geçersiz model adı (örnek: qwen3:8b)."],
  errNumCtx: ["The context must be between {min} and {max} tokens.", "Bağlam {min} ile {max} token arasında olmalı."],
  errOllamaAnswered: ["Ollama answered {detail}", "Ollama şu yanıtı verdi: {detail}"],
  errApprovalExpired: ["Nobody answered the approval request in time, so nothing was installed.", "Onay isteği zamanında yanıtlanmadı; hiçbir şey kurulmadı."],
  errBuiltinId: ["\"{id}\" is the id of a built-in provider. Pick another id.", "\"{id}\" yerleşik bir sağlayıcının kimliği. Başka bir kimlik seçin."],
  errBadId: ["The id may only use letters, digits, '-', '_' and '.'.", "Kimlik yalnızca harf, rakam, '-', '_' ve '.' içerebilir."],
  errBadUrl: ["The base URL must start with http:// or https://.", "Taban adres http:// veya https:// ile başlamalı."],
  errBadKey: ["That does not look like an API key: it may not contain spaces or line breaks.", "Bu bir API anahtarına benzemiyor: boşluk veya satır sonu içeremez."],
  // errors
  actionFailed: ["Something went wrong: {e}", "Bir sorun oluştu: {e}"],
} as const satisfies Record<string, Entry>;

export type LocalStringKey = keyof typeof S;

// Catalog notes and licences come from pm-local in English; their Turkish forms (unknown text stays as it is).
const CATALOG_TR: Record<string, string> = {
  "mixture of experts: big-model quality at small-model speed": "uzmanlar karışımı: küçük model hızında büyük model kalitesi",
  "mixture of experts: fast for its size": "uzmanlar karışımı: boyutuna göre hızlı",
  "workstation class": "iş istasyonu sınıfı",
  "agentic coding model: tool calling, long context": "ajan tipi kodlama modeli: araç çağırma, uzun bağlam",
  "good at OCR / documents": "metin tanıma (OCR) ve belgelerde iyi",
  "tiny, English": "çok küçük, İngilizce",
  "default choice for RAG, English": "RAG için varsayılan seçim, İngilizce",
  "multilingual (good for Turkish), long inputs": "çok dilli (Türkçe için iyi), uzun girdiler",
  "multilingual, 100+ languages": "çok dilli, 100'den fazla dil",
  "multilingual, best retrieval quality here": "çok dilli, buradaki en iyi arama kalitesi",
  "community model without safety refusals": "güvenlik retleri kaldırılmış topluluk modeli",
  "see model page": "model sayfasına bakın",
  "community / see model page": "topluluk / model sayfasına bakın",
};

/** A catalog note or licence in the UI language. */
export function catalogText(text: string): string {
  return getLocale() === "tr" ? (CATALOG_TR[text] ?? text) : text;
}

export function tl(key: LocalStringKey, params?: Record<string, string | number>): string {
  const entry: Entry = S[key];
  const text = getLocale() === "tr" ? entry[1] : entry[0];
  return params ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? `{${k}}`)) : text;
}

/** A gateway / pm-local message in the UI language when it is a known one; anything else is shown as it came. */
/** Text for a failed call: a shared detail code (provider_exists, key_exists, key_too_long, key_invisible_chars...)
 * first, then the known English texts of pm-local and the gateway. */
export function localErrorOf(e: unknown): string {
  return serverCodeText(e) ?? localError(formatUiError(e));
}

export function localError(message: string): string {
  const hit = localErrorKey(message);
  if (hit) {
    return tl(hit.key, hit.params);
  }
  const reason = message.trim() ? installReasonKey(message) : null;
  return reason ? tl(reason) : message;
}
