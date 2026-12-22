// POLYMIND: Automations strings that have no upstream counterpart (project folder, permissions, schedule preview and
// the Workboard page). EN + TR, read through `ta()`, which follows the UI locale like the council strings do.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Entry = readonly [en: string, tr: string];

const S = {
  // editor: project folder and permissions
  projectFolder: ["Project folder", "Proje klasörü"],
  projectFolderHelp: [
    "The folder the agent works in. Without one it has no files to read.",
    "Ajanın çalıştığı klasör. Klasör seçilmezse okuyacağı dosya olmaz.",
  ],
  projectFolderPlaceholder: ["Absolute path, e.g. /Users/you/Projects/app", "Tam yol, ör. /Users/siz/Projeler/uygulama"],
  chooseFolder: ["Choose…", "Seç…"],
  permissionsTitle: ["What it may do", "Neler yapabilir"],
  permissionsHelp: [
    "Unattended runs can only read the project folder. Allow more only for tasks you trust.",
    "Gözetimsiz çalışmalar yalnızca proje klasörünü okuyabilir. Fazlasına yalnızca güvendiğiniz görevlerde izin verin.",
  ],
  permEdit: ["Edit files in the project", "Projedeki dosyaları düzenle"],
  permEditHelp: ["Create and change files inside the project folder.", "Proje klasörü içinde dosya oluşturur ve değiştirir."],
  permExec: ["Run safe commands", "Güvenli komutları çalıştır"],
  permExecHelp: ["Read-only commands such as listing files or git status.", "Dosya listeleme veya git durumu gibi salt okunur komutlar."],
  permNetwork: ["Use the network", "Ağı kullan"],
  permNetworkHelp: ["Fetch web pages and call web APIs.", "Web sayfalarını ve web arayüzlerini çağırır."],
  readOnlyNote: ["Read-only: it can read the project folder only.", "Salt okunur: yalnızca proje klasörünü okuyabilir."],
  // editor: schedule preview
  nextRuns: ["Next runs", "Sonraki çalışmalar"],
  previewLoading: ["Checking the schedule…", "Zamanlama denetleniyor…"],
  previewNone: ["No upcoming runs.", "Yaklaşan çalışma yok."],
  previewPast: ["This time has passed: the run starts as soon as you save.", "Bu zaman geçti: kaydedince hemen çalışır."],
  previewInvalid: ["This schedule is not valid: {e}", "Bu zamanlama geçerli değil: {e}"],
  previewLocalTime: ["Times are in your computer's time zone (UTC{offset}).", "Saatler bilgisayarınızın saat dilimindedir (UTC{offset})."],
  previewHostClock: [
    "The schedule follows the clock of the computer running Polymind (UTC{offset}).",
    "Zamanlama, Polymind'i çalıştıran bilgisayarın saatine göre işler (UTC{offset}).",
  ],
  // workboard
  boardTitle: ["Workboard", "İş Panosu"],
  boardIntro: [
    "Scheduled agent work at a glance. Cards come from your automations and their runs.",
    "Zamanlanmış ajan işleri tek bakışta. Kartlar otomasyonlarınızdan ve çalışmalarından gelir.",
  ],
  colScheduled: ["Scheduled", "Zamanlanmış"],
  colRunning: ["Running", "Çalışıyor"],
  colDone: ["Done", "Bitti"],
  colFailed: ["Failed", "Başarısız"],
  emptyScheduled: ["Nothing scheduled. Create an automation to see it here.", "Zamanlanmış iş yok. Burada görmek için bir otomasyon oluşturun."],
  emptyRunning: ["Nothing is running right now.", "Şu anda çalışan bir şey yok."],
  emptyDone: ["No finished runs yet.", "Henüz biten çalışma yok."],
  emptyFailed: ["No failed runs.", "Başarısız çalışma yok."],
  newAutomation: ["New automation", "Yeni otomasyon"],
  allAutomations: ["Automations", "Otomasyonlar"],
  refresh: ["Refresh", "Yenile"],
  dismiss: ["Dismiss", "Kapat"],
  runNow: ["Run now", "Şimdi çalıştır"],
  retry: ["Run again", "Yeniden çalıştır"],
  openSession: ["Open chat", "Sohbeti aç"],
  edit: ["Edit", "Düzenle"],
  paused: ["Paused", "Duraklatıldı"],
  nextRun: ["Next run {when}", "Sonraki çalışma {when}"],
  noNextRun: ["No next run", "Sonraki çalışma yok"],
  startedAgo: ["Started {when}", "Başlangıç: {when}"],
  finishedAt: ["{when}", "{when}"],
  duration: ["{n} s", "{n} sn"],
  durationMin: ["{n} min", "{n} dk"],
  durationHours: ["{n} h", "{n} sa"],
  durationHoursMin: ["{h} h {m} min", "{h} sa {m} dk"],
  tokens: ["{n} tokens", "{n} token"],
  manualRun: ["manual", "elle"],
  scheduleRun: ["scheduled", "zamanlanmış"],
  webhookRun: ["webhook", "web kancası"],
  loading: ["Loading…", "Yükleniyor…"],
  unavailable: ["Automations are not available in this build.", "Otomasyonlar bu sürümde kullanılamıyor."],
  loadFailed: ["The board could not be loaded.", "Pano yüklenemedi."],
  actionFailed: ["That did not work", "Bu işlem olmadı"],
  pausedRefusal: ["This automation is paused. Turn it on to run it.", "Bu otomasyon duraklatıldı. Çalıştırmak için açın."],
  alreadyRunning: ["This automation is already running.", "Bu otomasyon zaten çalışıyor."],
  emptyPrompt: ["This automation has no prompt to run. Edit it and add one.", "Bu otomasyonun çalıştıracağı bir istem yok. Düzenleyip bir istem ekleyin."],
  notConnected: ["Not connected to Polymind.", "Polymind'e bağlı değil."],
  everySeconds: ["Every {n} s", "Her {n} sn"],
  everyMinutes: ["Every {n} min", "Her {n} dk"],
  everyHours: ["Every {n} h", "Her {n} sa"],
  once: ["Once", "Bir kez"],
  cron: ["Cron", "Cron"],
  total: ["{n} total", "toplam {n}"],
  runStarted: ["Run started. It shows up in the history.", "Çalıştırma başladı. Geçmişte görünecek."],
  outsideActiveHours: [
    "Not started: this automation only runs during its active hours ({hours}). Change the hours or try again then.",
    "Başlatılmadı: bu otomasyon yalnızca etkin saatlerinde ({hours}) çalışır. Saatleri değiştirin ya da o saatlerde yeniden deneyin.",
  ],
  outsideActiveHoursPlain: [
    "Not started: this automation only runs during its active hours. Change the hours or try again then.",
    "Başlatılmadı: bu otomasyon yalnızca etkin saatlerinde çalışır. Saatleri değiştirin ya da o saatlerde yeniden deneyin.",
  ],
  activeHoursBadge: ["Runs {start}–{end}", "{start}–{end} arası çalışır"],
  stopped: ["Stopped", "Durduruldu"],
  ranOnce: ["Ran once · {when}", "Bir kez çalıştı · {when}"],
  everyDay: ["Every day", "Her gün"],
  weekdays: ["Weekdays", "Hafta içi"],
  weekends: ["Weekends", "Hafta sonu"],
  cronAt: ["{days} at {time}", "{days}, {time}"],
  cronHourly: ["{days}, every hour", "{days}, saat başı"],
  cronHourlyBetween: ["{days}, every hour {from}–{until}", "{days}, {from}–{until} arası saat başı"],
  cronMonthly: ["Day {day} of each month at {time}", "Her ayın {day}. günü, {time}"],
  deliveryFailed: ["Not delivered", "Teslim edilemedi"],
  moreHidden: ["{n} older runs are not shown here. See them in the run history.", "{n} eski çalışma burada gösterilmiyor. Çalışma geçmişinde görebilirsiniz."],
  deliveryFailedText: [
    "The run finished, but its answer could not be delivered.",
    "Çalışma bitti ama yanıtı teslim edilemedi.",
  ],
  runNowPausedTitle: [
    "Paused: this runs it once now. The schedule stays paused.",
    "Duraklatıldı: şimdi bir kez çalışır. Zamanlama duraklatılmış kalır.",
  ],
  runStartedPaused: [
    "Run started once. The automation stays paused; turn it on to run on its schedule.",
    "Bir kez çalıştırıldı. Otomasyon duraklatılmış kalır; zamanlamasına göre çalışması için açın.",
  ],
  // editor: the time between runs
  everyWholeMinutes: [
    "Automations run on whole minutes. Enter a time such as 2 minutes or 1.5 hours.",
    "Otomasyonlar tam dakikalarda çalışır. 2 dakika ya da 1,5 saat gibi bir süre girin.",
  ],
  everyAtLeastMinute: ["The time between runs must be at least 1 minute.", "Çalıştırmalar arasındaki süre en az 1 dakika olmalı."],
  // accessible names of the card buttons: they say which automation they act on
  runNowFor: ["Run {name} now", "{name} otomasyonunu şimdi çalıştır"],
  retryFor: ["Run {name} again", "{name} otomasyonunu yeniden çalıştır"],
  openSessionFor: ["Open the chat of {name}", "{name} sohbetini aç"],
  editFor: ["Edit {name}", "{name} otomasyonunu düzenle"],
  // Settings > Automation: the hub that links the automation features
  hubIntro: [
    "Everything that runs without you typing a message: scheduled jobs, webhooks and the agent runs they start.",
    "Siz mesaj yazmadan çalışan her şey: zamanlanmış işler, webhook'lar ve bunların başlattığı ajan çalıştırmaları.",
  ],
  hubCron: ["Scheduled automations", "Zamanlanmış otomasyonlar"],
  hubCronDesc: [
    "Cron jobs: run an agent prompt on a schedule (cron expression, every N minutes or once) and deliver the answer to a chat, a channel or a webhook.",
    "Cron işleri: bir ajan istemini zamanlamayla çalıştırır (cron ifadesi, her N dakikada bir ya da bir kez) ve yanıtı bir sohbete, bir kanala ya da bir webhook'a teslim eder.",
  ],
  hubCronNone: ["No automations yet.", "Henüz otomasyon yok."],
  hubCronCount: ["{n} automations", "{n} otomasyon"],
  hubCronOne: ["1 automation", "1 otomasyon"],
  hubCronNext: ["next run {when}", "sonraki çalışma {when}"],
  hubOpenCron: ["Open Automations", "Otomasyonları aç"],
  hubWorkboard: ["Workboard", "İş Panosu"],
  hubWorkboardDesc: [
    "The same automations as a board: scheduled, running, done and failed runs.",
    "Aynı otomasyonlar pano olarak: zamanlanmış, çalışan, biten ve başarısız çalıştırmalar.",
  ],
  hubOpenWorkboard: ["Open Workboard", "İş Panosunu aç"],
  hubWebhooks: ["Webhooks", "Webhook'lar"],
  hubWebhooksDesc: [
    "A webhook channel lets any service that can call a URL talk to an agent; automations can also deliver their answers to it. Set them up under Channels.",
    "Webhook kanalı, bir adresi çağırabilen her servisin bir ajanla konuşmasını sağlar; otomasyonlar yanıtlarını oraya da teslim edebilir. Kanallar bölümünden kurulur.",
  ],
  hubOpenChannels: ["Open Channels", "Kanalları aç"],
  hubBackground: ["Background runs", "Arka plan çalıştırmaları"],
  hubBackgroundDesc: [
    "Agent runs working with no window open (automations, channel replies, webhooks, the local API). See them and stop them.",
    "Pencere açık olmadan çalışan ajan çalıştırmaları (otomasyonlar, kanal yanıtları, webhook'lar, yerel API). Onları görün ve durdurun.",
  ],
  hubOpenBackground: ["Open Background runs", "Arka plan çalıştırmalarını aç"],
} as const satisfies Record<string, Entry>;

export type AutomationStringKey = keyof typeof S;

export function ta(key: AutomationStringKey, params?: Record<string, string | number>): string {
  const entry: Entry = S[key];
  const text = getLocale() === "tr" ? entry[1] : entry[0];
  return params ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? `{${k}}`)) : text;
}

const HEARTBEAT_EN = /^Proactive check\b[^.]*\.\s*Look at the current workspace/;
const HEARTBEAT_TR =
  "Proaktif kontrol. Çalışma alanına, açık yapılacaklara ve son hareketlere bak. Kullanıcının ilgisini gerektiren bir şey varsa (başarısız bir derleme, gecikmiş bir yapılacak, yanıtsız bir soru) kısa ve uygulanabilir bir not yaz. Dikkat gerektiren bir şey yoksa yalnızca NO_REPLY yaz.";

/** Text of the built-in "Proactive check" automation, shown without its `{{now}}` template and in the UI language. */
export function seededCardText(text: string, field: "title" | "prompt"): string {
  const tr = getLocale() === "tr";
  if (field === "title") {
    return tr && text === "Proactive check" ? "Proaktif kontrol" : text;
  }
  if (HEARTBEAT_EN.test(text)) {
    return tr ? HEARTBEAT_TR : text.replace(/\s*\(\{\{now\}\}\)/, "");
  }
  return text.replace(/\s*\(?\{\{now\}\}\)?/g, "");
}
