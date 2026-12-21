// POLYMIND: strings (EN + TR) for Remote access: the Access card, the pairing and sign-in dialogs, the Devices additions
// and the desktop confirmation of a phone's dangerous approval. Read through `rs()`, which follows the UI locale.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Entry = readonly [en: string, tr: string];

const S = {
  // ---------------------------------------------------------------- card, shared
  title: ["Remote access", "Uzaktan erişim"],
  desc: [
    "Use Polymind from your phone while this computer stays on. Optional: without it everything works on this computer only.",
    "Bu bilgisayar açıkken Polymind'i telefonunuzdan kullanın. İsteğe bağlı: kullanmazsanız her şey yalnızca bu bilgisayarda çalışır.",
  ],
  unavailable: ["Remote access is not part of this build.", "Uzaktan erişim bu sürümde yok."],
  loadFailed: ["Remote access could not be read: {error}", "Uzaktan erişim okunamadı: {error}"],
  close: ["Close", "Kapat"],
  cancel: ["Cancel", "Vazgeç"],
  save: ["Save", "Kaydet"],
  copy: ["Copy", "Kopyala"],
  copied: ["Copied", "Kopyalandı"],
  back: ["Back", "Geri"],
  tryAgain: ["Try again", "Yeniden dene"],
  reload: ["Refresh", "Yenile"],

  // ---------------------------------------------------------------- state 1: signed out
  localOnlyTitle: ["Polymind is local only", "Polymind şu an yalnızca yerel"],
  localOnlyDesc: [
    "Chat, agents, Council, MCP and the local API all work without an account. You only sign in to reach this computer from your phone.",
    "Sohbet, ajanlar, Konsey, MCP ve yerel API hesap olmadan çalışır. Hesaba yalnızca telefonunuzdan bu bilgisayara ulaşmak için girersiniz.",
  ],
  cloudTitle: ["What the cloud does", "Bulut ne yapar"],
  cloudDesc: [
    "A small relay forwards encrypted bytes between this computer and your phone. It keeps your account (GitHub id or email), device names and when each device connected. It cannot read your chats, files or commands, and it stores no message text. Your API keys never leave this computer; chats and results reach your phone only inside the encrypted tunnel.",
    "Küçük bir aktarıcı (relay), bu bilgisayarla telefonunuz arasında şifreli baytları iletir. Hesabınızı (GitHub kimliği ya da e-posta), cihaz adlarını ve her cihazın ne zaman bağlandığını tutar. Sohbetlerinizi, dosyalarınızı ya da komutlarınızı okuyamaz, mesaj metni saklamaz. API anahtarlarınız bu bilgisayardan hiç çıkmaz; sohbetler ve sonuçlar telefonunuza yalnızca şifreli tünel içinde ulaşır.",
  ],
  termsAccept: ["I have read and accept the terms (version {version}).", "Koşulları (sürüm {version}) okudum ve kabul ediyorum."],
  termsAcceptNoVersion: ["I have read and accept the terms.", "Koşulları okudum ve kabul ediyorum."],
  termsLink: ["Read the terms", "Koşulları oku"],
  termsNeeded: ["Tick the box to accept the terms first.", "Önce koşulları kabul edin."],
  signInGithub: ["Sign in with GitHub", "GitHub ile giriş yap"],
  signInEmail: ["Sign in with email", "E-posta ile giriş yap"],
  emailLabel: ["Your email address", "E-posta adresiniz"],
  emailPlaceholder: ["you@example.com", "siz@ornek.com"],
  emailSend: ["Send me a code", "Bana kod gönder"],
  emailInvalid: ["Enter a valid email address.", "Geçerli bir e-posta adresi girin."],

  // ---------------------------------------------------------------- sign-in dialog
  siTitle: ["Sign in to remote access", "Uzaktan erişime giriş"],
  siGithubStep: [
    "Open GitHub, enter this code and approve. Polymind continues by itself.",
    "GitHub'ı açın, bu kodu girin ve onaylayın. Polymind kendiliğinden devam eder.",
  ],
  siCodeLabel: ["Your code", "Kodunuz"],
  siOpenGithub: ["Open github.com/login/device", "github.com/login/device adresini aç"],
  siWaiting: ["Waiting for you to approve…", "Onayınız bekleniyor…"],
  siEmailStep: [
    "If the address can receive mail, a message with an 8-digit code is on its way. Type the code here, or open the link in the message.",
    "Adres posta alabiliyorsa 8 haneli kodlu bir ileti yolda. Kodu buraya yazın ya da iletideki bağlantıyı açın.",
  ],
  siEmailSent: ["We sent a code to {email}.", "{email} adresine bir kod gönderdik."],
  siCodeInput: ["8-digit code", "8 haneli kod"],
  siVerify: ["Verify", "Doğrula"],
  siVerifying: ["Checking…", "Denetleniyor…"],
  siCodeInvalid: ["The code has 8 digits.", "Kod 8 haneli."],
  siApproved: ["Signed in.", "Giriş yapıldı."],
  siDenied: ["The sign-in was declined.", "Giriş reddedildi."],
  siExpired: ["The code expired. Start again.", "Kodun süresi doldu. Yeniden başlayın."],
  siFailed: ["The sign-in did not work: {error}", "Giriş yapılamadı: {error}"],
  siFailedPlain: ["The sign-in did not work.", "Giriş yapılamadı."],
  siTerms: [
    "The terms changed. Read and accept them, then sign in again.",
    "Koşullar değişti. Okuyup kabul edin, sonra yeniden giriş yapın.",
  ],
  siStartFailed: ["Could not start the sign-in: {error}", "Giriş başlatılamadı: {error}"],

  // ---------------------------------------------------------------- state 2: signed in
  accountTitle: ["Account", "Hesap"],
  accountDesc: ["Signed in with {provider}.", "{provider} ile giriş yapıldı."],
  providerGithub: ["GitHub", "GitHub"],
  providerEmail: ["email", "e-posta"],
  signOut: ["Sign out…", "Çıkış yap…"],
  signOutTitle: ["Sign out of remote access?", "Uzaktan erişimden çıkılsın mı?"],
  signOutBody: [
    "The link to the relay stops and your phones cannot reach this computer until you sign in again.",
    "Aktarıcı bağlantısı durur ve telefonlarınız yeniden giriş yapana kadar bu bilgisayara ulaşamaz.",
  ],
  signOutConfirm: ["Sign out", "Çıkış yap"],
  signedOutDone: ["Signed out of remote access.", "Uzaktan erişimden çıkıldı."],
  termsTitle: ["Terms", "Koşullar"],
  termsAccepted: ["Accepted, version {version}.", "Kabul edildi, sürüm {version}."],
  termsAcceptedPlain: ["Accepted.", "Kabul edildi."],
  termsUpdated: [
    "The terms were updated (version {version}). Read and accept them, or remote access stays off.",
    "Koşullar güncellendi (sürüm {version}). Okuyup kabul edin, yoksa uzaktan erişim kapalı kalır.",
  ],
  termsUpdatedPlain: [
    "The terms were updated. Read and accept them, or remote access stays off.",
    "Koşullar güncellendi. Okuyup kabul edin, yoksa uzaktan erişim kapalı kalır.",
  ],
  termsAcceptNow: ["I accept", "Kabul ediyorum"],
  termsAcceptedNow: ["Terms accepted.", "Koşullar kabul edildi."],
  deviceNameTitle: ["This computer's name", "Bu bilgisayarın adı"],
  deviceNameDesc: ["Shown on your phone when you pick a computer.", "Telefonunuzda bilgisayarı seçerken görünür."],
  deviceNameSaved: ["Name saved.", "Ad kaydedildi."],
  linkTitle: ["Link to my phones", "Telefonlarıma bağlantı"],
  linkOnDesc: [
    "While on, this computer stays reachable through the relay so a paired phone can connect.",
    "Açıkken bu bilgisayar aktarıcı üzerinden ulaşılabilir kalır; eşleşmiş bir telefon bağlanabilir.",
  ],
  linkOffDesc: ["Off: no phone can reach this computer.", "Kapalı: hiçbir telefon bu bilgisayara ulaşamaz."],
  linkOnline: ["Online", "Çevrimiçi"],
  linkConnecting: ["Connecting…", "Bağlanıyor…"],
  linkOffline: ["Off", "Kapalı"],
  linkError: ["Offline", "Çevrimdışı"],
  linkLast: ["Last connected {t}.", "Son bağlantı {t}."],
  trayTitle: ["Keep running in the tray when I close the window", "Pencereyi kapatınca tepsi alanında çalışmaya devam et"],
  trayDesc: [
    "Closing the window then hides Polymind instead of quitting it, so your phone can still reach it. Quit from the tray menu.",
    "Pencereyi kapatmak Polymind'i kapatmaz, gizler; telefonunuz yine ulaşabilir. Kapatmak için tepsi menüsünü kullanın.",
  ],
  awakeTitle: ["Keep this computer awake while the link is on", "Bağlantı açıkken bu bilgisayarı uyanık tut"],
  awakeDesc: [
    "Stops the computer from sleeping, otherwise the phone cannot reach it. Uses more battery on a laptop.",
    "Bilgisayarın uykuya geçmesini engeller; yoksa telefon ona ulaşamaz. Dizüstünde daha çok pil harcar.",
  ],
  settingSaved: ["Saved.", "Kaydedildi."],
  exportTitle: ["Your data", "Verileriniz"],
  exportDesc: [
    "Download what the relay holds about your account (as JSON), or delete the account and everything on the relay.",
    "Aktarıcının hesabınız hakkında tuttuklarını (JSON olarak) indirin ya da hesabı ve aktarıcıdaki her şeyi silin.",
  ],
  exportAction: ["Export my data", "Verilerimi dışa aktar"],
  exportDone: ["Your data was saved as {file}.", "Verileriniz {file} olarak kaydedildi."],
  deleteAccount: ["Delete my account…", "Hesabımı sil…"],
  deleteTitle: ["Delete your remote access account?", "Uzaktan erişim hesabınız silinsin mi?"],
  deleteBody: [
    "The account, all pairings and the relay's records are deleted and every phone is disconnected. This cannot be undone. Chats and files on this computer are not touched.",
    "Hesap, tüm eşleşmeler ve aktarıcıdaki kayıtlar silinir ve her telefonun bağlantısı kesilir. Bu geri alınamaz. Bu bilgisayardaki sohbetlere ve dosyalara dokunulmaz.",
  ],
  deleteConfirm: ["Delete account", "Hesabı sil"],
  deleteDone: ["The account was deleted.", "Hesap silindi."],

  // ---------------------------------------------------------------- phones list
  phonesTitle: ["Paired phones", "Eşleşmiş telefonlar"],
  phonesCount: ["{online} of {total} online now", "{total} telefondan {online} tanesi şu an çevrimiçi"],
  pairAction: ["Pair a phone", "Telefon eşle"],
  pairNeedsLink: ["Turn the link on to pair a phone.", "Telefon eşlemek için bağlantıyı açın."],
  phonesNone: [
    "No phone is paired yet. Pair one to chat with Polymind away from this computer.",
    "Henüz eşleşmiş telefon yok. Bilgisayarınızdan uzakken Polymind ile sohbet etmek için bir telefon eşleyin.",
  ],
  phoneOnline: ["Online now", "Şu an çevrimiçi"],
  phoneLastSeen: ["Last seen {t}", "Son görülme {t}"],
  phoneNeverSeen: ["Not connected yet", "Henüz bağlanmadı"],
  phonePairedAt: ["paired {t}", "{t} eşleşti"],
  scopeLabel: ["Access", "Erişim"],
  scope_read: ["Read only", "Yalnızca okuma"],
  scope_chat: ["Chat", "Sohbet"],
  scope_approve: ["Chat and approvals", "Sohbet ve onaylar"],
  scope_full: ["Full", "Tam"],
  scopeHelp_read: ["Can view chats and status. Cannot send anything.", "Sohbetleri ve durumu görebilir. Hiçbir şey gönderemez."],
  scopeHelp_chat: ["Can read and send messages. Cannot approve anything or change files.", "Mesaj okuyup gönderebilir. Hiçbir şeyi onaylayamaz, dosyaları değiştiremez."],
  scopeHelp_approve: ["Chat plus answering approvals and stopping runs. Dangerous actions still need you here.", "Sohbetin yanı sıra onayları yanıtlayabilir, çalıştırmaları durdurabilir. Tehlikeli işlemler yine burada sizin onayınızı ister."],
  scopeHelp_full: ["Everything above plus starting runs and editing files in your projects. Dangerous actions still need you here.", "Yukarıdakilerin tümü; ayrıca çalıştırma başlatabilir, projelerinizdeki dosyaları düzenleyebilir. Tehlikeli işlemler yine burada sizin onayınızı ister."],
  scopeSaved: ["{name} now has \"{scope}\" access.", "{name} artık \"{scope}\" erişimine sahip."],
  dangerousToggle: ["Also let this phone approve dangerous actions without asking me here", "Bu telefon, tehlikeli işlemleri burada bana sormadan da onaylayabilsin"],
  dangerousToggleNew: ["Also allow approving dangerous actions", "Tehlikeli işlemleri onaylamaya da izin ver"],
  dangerousHelp: [
    "Off (recommended): when this phone allows a dangerous command, you confirm it on this computer first.",
    "Kapalı (önerilen): bu telefon tehlikeli bir komuta izin verdiğinde önce bu bilgisayarda siz onaylarsınız.",
  ],
  dangerousHelpNew: [
    "Off (recommended): a dangerous command allowed from this phone still needs your confirmation on this computer.",
    "Kapalı (önerilen): bu telefondan izin verilen tehlikeli bir komut yine bu bilgisayarda sizin onayınızı ister.",
  ],
  dangerousNeedsApprove: ["Only matters for \"Chat and approvals\" and \"Full\".", "Yalnızca \"Sohbet ve onaylar\" ve \"Tam\" için geçerli."],
  dangerousBadge: ["Approves dangerous actions alone", "Tehlikeli işlemleri tek başına onaylar"],
  dangerousConfirmTitle: ["Let {name} approve dangerous actions by itself?", "{name} tehlikeli işlemleri tek başına onaylayabilsin mi?"],
  dangerousConfirmBody: [
    "Anyone holding this phone could then let the agent run dangerous commands on this computer without asking you. Only turn this on for a phone you fully trust.",
    "Bu telefonu elinde tutan herkes, ajanın bu bilgisayarda size sormadan tehlikeli komut çalıştırmasına izin verebilir. Yalnızca tamamen güvendiğiniz telefon için açın.",
  ],
  dangerousConfirmAction: ["Allow it", "İzin ver"],
  dangerousOffSaved: ["{name} must be confirmed on this computer again.", "{name} için tehlikeli işlemler yine bu bilgisayarda onaylanacak."],
  dangerousOnSaved: ["{name} can approve dangerous actions by itself.", "{name} tehlikeli işlemleri tek başına onaylayabilir."],
  rename: ["Rename", "Yeniden adlandır"],
  renameTitle: ["Rename this phone", "Telefonu yeniden adlandır"],
  renameLabel: ["Phone name", "Telefon adı"],
  renamed: ["Renamed to {name}.", "Adı {name} oldu."],
  revoke: ["Revoke…", "Erişimi kaldır…"],
  revokeTitle: ["Revoke {name}?", "{name} erişimi kaldırılsın mı?"],
  revokeBody: [
    "The phone is disconnected now and cannot connect again. To use it later you pair it again.",
    "Telefonun bağlantısı hemen kesilir ve bir daha bağlanamaz. Sonra kullanmak için yeniden eşlersiniz.",
  ],
  revokeConfirm: ["Revoke", "Erişimi kaldır"],
  revoked: ["{name} was revoked.", "{name} erişimi kaldırıldı."],
  deviceBusy: ["Working…", "Çalışıyor…"],

  // ---------------------------------------------------------------- pairing dialog
  pairTitle: ["Pair a phone", "Telefon eşle"],
  pairStarting: ["Preparing a pairing code…", "Eşleşme kodu hazırlanıyor…"],
  pairQrStep: [
    "Open the camera on your phone and scan this code. It opens Polymind on the phone and signs in with the same account.",
    "Telefonunuzun kamerasını açıp bu kodu okutun. Telefonda Polymind açılır ve aynı hesapla giriş yapılır.",
  ],
  pairQrAlt: ["QR code for pairing a phone", "Telefon eşleştirmek için QR kodu"],
  pairShortStep: [
    "On your phone open Polymind, choose \"Enter a code\" and type this code. Then compare the number your phone shows with the one here.",
    "Telefonunuzda Polymind'i açın, \"Kod gir\"i seçip bu kodu yazın. Sonra telefonda görünen sayıyı buradakiyle karşılaştırın.",
  ],
  pairShortCode: ["Pairing code", "Eşleşme kodu"],
  pairUseCode: ["No camera? Use a short code instead", "Kamera yok mu? Bunun yerine kısa kod kullanın"],
  pairUseQr: ["Use the QR code instead", "Bunun yerine QR kodunu kullanın"],
  pairExpiresIn: ["Valid for {t}", "{t} geçerli"],
  pairExpired: ["This code expired.", "Bu kodun süresi doldu."],
  pairNewCode: ["Get a new code", "Yeni kod al"],
  pairSecret: ["Do not share this code. Anyone who scans it can ask to pair.", "Bu kodu paylaşmayın. Okutan herkes eşleşme isteyebilir."],
  pairWaiting: ["Waiting for the phone…", "Telefon bekleniyor…"],
  pairConnecting: ["A phone is connecting…", "Bir telefon bağlanıyor…"],
  pairApproveTitle: ["A phone wants to pair", "Bir telefon eşleşmek istiyor"],
  pairCandidate: ["Phone: {name}", "Telefon: {name}"],
  pairCompare: ["Check that your phone shows this number:", "Telefonunuzun şu sayıyı gösterdiğini doğrulayın:"],
  pairCompareHint: ["If the numbers differ, press Deny.", "Sayılar farklıysa Reddet'e basın."],
  pairQrNote: [
    "It scanned the QR code from this screen. Only approve if you just scanned it yourself.",
    "Bu ekrandaki QR kodunu okuttu. Yalnızca kodu az önce kendiniz okuttuysanız onaylayın.",
  ],
  pairNameLabel: ["Name", "Ad"],
  pairScopeLabel: ["What may this phone do?", "Bu telefon neler yapabilsin?"],
  pairApprove: ["Approve", "Onayla"],
  pairDeny: ["Deny", "Reddet"],
  pairApproved: ["{name} is paired.", "{name} eşleşti."],
  pairDenied: ["Pairing was denied.", "Eşleşme reddedildi."],
  pairCancelled: ["Pairing was cancelled.", "Eşleşme iptal edildi."],
  pairFailed: ["Pairing did not work. Try again.", "Eşleşme yapılamadı. Yeniden deneyin."],
  pairStartFailed: ["Could not start pairing: {error}", "Eşleşme başlatılamadı: {error}"],
  pairLimit: ["This account already has the most phones allowed. Revoke one first.", "Bu hesap izin verilen en çok telefona ulaştı. Önce birinin erişimini kaldırın."],

  // ---------------------------------------------------------------- desktop confirmation dialog
  cfTitle: ["Allow this action from your phone?", "Bu işleme telefondan izin verilsin mi?"],
  cfIntro: [
    "{device} wants to allow something dangerous. Nothing runs until you decide here on this computer.",
    "{device} tehlikeli bir işleme izin vermek istiyor. Siz burada, bu bilgisayarda karar verene kadar hiçbir şey çalışmaz.",
  ],
  cfFrom: ["From", "Gönderen"],
  cfTool: ["Tool", "Araç"],
  cfWhat: ["It wants to run", "Çalıştırmak istediği"],
  cfWhere: ["In folder", "Klasör"],
  cfRisk: ["Marked dangerous", "Tehlikeli olarak işaretli"],
  cfKindExec: ["Command", "Komut"],
  cfKindPlugin: ["Plugin action", "Eklenti işlemi"],
  cfOnce: ["Allow this one time", "Yalnızca bu seferlik izin ver"],
  cfAlways: ["Allow every time (a permanent rule)", "Her seferinde izin ver (kalıcı kural)"],
  cfDecision: ["The phone asked to", "Telefonun isteği"],
  cfCountdown: ["No answer in {t} means decline.", "{t} içinde yanıt vermezseniz reddedilir."],
  cfAllow: ["Allow", "İzin ver"],
  cfDecline: ["Decline", "Reddet"],
  cfHide: ["Decide later", "Sonra karar ver"],
  cfCount: ["Request {i} of {n}", "{i}. istek, toplam {n}"],
  cfAllowed: ["Allowed. The action goes ahead.", "İzin verildi. İşlem sürüyor."],
  cfDeclined: ["Declined. The phone is told it was refused.", "Reddedildi. Telefona reddedildiği bildirilir."],
  cfExpired: ["The request from {device} timed out and was declined.", "{device} isteğinin süresi doldu ve reddedildi."],
  cfGone: ["That request is no longer waiting.", "Bu istek artık beklemiyor."],
  cfFailed: ["Could not send your answer: {error}", "Yanıtınız iletilemedi: {error}"],
  cfPill: ["{device} is waiting for your OK to run a dangerous action.", "{device}, tehlikeli bir işlem için onayınızı bekliyor."],
  cfPillMore: ["{n} phone requests are waiting for your OK.", "{n} telefon isteği onayınızı bekliyor."],
  cfPillReview: ["Review", "İncele"],
  cfCardTitle: ["Waiting for your OK", "Onayınız bekleniyor"],
  cfCardBody: [
    "{device} asked to allow a dangerous action. Open it to read it and decide.",
    "{device} tehlikeli bir işleme izin vermek istedi. Okuyup karar vermek için açın.",
  ],
  cfOpen: ["Open request", "İsteği aç"],

  // ---------------------------------------------------------------- Devices page
  devPhonesTitle: ["Remote phones", "Uzak telefonlar"],
  devPhonesDesc: [
    "Phones paired with this computer. They reach it through the relay, end to end encrypted.",
    "Bu bilgisayarla eşleşmiş telefonlar. Aktarıcı üzerinden, uçtan uca şifreli olarak ulaşırlar.",
  ],
  devViaRelay: ["via relay", "aktarıcı üzerinden"],
  devManage: ["Manage in Access", "Erişim'de yönet"],
  devNoPhones: ["No phone is paired.", "Eşleşmiş telefon yok."],
  devActivityTitle: ["Remote activity", "Uzak etkinlik"],
  devActivityDesc: [
    "What phones did on this computer: connections, approvals and refused requests. It holds no message text and no commands.",
    "Telefonların bu bilgisayarda yaptıkları: bağlantılar, onaylar ve reddedilen istekler. Mesaj metni ya da komut içermez.",
  ],
  devFilterAll: ["All", "Tümü"],
  devFilterConnections: ["Connections", "Bağlantılar"],
  devFilterApprovals: ["Approvals", "Onaylar"],
  devFilterDenied: ["Denied", "Reddedilenler"],
  devFilterChanges: ["Changes", "Değişiklikler"],
  devFilterDevice: ["Phone", "Telefon"],
  devFilterAllDevices: ["All phones", "Tüm telefonlar"],
  devActivityNone: ["No remote activity yet.", "Henüz uzak etkinlik yok."],
  devActivityNoMatch: ["Nothing matches this filter.", "Bu süzgece uyan kayıt yok."],
  devLoadMore: ["Load older", "Eskileri yükle"],
  devUnknownPhone: ["Unknown phone", "Bilinmeyen telefon"],
  ev_connected: ["connected", "bağlandı"],
  ev_disconnected: ["disconnected", "bağlantıyı kesti"],
  ev_method_denied: ["request refused: {method}", "istek reddedildi: {method}"],
  ev_method_denied_plain: ["request refused", "istek reddedildi"],
  ev_rate_limited: ["too many requests, slowed down", "çok fazla istek, yavaşlatıldı"],
  ev_approval_resolved_remote: ["answered an approval", "bir onayı yanıtladı"],
  ev_approval_needs_confirm: ["asked to allow a dangerous action, waiting for you here", "tehlikeli bir işleme izin istedi, burada sizi bekliyor"],
  ev_approval_confirmed: ["dangerous action: you allowed it here", "tehlikeli işlem: burada siz izin verdiniz"],
  ev_approval_declined: ["dangerous action: you declined it here", "tehlikeli işlem: burada siz reddettiniz"],
  ev_approval_confirm_expired: ["dangerous action: no answer in time, declined", "tehlikeli işlem: zamanında yanıt verilmedi, reddedildi"],
  ev_scope_changed: ["access level changed", "erişim düzeyi değişti"],
  ev_paired: ["paired", "eşleşti"],
  ev_revoked: ["revoked", "erişimi kaldırıldı"],
  ev_other: ["{event}", "{event}"],
} as const satisfies Record<string, Entry>;

export type RemoteStringKey = keyof typeof S;

export function rs(key: RemoteStringKey, vars?: Record<string, string | number>): string {
  const entry = S[key];
  let text: string = getLocale() === "tr" ? entry[1] : entry[0];
  if (vars) {
    for (const [name, value] of Object.entries(vars)) {
      text = text.split(`{${name}}`).join(String(value));
    }
  }
  return text;
}

export const REMOTE_STRINGS: Readonly<Record<RemoteStringKey, Entry>> = S;

/** Words for an audit event, as a sentence tail: "<phone> <this>". */
export function auditEventText(event: string, method: string | null): string {
  switch (event) {
    case "connected":
      return rs("ev_connected");
    case "disconnected":
      return rs("ev_disconnected");
    case "method_denied":
      return method ? rs("ev_method_denied", { method }) : rs("ev_method_denied_plain");
    case "rate_limited":
      return rs("ev_rate_limited");
    case "approval_resolved_remote":
      return rs("ev_approval_resolved_remote");
    case "approval_needs_confirm":
      return rs("ev_approval_needs_confirm");
    case "approval_confirmed":
      return rs("ev_approval_confirmed");
    case "approval_declined":
      return rs("ev_approval_declined");
    case "approval_confirm_expired":
      return rs("ev_approval_confirm_expired");
    case "scope_changed":
      return rs("ev_scope_changed");
    case "paired":
      return rs("ev_paired");
    case "revoked":
      return rs("ev_revoked");
    default:
      return rs("ev_other", { event });
  }
}

/** A date for the card and the activity list, in the language of the UI (not the browser's). */
export function dateText(ms: number | null | undefined, style: "short" | "medium" = "medium"): string {
  if (!ms) {
    return "";
  }
  try {
    return new Date(ms).toLocaleString(getLocale() === "tr" ? "tr-TR" : undefined, style === "short" ? { dateStyle: "short", timeStyle: "medium" } : { dateStyle: "medium", timeStyle: "short" });
  } catch {
    return "";
  }
}
