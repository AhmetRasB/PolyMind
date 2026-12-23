// POLYMIND: the Meetings, recording and calendar server methods answer in English (errors, permission hints, the
// reason meeting-app audio is unavailable, detection reasons, saved failure texts). This maps the texts those
// servers write to Turkish when the UI is Turkish. Unknown texts (a provider's own error, an OS error) stay as they
// are: they carry details nobody can translate safely.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Rule = readonly [RegExp, string | ((m: RegExpExecArray) => string)];

// Permission hints of pm-audio-capture (permission.rs); also embedded in capture start errors.
const HINTS: ReadonlyArray<readonly [string, string]> = [
  [
    'Open System Settings > Privacy & Security > Screen & System Audio Recording, turn on Polymind under "System Audio Recording Only", then press Check again (restart Polymind if macOS asks).',
    "Sistem Ayarları > Gizlilik ve Güvenlik > Ekran ve Sistem Sesi Kaydı'nı aç, \"Yalnızca Sistem Sesi Kaydı\" altında Polymind'i aç, sonra Yeniden denetle'ye bas (macOS isterse Polymind'i yeniden başlat).",
  ],
  [
    "Open System Settings > Privacy & Security > Microphone, turn on Polymind, then press Check again.",
    "Sistem Ayarları > Gizlilik ve Güvenlik > Mikrofon'u aç, Polymind'i aç, sonra Yeniden denetle'ye bas.",
  ],
  [
    "macOS will ask for the microphone the first time you record. Press Allow when it does.",
    "macOS ilk kayıtta mikrofon için izin ister. Sorduğunda İzin Ver'e bas.",
  ],
  [
    "macOS asks for System Audio Recording the first time meeting audio is captured. If you pressed Don't Allow, open System Settings > Privacy & Security > Screen & System Audio Recording and turn Polymind on.",
    "macOS, toplantı sesi ilk kez kaydedilirken Sistem Sesi Kaydı için izin ister. İzin Verme'ye bastıysan Sistem Ayarları > Gizlilik ve Güvenlik > Ekran ve Sistem Sesi Kaydı'nı aç ve Polymind'i aç.",
  ],
  [
    "If no sound is recorded, open Settings > Privacy & security > Microphone and allow desktop apps to use the microphone.",
    "Ses kaydedilmiyorsa Ayarlar > Gizlilik ve güvenlik > Mikrofon'u aç ve masaüstü uygulamalarının mikrofonu kullanmasına izin ver.",
  ],
];

const EXACT: Record<string, string> = {
  // meetings
  "meeting not found": "Toplantı bulunamadı.",
  "the model took too long to answer": "Model çok geç yanıt verdi.",
  "this meeting has no transcript to summarize yet": "Bu toplantının özetlenecek bir dökümü henüz yok.",
  "the transcript is too long to summarize in one go (split the meeting)": "Döküm tek seferde özetlenemeyecek kadar uzun (toplantıyı böl).",
  "the media studio is not set up in this build, so audio cannot be transcribed here (you can still paste a transcript)":
    "Bu sürümde medya stüdyosu kurulu değil, bu yüzden ses burada yazıya dökülemez (dökümü yine de yapıştırabilirsin).",
  "this meeting is already being transcribed": "Bu toplantı zaten yazıya dökülüyor.",
  "this meeting is being recorded; stop the recording first": "Bu toplantı kaydediliyor; önce kaydı durdur.",
  "choose a transcription model": "Bir yazıya dökme modeli seç.",
  "the file is too large (64 MB limit); pick it by path instead": "Dosya çok büyük (sınır 64 MB).",
  "the file data is not valid base64": "Dosya verisi okunamadı (geçerli base64 değil).",
  "give a file (audioBase64 + fileName) or a path": "Bir ses dosyası seç.",
  "that project does not exist": "Bu proje yok.",
  "the transcript is too long": "Döküm çok uzun.",
  "the title is too long (200 characters)": "Başlık çok uzun (en fazla 200 karakter).",
  "the title cannot be empty": "Başlık boş olamaz.",
  "this meeting is being recorded; stop the recording before deleting it": "Bu toplantı kaydediliyor; silmeden önce kaydı durdur.",
  "this meeting has no action items yet": "Bu toplantının henüz yapılacağı yok.",
  "there are no open action items to send": "Gönderilecek açık yapılacak yok.",
  "unknown transcript selector": "Bilinmeyen döküm seçimi.",
  "the export is larger than 4 MiB": "Dışa aktarılan dosya 4 MiB'tan büyük.",
  "no transcription job is attached to this meeting": "Bu toplantıya bağlı bir yazıya dökme işi yok.",
  "the transcription job was lost (the app was restarted); add the file again": "Yazıya dökme işi kayboldu (uygulama yeniden başladı); dosyayı yeniden ekle.",
  "transcription was cancelled": "Yazıya dökme iptal edildi.",
  "the transcription returned no text": "Yazıya dökme hiç metin döndürmedi.",
  "the recording was interrupted (the app closed); the audio up to the last few seconds was saved, add it for transcription":
    "Kayıt yarıda kesildi (uygulama kapandı); son birkaç saniyeye kadarki ses kaydedildi, yazıya dökmek için ekle.",
  "the recording was interrupted (the app closed); the audio up to the last few seconds was saved and can be transcribed":
    "Kayıt yarıda kesildi (uygulama kapandı); son birkaç saniyeye kadarki ses kaydedildi ve yazıya dökülebilir.",
  "the recording was interrupted before any audio was saved": "Kayıt, hiç ses kaydedilmeden yarıda kesildi.",
  "no model is ready for an automatic summary (models of signed-in apps are only used when you pick one); add a key in Accounts & models or choose a model":
    "Otomatik özet için hazır bir model yok (oturum açılmış uygulamaların modelleri yalnızca sen seçersen kullanılır); Hesaplar ve modeller'de bir anahtar ekle ya da bir model seç.",
  "the action item is empty": "Yapılacak boş.",
  "this action item is already on the list": "Bu yapılacak zaten listede.",
  "this action item was removed meanwhile": "Bu yapılacak bu arada silindi.",
  "this meeting has too many action items (100)": "Bu toplantının çok fazla yapılacağı var (en fazla 100).",
  "this meeting has no saved audio to transcribe": "Bu toplantının yazıya dökülecek kayıtlı sesi yok.",
  "this file is not audio or video": "Bu dosya ses ya da video değil.",
  "no speech was heard": "Hiç konuşma duyulmadı.",
  // pm-media check_input_file: a silent WAV is refused before anything is uploaded
  "no speech was found: the recording is silent": "Konuşma bulunamadı: kayıt sessiz.",
  "this file cannot be used: pick an audio or video file from your own folders": "Bu dosya kullanılamaz: kendi klasörlerinden bir ses ya da video dosyası seç.",
  // connection to the app (the gateway client's own texts)
  "gateway not connected": "Polymind'e bağlı değil.",
  // recording
  "choose at least one audio source (microphone or meeting app audio)": "Kaydetmek için en az bir kaynak seç: mikrofonun veya toplantı uygulamasının sesi.",
  "source must be mic or system": "Kaynak mikrofon ya da toplantı sesi olmalı.",
  "target must be mic, system or automation": "Hedef mikrofon, toplantı sesi ya da otomasyon olmalı.",
  "target must be mic or system": "Hedef mikrofon ya da toplantı sesi olmalı.",
  "confirm the recording notice first: tell the participants you are recording and check the law where you and they are":
    "Önce kayıt bildirimini onayla: katılımcılara kayıt yaptığını söyle ve sen ile onların bulunduğu yerdeki yasaları denetle.",
  "a recording is already running (or still being finished)": "Zaten bir kayıt sürüyor (ya da hâlâ tamamlanıyor).",
  "a recording is already being started": "Bir kayıt zaten başlatılıyor.",
  "this meeting is being transcribed from a file; wait for it to finish": "Bu toplantı bir dosyadan yazıya dökülüyor; bitmesini bekle.",
  "nothing is being recorded": "Şu an kayıt yapılmıyor.",
  "the recording is already finishing": "Kayıt zaten tamamlanıyor.",
  "simulated detection is only available in demo mode": "Benzetimli algılama yalnızca demo modunda var.",
  "no microphone was found on this computer": "Bu bilgisayarda mikrofon bulunamadı.",
  "the audio device did not answer within 15 seconds": "Ses cihazı 15 saniye içinde yanıt vermedi.",
  "parec gave no output": "parec hiç ses vermedi.",
  // meeting-app audio unavailable (devices.system.reason)
  "capturing the audio of other apps needs the `parec` tool (package pulseaudio-utils or pipewire-pulse) which was not found":
    "Diğer uygulamaların sesini kaydetmek için `parec` aracı gerekir (pulseaudio-utils veya pipewire-pulse paketi); bulunamadı.",
  "capturing the audio of other apps is not implemented for this operating system": "Bu işletim sisteminde diğer uygulamaların sesi kaydedilemiyor.",
  // detection
  "a Meet call tab is open": "Bir Meet görüşme sekmesi açık",
  "a Teams meeting tab is open and the microphone is in use": "Bir Teams toplantı sekmesi açık ve mikrofon kullanımda",
  "demo: simulated meeting": "demo: benzetimli toplantı",
  "reading browser tabs is only available on macOS": "Tarayıcı sekmelerini okumak yalnızca macOS'ta mümkün.",
  // calendar
  "paste the calendar link first": "Önce takvim bağlantısını yapıştır.",
  "the link is too long": "Bağlantı çok uzun.",
  "this is not a valid web address": "Bu geçerli bir web adresi değil.",
  "only http and https links are supported": "Yalnızca http ve https bağlantıları destekleniyor.",
  "the link has no host name": "Bağlantıda sunucu adı yok.",
  "this address is not allowed (link-local, unspecified or multicast)": "Bu adrese izin verilmiyor (link-local, belirsiz veya çok noktaya yayın).",
  "the link redirects to a private network address, which is refused": "Bağlantı özel ağdaki bir adrese yönlendiriyor; reddedildi.",
  "the host name could not be found": "Sunucu adı bulunamadı.",
  "this host name points to an address that is not allowed": "Bu sunucu adı izin verilmeyen bir adresi gösteriyor.",
  "this host name points to a private network address; type the numeric address if it is your own server":
    "Bu sunucu adı özel ağdaki bir adresi gösteriyor; kendi sunucunsa sayısal adresi yaz.",
  "the link redirects to an unsupported address": "Bağlantı desteklenmeyen bir adrese yönlendiriyor.",
  "the calendar is larger than 5 MB": "Takvim 5 MB'tan büyük.",
  "too many redirects": "Çok fazla yönlendirme var.",
  "the server did not answer in time": "Sunucu zamanında yanıt vermedi.",
  "could not connect to the server": "Sunucuya bağlanılamadı.",
  "the download failed": "İndirme başarısız.",
  'the link did not return a calendar (.ics); for Google use "Secret address in iCal format"':
    "Bağlantı bir takvim (.ics) döndürmedi; Google için \"iCal biçimindeki gizli adres\"i kullan.",
  "the keychain refused to store the link": "Anahtar zinciri bağlantıyı saklamayı reddetti.",
  "calendar not found": "Takvim bulunamadı.",
  "the file is larger than 5 MB": "Dosya 5 MB'tan büyük.",
  "this file is not a calendar (.ics)": "Bu dosya bir takvim (.ics) değil.",
  "this calendar has no events from the last 30 days or the next 6 months": "Bu takvimde son 30 günden ya da önümüzdeki 6 aydan hiç etkinlik yok.",
  "already refreshing": "Takvim zaten yenileniyor.",
  "unknown calendar source": "Bilinmeyen takvim kaynağı.",
  "the link is missing from the keychain; add the calendar again": "Bağlantı anahtar zincirinde yok; takvimi yeniden ekle.",
  "enter a valid e-mail address": "Geçerli bir e-posta adresi gir.",
  "meetings are not available": "Toplantılar kullanılamıyor.",
  "this event is no longer in the calendar; refresh and try again": "Bu etkinlik artık takvimde yok; yenileyip tekrar dene.",
  "the meeting could not be created": "Toplantı oluşturulamadı.",
  "enter your Google account e-mail in the calendar settings": "Takvim ayarlarına Google hesabının e-posta adresini gir.",
  "the server is not installed": "Sunucu kurulu değil.",
  "the server is not running": "Sunucu çalışmıyor.",
  "the server has no calendar tool to read events": "Sunucuda etkinlikleri okuyacak bir takvim aracı yok.",
  "the calendar tool did not answer in time": "Takvim aracı zamanında yanıt vermedi.",
};

const RULES: readonly Rule[] = [
  // the advice after the first sentence may be reworded on the server; the Turkish one stays complete
  [
    /^No transcription model is usable, so no live transcript will appear\. The audio is still recorded[\s\S]*$/u,
    "Kullanılabilir bir yazıya dökme modeli yok, bu yüzden canlı döküm görünmez. Ses yine de kaydedilir ve sonra yazıya dökülebilir: Hesaplar ve modeller'de bir Groq anahtarı ekle ya da yerel bir whisper sunucusu başlat.",
  ],
  [
    /^no transcription model is usable: [\s\S]*$/u,
    "Kullanılabilir bir yazıya dökme modeli yok: Hesaplar ve modeller'de bir Groq anahtarı ekle ya da yerel bir whisper sunucusu başlat.",
  ],
  [/^meeting record is damaged: ([\s\S]*)$/u, "Toplantı kaydı bozuk: $1"],
  [/^unknown action item change: ([\s\S]*)$/u, "Bilinmeyen yapılacak değişikliği: $1"],
  [/^gateway closed \(\d+\)[\s\S]*$/u, "Polymind ile bağlantı koptu."],
  [/^gateway request aborted[\s\S]*$/u, "İstek durduruldu."],
  [
    /^nothing could be transcribed live \(([\s\S]*)\); the audio was saved, you can transcribe the recording file$/u,
    "Canlı olarak hiçbir şey yazıya dökülemedi ($1); ses kaydedildi, kayıt dosyasını yazıya dökebilirsin.",
  ],
  [/^([A-Za-z]+) is required$/u, "$1 gerekli."],
  [/^([A-Za-z]+) is too long$/u, "$1 çok uzun."],
  [/^the model could not be reached: ([\s\S]*)$/u, "Modele ulaşılamadı: $1"],
  [/^the model failed: ([\s\S]*)$/u, "Model hata verdi: $1"],
  [/^cannot create the meeting folder: ([\s\S]*)$/u, "Toplantı klasörü oluşturulamadı: $1"],
  [/^cannot save the file: ([\s\S]*)$/u, "Dosya kaydedilemedi: $1"],
  [/^file not found: ([\s\S]*)$/u, "Dosya bulunamadı: $1"],
  [/^cannot copy the file: ([\s\S]*)$/u, "Dosya kopyalanamadı: $1"],
  [/^unknown export format: ([\s\S]*)$/u, "Bilinmeyen dışa aktarma biçimi: $1"],
  [/^unknown audio source '([\s\S]*)' \(use mic or system\)$/u, "Bilinmeyen ses kaynağı '$1' (mikrofon ya da toplantı sesi kullan)."],
  [/^the recording could not be stopped cleanly: ([\s\S]*)$/u, "Kayıt düzgün durdurulamadı: $1"],
  [/^A speech chunk could not be transcribed: ([\s\S]*)$/u, "Bir konuşma parçası yazıya dökülemedi: $1"],
  [/^the microphone '([\s\S]*)' is not connected any more$/u, "'$1' mikrofonu artık bağlı değil."],
  [/^the microphone is blocked \(([\s\S]*)\)$/u, "Mikrofon engellendi ($1)."],
  [/^cannot open the microphone: ([\s\S]*)$/u, "Mikrofon açılamadı: $1"],
  [/^cannot start the microphone: ([\s\S]*)$/u, "Mikrofon başlatılamadı: $1"],
  [/^parec stopped right away \(([\s\S]*)\); is PulseAudio or PipeWire running\?$/u, "parec hemen durdu ($1); PulseAudio veya PipeWire çalışıyor mu?"],
  [
    /^capturing the audio of other apps needs macOS 14\.2 or newer \(this Mac runs ([\s\S]*)\)$/u,
    "Diğer uygulamaların sesini kaydetmek için macOS 14.2 veya üstü gerekir (bu Mac'te $1 var).",
  ],
  [/^([\s\S]+) has a meeting open$/u, "$1 uygulamasında bir toplantı açık"],
  [/^([\s\S]+) is running and the microphone is in use$/u, "$1 çalışıyor ve mikrofon kullanımda"],
  [
    /^macOS blocked Polymind from reading the tabs of ([\s\S]+?)\. Open System Settings > Privacy & Security > Automation, turn on [\s\S]+ under Polymind, then try again\.$/u,
    "macOS, Polymind'in $1 sekmelerini okumasını engelledi. Sistem Ayarları > Gizlilik ve Güvenlik > Otomasyon'u aç, Polymind altında $1 seçeneğini aç, sonra tekrar dene.",
  ],
  [/^could not read the tabs of ([\s\S]+)$/u, "$1 tarayıcısının sekmeleri okunamadı."],
  [/^([\s\S]+) did not answer in time$/u, "$1 zamanında yanıt vermedi."],
  [/^this calendar is already added as "([\s\S]*)"$/u, "Bu takvim zaten \"$1\" adıyla ekli."],
  [/^the server refused the link \((\d+)\); it may have been reset or revoked$/u, "Sunucu bağlantıyı reddetti ($1); bağlantı sıfırlanmış veya iptal edilmiş olabilir."],
  [/^the server answered (\d+)$/u, "Sunucu $1 koduyla yanıt verdi."],
  [/^the calendar tool needs a value for "([\s\S]*)" that Polymind does not know$/u, "Takvim aracı Polymind'in bilmediği bir \"$1\" değeri istiyor."],
  [/^the server is not running: ([\s\S]*)$/u, "Sunucu çalışmıyor: $1"],
  [/^sign-in needed: ([\s\S]*)$/u, "Oturum açman gerekiyor: $1"],
];

// The recorder joins per-source start errors as "You: <error> | Others: <error>" (Source::label).
const SOURCE_TR: Record<string, string> = { You: "Sen", Others: "Diğerleri" };

function one(text: string): string | null {
  const exact = EXACT[text];
  if (exact !== undefined) {
    return exact;
  }
  for (const [en, tr] of HINTS) {
    if (text === en) {
      return tr;
    }
  }
  for (const [re, out] of RULES) {
    re.lastIndex = 0;
    const m = re.exec(text);
    if (m) {
      // A detail can itself be a known text ("A speech chunk could not be transcribed: no transcription model ...").
      const part = (i: number) => {
        const d = m[i] ?? "";
        return d && d.length < text.length ? (one(d.trim()) ?? d) : d;
      };
      return typeof out === "string" ? out.replace(/\$(\d)/gu, (_, i: string) => part(Number(i))) : out(m);
    }
  }
  return null;
}

function withHints(text: string): string {
  let out = text;
  for (const [en, tr] of HINTS) {
    if (out.includes(en)) {
      out = out.split(en).join(tr);
    }
  }
  return out;
}

/**
 * The Turkish form of a text a Meetings / recording / calendar server method wrote in English, or the text itself
 * when the language is not Turkish or the text is not one of the known ones.
 */
export function localizeServerText(text: string | null | undefined, lang: string): string {
  const raw = String(text ?? "");
  if (lang !== "tr") {
    return raw;
  }
  const t = raw.trim();
  if (!t) {
    return raw;
  }
  const direct = one(t);
  if (direct !== null) {
    return direct;
  }
  // "You: <error> | Others: <error>" from a failed recording start.
  const parts = t.split(" | ");
  if (parts.every((p) => /^(You|Others): /u.test(p))) {
    return parts
      .map((p) => {
        const i = p.indexOf(": ");
        const who = p.slice(0, i);
        const rest = p.slice(i + 2);
        return `${SOURCE_TR[who] ?? who}: ${one(rest) ?? withHints(rest)}`;
      })
      .join(" | ");
  }
  return withHints(raw);
}

/** [`localizeServerText`] in the current UI language. */
export function serverText(text: string | null | undefined): string {
  return localizeServerText(text, getLocale() === "tr" ? "tr" : "en");
}

// Errors the UI words itself from `details.code`, in the UI language, whatever language the server guessed for its text.
const CODE_TEXT: Record<string, { en: string; tr: string }> = {
  // a recording picked by path that is missing, outside the user's folders or not media (one answer for all three)
  FILE_NOT_ALLOWED: {
    en: "This file cannot be used: pick an audio or video file from your own folders.",
    tr: "Bu dosya kullanılamaz: kendi klasörlerinden bir ses ya da video dosyası seç.",
  },
  // a second summary of the same meeting while one is being written (feat_meetings.rs summarize)
  SUMMARY_RUNNING: {
    en: "A summary of this meeting is already being written.",
    tr: "Bu toplantının özeti zaten yazılıyor.",
  },
  NOT_AUDIO: {
    en: "This file is not audio or video.",
    tr: "Bu dosya ses ya da video değil.",
  },
  // cancelled while the file was still being saved: the start itself is refused
  TRANSCRIPTION_CANCELLED: {
    en: "The transcription was cancelled.",
    tr: "Yazıya dökme iptal edildi.",
  },
  // a silent recording: refused before upload (transcribe) or a recording that heard nothing (meeting errorCode)
  NO_SPEECH: {
    en: "No speech was found: the recording is silent.",
    tr: "Konuşma bulunamadı: kayıt sessiz.",
  },
};

/** The UI's own text for a coded server error, or null when the code has none. */
export function codeText(code: string, lang: string): string | null {
  const t = CODE_TEXT[code];
  return t ? (lang === "tr" ? t.tr : t.en) : null;
}

/** A meeting's saved failure: the UI's text for its `errorCode` when there is one, else its `error` text localized. */
export function meetingErrorText(m: { error?: string | null; errorCode?: string | null }, lang: string): string {
  return (m.errorCode ? codeText(m.errorCode, lang) : null) ?? localizeServerText(m.error, lang);
}

/** [`serverError`] for a given language: the coded text when there is one, else the server's text localized. */
export function localizeServerError(error: unknown, lang: string): string {
  const coded = codeText(serverCode(error), lang);
  if (coded !== null) {
    return coded;
  }
  let message: string;
  if (error instanceof Error) {
    message = error.message;
  } else if (error && typeof error === "object" && "message" in error) {
    message = String((error as { message: unknown }).message);
  } else {
    message = String(error);
  }
  return localizeServerText(message, lang);
}

/** The message of a failed gateway call, in the current UI language when it is a known server text or code. */
export function serverError(error: unknown): string {
  return localizeServerError(error, getLocale() === "tr" ? "tr" : "en");
}

/** The stable code of a failed gateway call (`details.code` from the server, else the gateway's own code). */
export function serverCode(error: unknown): string {
  const o = (error ?? {}) as { details?: { code?: unknown }; gatewayCode?: unknown; code?: unknown; message?: unknown };
  const code = o.details?.code ?? o.gatewayCode ?? o.code;
  if (typeof code === "string" && code) {
    return code;
  }
  // Older error objects carry only the text.
  return /recording notice/u.test(String(o.message ?? "")) ? "CONSENT_REQUIRED" : "";
}
