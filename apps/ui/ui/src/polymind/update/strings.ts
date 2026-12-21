// POLYMIND: update strings (EN + TR). `tu(key, params)` follows the UI locale reactively.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Entry = readonly [en: string, tr: string];

const S = {
  // popup
  availableTitle: ["Polymind {version} is available", "Polymind {version} sürümü hazır"],
  availableSub: ["You have {current}. Updating takes a minute and keeps your chats and settings.", "Şu an {current} sürümündesiniz. Güncelleme bir dakika sürer, sohbetleriniz ve ayarlarınız korunur."],
  updateNow: ["Update now", "Şimdi güncelle"],
  later: ["Later", "Sonra"],
  skip: ["Skip this version", "Bu sürümü atla"],
  close: ["Close", "Kapat"],
  downloadingTitle: ["Downloading Polymind {version}", "Polymind {version} indiriliyor"],
  downloadingHint: ["You can keep working. The app only restarts when you say so.", "Çalışmaya devam edebilirsiniz. Uygulama yalnızca siz onaylayınca yeniden başlar."],
  readyTitle: ["Polymind {version} is installed", "Polymind {version} kuruldu"],
  readyHint: ["Restart to start using it.", "Kullanmaya başlamak için yeniden başlatın."],
  restart: ["Restart now", "Şimdi yeniden başlat"],
  restarting: ["Restarting Polymind…", "Polymind yeniden başlatılıyor…"],
  failedTitle: ["The update did not go through", "Güncelleme tamamlanamadı"],
  retry: ["Try again", "Yeniden dene"],
  progressLabel: ["Download progress", "İndirme ilerlemesi"],
  // running tasks dialog
  warnTitle: ["Updating will stop {count} running tasks", "Güncelleme çalışan {count} görevi durduracak"],
  warnTitleOne: ["Updating will stop 1 running task", "Güncelleme çalışan 1 görevi durduracak"],
  warnBody: ["Polymind has to restart to finish the update. These are still running:", "Güncellemeyi bitirmek için Polymind yeniden başlamalı. Şunlar hâlâ çalışıyor:"],
  warnDrafts: ["Messages you have started typing are kept.", "Yazmaya başladığınız mesajlar korunur."],
  cancel: ["Cancel", "Vazgeç"],
  updateAnyway: ["Update anyway", "Yine de güncelle"],
  kindChat: ["{n} chat run", "{n} sohbet çalışması"],
  kindChatMany: ["{n} chat runs", "{n} sohbet çalışması"],
  kindCouncil: ["{n} council run", "{n} konsey çalışması"],
  kindCouncilMany: ["{n} council runs", "{n} konsey çalışması"],
  kindRecording: ["{n} recording or transcription", "{n} kayıt veya çözümleme"],
  kindRecordingMany: ["{n} recordings or transcriptions", "{n} kayıt veya çözümleme"],
  kindAutomation: ["{n} automation", "{n} otomasyon"],
  kindAutomationMany: ["{n} automations", "{n} otomasyon"],
  // after the restart
  updatedTitle: ["Updated to {version}", "{version} sürümüne güncellendi"],
  updatedHint: ["What is new in this version:", "Bu sürümdeki yenilikler:"],
  ok: ["Got it", "Anladım"],
  // card
  cardTitle: ["Updates", "Güncellemeler"],
  currentVersion: ["Current version", "Geçerli sürüm"],
  lastChecked: ["Last checked", "Son denetim"],
  neverChecked: ["Not checked yet", "Henüz denetlenmedi"],
  checkNow: ["Check now", "Şimdi denetle"],
  checking: ["Checking…", "Denetleniyor…"],
  upToDate: ["You are on the latest version.", "En son sürümdesiniz."],
  availableLine: ["Version {version} is available.", "{version} sürümü hazır."],
  notes: ["What is new", "Yenilikler"],
  installRestart: ["Install and restart", "Kur ve yeniden başlat"],
  installing: ["Downloading…", "İndiriliyor…"],
  snoozedNote: ["Reminder hidden until {when}.", "Hatırlatma {when} tarihine kadar gizli."],
  skippedNote: ["You skipped this version.", "Bu sürümü atladınız."],
  stopSkipping: ["Stop skipping", "Atlamayı bırak"],
  autoLabel: ["Check for updates automatically", "Güncellemeleri otomatik denetle"],
  autoHint: ["Looks for a new version a few seconds after start and then every 6 hours. It never installs anything by itself.", "Açılıştan birkaç saniye sonra ve sonra her 6 saatte bir yeni sürüm arar. Hiçbir şeyi kendiliğinden kurmaz."],
  // plain-words failures
  errNetwork: ["Polymind could not reach the update server. Check your internet connection and try again.", "Polymind güncelleme sunucusuna ulaşamadı. İnternet bağlantınızı denetleyip yeniden deneyin."],
  errSignature: ["The downloaded update did not pass its security check, so it was not installed. Try again in a little while.", "İndirilen güncelleme güvenlik denetimini geçemedi, bu yüzden kurulmadı. Biraz sonra yeniden deneyin."],
  errNoRelease: ["No update information has been published yet, so there is nothing to install.", "Henüz yayımlanmış güncelleme bilgisi yok, kurulacak bir şey yok."],
  errPermission: ["Polymind is not allowed to replace its own files. Move the app to the Applications folder, or install the new version by hand.", "Polymind kendi dosyalarını değiştiremiyor. Uygulamayı Uygulamalar klasörüne taşıyın ya da yeni sürümü elle kurun."],
  errDisk: ["There is not enough free disk space to install the update. Free some space and try again.", "Güncellemeyi kurmak için yeterli boş disk alanı yok. Yer açıp yeniden deneyin."],
  errOther: ["Something went wrong while updating. Try again; if it keeps happening, install the new version by hand.", "Güncellenirken bir şeyler ters gitti. Yeniden deneyin; sürerse yeni sürümü elle kurun."],
  details: ["Details: {detail}", "Ayrıntı: {detail}"],
  settingsDot: ["Update available", "Güncelleme var"],
} as const satisfies Record<string, Entry>;

export type UpdateKey = keyof typeof S;

export function tu(key: UpdateKey, params?: Record<string, string | number>): string {
  const text = getLocale().toLowerCase().startsWith("tr") ? S[key][1] : S[key][0];
  return params ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? "")) : text;
}

export function errorWords(code: string | undefined): string {
  switch (code) {
    case "network": return tu("errNetwork");
    case "signature": return tu("errSignature");
    case "no_release": return tu("errNoRelease");
    case "permission": return tu("errPermission");
    case "disk": return tu("errDisk");
    default: return tu("errOther");
  }
}

export function kindLabel(key: "chat" | "council" | "recording" | "automation", n: number): string {
  const base = { chat: "kindChat", council: "kindCouncil", recording: "kindRecording", automation: "kindAutomation" }[key];
  return tu((n === 1 ? base : `${base}Many`) as UpdateKey, { n });
}

export function whenText(ms: number): string {
  const tr = getLocale().toLowerCase().startsWith("tr");
  return new Date(ms).toLocaleString(tr ? "tr-TR" : "en-GB", { dateStyle: "medium", timeStyle: "short" });
}
