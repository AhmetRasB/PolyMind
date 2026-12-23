// POLYMIND: strings (EN + TR) for Remote access: the Access card, the pairing and sign-in dialogs, the Devices additions
// and the desktop confirmation of a phone's dangerous approval. Read through `rs()`, which follows the UI locale.
import { getLocale } from "../../lib/reactive/i18n.ts";
import { isDisconnectedError, remoteErrorCode, remoteRelayCode } from "./remote-logic.ts";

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
  loading: ["Loading remote access…", "Uzaktan erişim yükleniyor…"],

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
  siWaiting: ["Waiting for you to approve on GitHub…", "GitHub'da onaylamanız bekleniyor…"],
  siWaitingEmail: ["Waiting for the code…", "Kod bekleniyor…"],
  siEmailStep: [
    "If the address can receive mail, a message with an 8-digit code is on its way. Type the code here, or open the link in the message.",
    "Adres posta alabiliyorsa 8 haneli kodlu bir ileti yolda. Kodu buraya yazın ya da iletideki bağlantıyı açın.",
  ],
  siEmailSent: ["We sent a code to {email}.", "{email} adresine bir kod gönderdik."],
  siCodeInput: ["8-digit code", "8 haneli kod"],
  siVerify: ["Verify", "Doğrula"],
  siVerifying: ["Checking…", "Denetleniyor…"],
  siCodeInvalid: ["The code has 8 digits.", "Kod 8 haneli."],
  siCodeWrong: ["That code is not right. Check the mail and try again.", "Kod doğru değil. İletiyi kontrol edip yeniden deneyin."],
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
  signedInLinkOff: [
    "Signed in. \"Link to my phones\" is off (signing out turns it off): switch it on so your phones can reach this computer.",
    "Giriş yapıldı. \"Telefonlarıma bağlantı\" kapalı (çıkış yapınca kapanır): telefonlarınızın bu bilgisayara ulaşması için açın.",
  ],
  linkOnline: ["Online", "Çevrimiçi"],
  linkConnecting: ["Connecting…", "Bağlanıyor…"],
  linkOffline: ["Off", "Kapalı"],
  linkError: ["Offline", "Çevrimdışı"],
  linkLast: ["Last connected {t}.", "Son bağlantı {t}."],
  // "{t}" is a clock time today and a date otherwise: "itibarıyla" fits both without a suffix that depends on the number.
  linkSince: ["Connected since {t}.", "{t} itibarıyla bağlı."],
  linkErrRetry: ["Cannot reach the relay. Polymind keeps trying.", "Aktarıcıya ulaşılamıyor. Polymind denemeye devam ediyor."],
  linkErrLimit: [
    "Another computer is already linked to this account. Only one computer can be linked at a time.",
    "Bu hesaba zaten başka bir bilgisayar bağlı. Aynı anda yalnızca bir bilgisayar bağlanabilir.",
  ],
  linkErrRevoked: [
    "This computer was removed from the account. Sign out, then sign in again.",
    "Bu bilgisayar hesaptan kaldırıldı. Çıkış yapıp yeniden giriş yapın.",
  ],
  linkErrAuth: [
    "The relay did not accept this computer's sign-in. Sign out, then sign in again.",
    "Aktarıcı bu bilgisayarın girişini kabul etmedi. Çıkış yapıp yeniden giriş yapın.",
  ],
  linkErrReplaced: [
    "Another Polymind on this account took over the link. It reconnects by itself.",
    "Bu hesaptaki başka bir Polymind bağlantıyı devraldı. Kendiliğinden yeniden bağlanır.",
  ],
  trayTitle: ["Keep running in the tray when I close the window", "Pencereyi kapatınca tepsi alanında çalışmaya devam et"],
  trayDesc: [
    "Closing the window then hides Polymind instead of quitting it. Automations and background runs keep going, and so does the phone link when it is on. This works with the phone link on or off. Quit from the tray menu.",
    "Pencereyi kapatmak Polymind'i kapatmaz, gizler. Otomasyonlar ve arka plan çalıştırmaları sürer; telefon bağlantısı açıksa o da sürer. Bu ayar telefon bağlantısı açık da kapalı da çalışır. Kapatmak için tepsi menüsünü kullanın.",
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
  phonesCount: ["{online} of {total} online now.", "{total} telefondan {online} tanesi şu an çevrimiçi."],
  phonesAtLimit: [
    "This account has {limit} phones, the most allowed. Revoke one to pair another.",
    "Bu hesapta izin verilen en çok telefon ({limit}) var. Başka bir telefon eşlemek için birinin erişimini kaldırın.",
  ],
  pairNeedsLocal: [
    "Polymind is reconnecting to its local service. Pairing is possible again once it is back.",
    "Polymind yerel hizmetine yeniden bağlanıyor. Bağlantı geri gelince eşleme yeniden yapılabilir.",
  ],
  pairAction: ["Pair a phone", "Telefon eşle"],
  pairNeedsLink: ["Turn the link on to pair a phone.", "Telefon eşlemek için bağlantıyı açın."],
  pairNeedsOnline: ["Pairing needs the link to be online.", "Eşleme için bağlantının çevrimiçi olması gerekir."],
  phonesNone: [
    "No phone is paired yet. Pair one to chat with Polymind away from this computer.",
    "Henüz eşleşmiş telefon yok. Bilgisayarınızdan uzakken Polymind ile sohbet etmek için bir telefon eşleyin.",
  ],
  phoneOnline: ["Online now", "Şu an çevrimiçi"],
  phoneLastSeen: ["Last seen {t}", "Son görülme {t}"],
  phoneNeverSeen: ["Not connected yet", "Henüz bağlanmadı"],
  phonePairedAt: ["paired {t}", "eşleşme: {t}"],
  scopeLabel: ["Access", "Erişim"],
  scope_read: ["Read only", "Yalnızca okuma"],
  scope_chat: ["Chat", "Sohbet"],
  scope_approve: ["Chat and approvals", "Sohbet ve onaylar"],
  scope_full: ["Full", "Tam"],
  scopeHelp_read: ["Can view chats and status. Cannot send anything.", "Sohbetleri ve durumu görebilir. Hiçbir şey gönderemez."],
  scopeHelp_chat: ["Can read and send messages. Cannot approve anything or change files.", "Mesaj okuyup gönderebilir. Hiçbir şeyi onaylayamaz, dosyaları değiştiremez."],
  scopeHelp_approve: [
    "Chat plus answering approvals and stopping runs. Dangerous actions still need you here, unless you allow them below.",
    "Sohbetin yanı sıra onayları yanıtlayabilir, çalıştırmaları durdurabilir. Aşağıda izin vermediğiniz sürece tehlikeli işlemler yine burada sizin onayınızı ister.",
  ],
  scopeHelp_full: [
    "Everything above plus starting runs and editing files in your projects. Dangerous actions still need you here, unless you allow them below.",
    "Yukarıdakilerin tümü; ayrıca çalıştırma başlatabilir, projelerinizdeki dosyaları düzenleyebilir. Aşağıda izin vermediğiniz sürece tehlikeli işlemler yine burada sizin onayınızı ister.",
  ],
  scopeSaved: ["{name} now has \"{scope}\" access.", "{name} artık \"{scope}\" erişimine sahip."],
  dangerousToggle: ["Also let this phone approve dangerous actions without asking me here", "Bu telefon, tehlikeli işlemleri burada bana sormadan da onaylayabilsin"],
  dangerousToggleNew: ["Also allow approving dangerous actions", "Tehlikeli işlemleri onaylamaya da izin ver"],
  dangerousHelp: [
    "Off (recommended): when this phone allows a dangerous command, you confirm it on this computer first.",
    "Kapalı (önerilen): bu telefon tehlikeli bir komuta izin verdiğinde önce bu bilgisayarda siz onaylarsınız.",
  ],
  dangerousHelpOn: [
    "On: a dangerous command this phone allows runs without asking you here. Turn it off to confirm each one on this computer.",
    "Açık: bu telefonun izin verdiği tehlikeli bir komut burada size sorulmadan çalışır. Her birini bu bilgisayarda onaylamak için kapatın.",
  ],
  dangerousHelpNew: [
    "Off (recommended): a dangerous command allowed from this phone still needs your confirmation on this computer.",
    "Kapalı (önerilen): bu telefondan izin verilen tehlikeli bir komut yine bu bilgisayarda sizin onayınızı ister.",
  ],
  dangerousHelpNewOn: [
    "On: dangerous commands allowed from this phone run without your confirmation on this computer.",
    "Açık: bu telefondan izin verilen tehlikeli komutlar bu bilgisayarda onayınız olmadan çalışır.",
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
  rename: ["Rename…", "Yeniden adlandır…"],
  renameTitle: ["Rename this phone", "Telefonu yeniden adlandır"],
  renameLabel: ["Phone name", "Telefon adı"],
  renamed: ["Renamed to {name}.", "Adı {name} oldu."],
  renameTooLong: ["Use at most 64 characters.", "En çok 64 karakter kullanın."],
  renameInvalid: [
    "Use 1 to 64 letters, digits or symbols, without tabs, line breaks or invisible characters.",
    "1 ile 64 arasında harf, rakam ya da simge kullanın; sekme, satır sonu ya da görünmeyen karakter olmadan.",
  ],
  renameEmpty: ["Enter a name.", "Bir ad girin."],
  revoke: ["Revoke…", "Erişimi kaldır…"],
  revokeTitle: ["Revoke {name}?", "{name} erişimi kaldırılsın mı?"],
  revokeBody: [
    "The phone is disconnected now and cannot connect again. To use it later you pair it again.",
    "Telefonun bağlantısı hemen kesilir ve bir daha bağlanamaz. Sonra kullanmak için yeniden eşlersiniz.",
  ],
  revokeConfirm: ["Revoke", "Erişimi kaldır"],
  revoked: ["{name} was revoked.", "{name} erişimi kaldırıldı."],
  revokedWithRequest: [
    "{name} was revoked. Its request that was waiting for your OK was declined.",
    "{name} erişimi kaldırıldı. Onayınızı bekleyen isteği reddedildi.",
  ],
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
    "On your phone open Polymind, go to \"Type the short code\", type this code and tap \"Pair with code\". Then compare the number your phone shows with the one here.",
    "Telefonunuzda Polymind'i açın, \"Kısa kodu yazın\" bölümüne bu kodu yazıp \"Kodla eşleştir\"e dokunun. Sonra telefonda görünen sayıyı buradakiyle karşılaştırın.",
  ],
  pairShortCode: ["Pairing code", "Eşleşme kodu"],
  pairUseCode: ["No camera? Use a short code instead", "Kamera yok mu? Bunun yerine kısa kod kullanın"],
  pairUseQr: ["Use the QR code instead", "Bunun yerine QR kodunu kullanın"],
  pairExpiresIn: ["Valid for {t}", "Geçerlilik: {t}"],
  pairExpired: ["This code expired.", "Bu kodun süresi doldu."],
  pairNewCode: ["Get a new code", "Yeni kod al"],
  pairSecret: ["Do not share this code. Anyone who scans it can ask to pair.", "Bu kodu paylaşmayın. Okutan herkes eşleşme isteyebilir."],
  pairSecretShort: ["Do not share this code. Anyone who types it can ask to pair.", "Bu kodu paylaşmayın. Yazan herkes eşleşme isteyebilir."],
  pairWaiting: ["Waiting for the phone…", "Telefon bekleniyor…"],
  pairConnecting: ["A phone is connecting…", "Bir telefon bağlanıyor…"],
  pairApproveTitle: ["A phone wants to pair", "Bir telefon eşleşmek istiyor"],
  pairCandidate: ["Phone: {name}", "Telefon: {name}"],
  pairCompare: ["Check that your phone shows this number:", "Telefonunuzun şu sayıyı gösterdiğini doğrulayın:"],
  pairCompareQr: [
    "It scanned the QR code from this screen. Check that your phone shows this number:",
    "Bu ekrandaki QR kodunu okuttu. Telefonunuzun şu sayıyı gösterdiğini doğrulayın:",
  ],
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
  pairApprovedPlain: ["The phone is paired.", "Telefon eşleşti."],
  pairDenied: ["Pairing was denied.", "Eşleşme reddedildi."],
  pairCancelled: ["Pairing was cancelled.", "Eşleşme iptal edildi."],
  pairFailed: ["Pairing did not work. Try again.", "Eşleşme yapılamadı. Yeniden deneyin."],
  pairStartFailed: ["Could not start pairing: {error}", "Eşleşme başlatılamadı: {error}"],
  pairLimit: ["This account already has the most phones allowed. Revoke one first.", "Bu hesap izin verilen en çok telefona ulaştı. Önce birinin erişimini kaldırın."],
  pairLimitApprove: [
    "This account already has 3 paired phones. Deny this phone, revoke one in the list, then pair again.",
    "Bu hesapta zaten 3 eşleşmiş telefon var. Bu telefonu reddedin, listeden birinin erişimini kaldırın, sonra yeniden eşleyin.",
  ],
  pairOffline: [
    "This computer is not connected to the relay right now. Wait until the link shows Online, then try again.",
    "Bu bilgisayar şu an aktarıcıya bağlı değil. Bağlantı Çevrimiçi görünene kadar bekleyip yeniden deneyin.",
  ],
  pairDangerConfirmTitle: ["Let this phone approve dangerous actions by itself?", "Bu telefon tehlikeli işlemleri tek başına onaylayabilsin mi?"],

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
  cfElsewhere: ["The request from {device} was handled in another window.", "{device} isteği başka bir pencerede yanıtlandı."],
  cfFailed: ["Could not send your answer: {error}", "Yanıtınız iletilemedi: {error}"],
  cfPill: ["{device} is waiting for your OK to run a dangerous action.", "{device}, tehlikeli bir işlem için onayınızı bekliyor."],
  cfPillMore: ["{n} phone requests are waiting for your OK.", "{n} telefon isteği onayınızı bekliyor."],
  cfPillReview: ["Review", "İncele"],
  cfPillShort: ["Phone asks: dangerous action", "Telefon soruyor: tehlikeli işlem"],
  cfPillShortMore: ["{n} phone requests", "{n} telefon isteği"],
  cfBroken: [
    "A phone request is waiting, but it could not be shown. Try again, or open the Access page.",
    "Bir telefon isteği bekliyor ama gösterilemedi. Yeniden deneyin ya da Erişim sayfasını açın.",
  ],
  cfBrokenShort: ["Phone request waiting", "Telefon isteği bekliyor"],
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
  ev_method_denied: ["was refused: {method}", "isteği reddedildi: {method}"],
  m_chat: ["sending or changing chat messages", "sohbet mesajı gönderme ya da değiştirme"],
  m_approval: ["answering an approval", "bir onayı yanıtlama"],
  m_sessions: ["changing a chat", "bir sohbeti değiştirme"],
  m_files: ["changing a file", "bir dosyayı değiştirme"],
  m_ide: ["using the code editor", "kod düzenleyiciyi kullanma"],
  m_settings: ["changing settings", "ayarları değiştirme"],
  m_remote: ["changing remote access", "uzaktan erişimi değiştirme"],
  m_agents: ["changing agents", "ajanları değiştirme"],
  m_run: ["starting or stopping a run", "bir çalıştırmayı başlatma ya da durdurma"],
  m_other: ["an action this phone may not do", "bu telefonun yapamayacağı bir işlem"],
  ev_method_denied_plain: ["request refused", "istek reddedildi"],
  ev_rate_limited: ["too many requests, slowed down", "çok fazla istek, yavaşlatıldı"],
  ev_approval_resolved_remote: ["answered an approval", "bir onayı yanıtladı"],
  ev_approval_dangerous_remote: ["allowed a dangerous action without asking here", "tehlikeli bir işleme burada sormadan izin verdi"],
  ev_approval_needs_confirm: ["asked to allow a dangerous action (needed your OK here)", "tehlikeli bir işleme izin istedi (burada onayınız gerekti)"],
  ev_approval_confirmed: ["dangerous action: you allowed it here", "tehlikeli işlem: burada siz izin verdiniz"],
  ev_approval_declined: ["dangerous action: you declined it here", "tehlikeli işlem: burada siz reddettiniz"],
  ev_approval_confirm_expired: ["dangerous action: no answer in time, declined", "tehlikeli işlem: zamanında yanıt verilmedi, reddedildi"],
  ev_approval_confirm_closed: ["dangerous action: the request ended without an answer here", "tehlikeli işlem: istek burada yanıtlanmadan sona erdi"],
  ev_scope_changed: ["access level changed", "erişim düzeyi değişti"],
  ev_dangerous_allowed: ["may now approve dangerous actions without asking here", "artık tehlikeli işlemleri burada sormadan onaylayabilir"],
  ev_dangerous_blocked: ["dangerous actions need your OK here again", "tehlikeli işlemler yine burada onayınızı istiyor"],
  ev_paired: ["paired", "eşleşti"],
  ev_revoked: ["revoked", "erişimi kaldırıldı"],
  ev_other: ["{event}", "{event}"],

  // ---------------------------------------------------------------- errors (by stable code; never the server's English text)
  errGeneric: ["Something went wrong. Try again.", "Bir şeyler ters gitti. Yeniden deneyin."],
  errNotConnected: ["Polymind is not connected to its local service yet. Wait a moment and try again.", "Polymind henüz yerel hizmetine bağlı değil. Biraz bekleyip yeniden deneyin."],
  errUnavailable: [
    "Remote access cannot reach the relay right now. Check that the link is on and Online, then try again.",
    "Uzaktan erişim şu an aktarıcıya ulaşamıyor. Bağlantının açık ve Çevrimiçi olduğunu kontrol edip yeniden deneyin.",
  ],
  errNotSignedIn: ["You are signed out of remote access. Sign in again.", "Uzaktan erişimden çıkış yapılmış. Yeniden giriş yapın."],
  errDeviceGone: ["That phone is no longer paired. The list was refreshed.", "Bu telefon artık eşleşmiş değil. Liste yenilendi."],
  errPairingGone: ["This pairing is no longer active. Get a new code.", "Bu eşleşme artık etkin değil. Yeni kod alın."],
  errBadRequest: ["That was not accepted. Check what you entered and try again.", "Bu kabul edilmedi. Girdiğinizi kontrol edip yeniden deneyin."],
  errRelay: ["The relay reported a problem. Try again in a moment.", "Aktarıcı bir sorun bildirdi. Biraz sonra yeniden deneyin."],
  errRateLimited: ["Too many attempts. Wait a bit and try again.", "Çok fazla deneme. Biraz bekleyip yeniden deneyin."],
  errMailUnavailable: ["Email sign-in is not available right now. Use GitHub instead.", "E-postayla giriş şu an kullanılamıyor. Bunun yerine GitHub'ı kullanın."],
  errGithubUnavailable: ["GitHub sign-in is not set up on this relay. Use email instead.", "Bu aktarıcıda GitHub girişi kurulu değil. Bunun yerine e-postayı kullanın."],
  errUpstream: ["GitHub did not answer. Try again.", "GitHub yanıt vermedi. Yeniden deneyin."],
  errSuspended: ["This account is suspended.", "Bu hesap askıya alındı."],
  errDeviceRevoked: ["This computer was removed from the account. Sign out, then sign in again.", "Bu bilgisayar hesaptan kaldırıldı. Çıkış yapıp yeniden giriş yapın."],
  errStore: ["This computer could not save the change. Try again.", "Bu bilgisayar değişikliği kaydedemedi. Yeniden deneyin."],
  errTimeout: [
    "Polymind did not answer in time. Check the connection and try again.",
    "Polymind zamanında yanıt vermedi. Bağlantıyı kontrol edip yeniden deneyin.",
  ],
} as const satisfies Record<string, Entry>;

export type RemoteStringKey = keyof typeof S;

export function rs(key: RemoteStringKey, vars?: Record<string, string | number>): string {
  // A key built at runtime (`scope_${scope}`) for a value this build does not know: show the value, never throw.
  const entry = (S as Record<string, Entry | undefined>)[key];
  const cut = key.indexOf("_");
  let text: string = entry ? (getLocale() === "tr" ? entry[1] : entry[0]) : cut >= 0 ? key.slice(cut + 1) : key;
  if (vars) {
    for (const [name, value] of Object.entries(vars)) {
      text = text.split(`{${name}}`).join(String(value));
    }
  }
  return text;
}

export const REMOTE_STRINGS: Readonly<Record<RemoteStringKey, Entry>> = S;

const BY_CODE: Record<string, RemoteStringKey> = {
  REMOTE_UNAVAILABLE: "errUnavailable",
  REMOTE_NOT_SIGNED_IN: "errNotSignedIn",
  REMOTE_TERMS_REQUIRED: "siTerms",
  REMOTE_DEVICE_NOT_FOUND: "errDeviceGone",
  REMOTE_PAIRING_NOT_FOUND: "errPairingGone",
  REMOTE_LIMIT_REACHED: "pairLimit",
  REMOTE_CONFIRMATION_NOT_FOUND: "cfGone",
  REMOTE_BAD_REQUEST: "errBadRequest",
  REMOTE_RELAY_ERROR: "errRelay",
  REMOTE_RATE_LIMITED: "errRateLimited",
  REMOTE_TIMEOUT: "errTimeout",
};

/** The relay's own codes (`details.relayCode`), more precise than the `REMOTE_*` code they arrive with. */
const BY_RELAY_CODE: Record<string, RemoteStringKey> = {
  CODE_INVALID: "siCodeWrong",
  CODE_BURNED: "siExpired",
  AUTH_EXPIRED: "siExpired",
  AUTH_DENIED: "siDenied",
  RATE_LIMITED: "errRateLimited",
  MAIL_UNAVAILABLE: "errMailUnavailable",
  GITHUB_UNAVAILABLE: "errGithubUnavailable",
  UPSTREAM_ERROR: "errUpstream",
  ACCOUNT_SUSPENDED: "errSuspended",
  TERMS_REQUIRED: "siTerms",
  TERMS_VERSION_MISMATCH: "siTerms",
  DEVICE_REVOKED: "errDeviceRevoked",
  LIMIT_REACHED: "pairLimit",
  OFFER_INVALID: "errPairingGone",
};

/**
 * A failed remote call in the user's language. Only stable codes are read (`details.relayCode`, then `details.code`);
 * the server's English message never reaches the screen. `overrides` lets a caller say something more specific.
 */
export function remoteErrorText(error: unknown, overrides: Partial<Record<string, RemoteStringKey>> = {}): string {
  const relay = remoteRelayCode(error);
  const code = remoteErrorCode(error);
  const key = (relay ? (overrides[relay] ?? BY_RELAY_CODE[relay]) : undefined) ?? overrides[code] ?? BY_CODE[code];
  if (key) {
    return rs(key);
  }
  if (isDisconnectedError(error)) {
    return rs("errNotConnected");
  }
  return rs("errGeneric");
}

/** The link's last failure (`status.linkError`, a stable code) as a sentence. */
export function linkErrorText(code: string): string {
  switch (code) {
    case "REMOTE_LIMIT_REACHED":
    case "LIMIT_REACHED":
      return rs("linkErrLimit");
    case "DEVICE_REVOKED":
      return rs("linkErrRevoked");
    case "UNAUTHORIZED":
    case "REMOTE_NOT_SIGNED_IN":
      return rs("linkErrAuth");
    case "REPLACED":
      return rs("linkErrReplaced");
    case "REMOTE_TERMS_REQUIRED":
    case "TERMS_REQUIRED":
      return rs("siTerms");
    default:
      return rs("linkErrRetry");
  }
}

const METHOD_GROUPS: ReadonlyArray<readonly [RegExp, RemoteStringKey]> = [
  [/^polymind\.remote\./, "m_remote"],
  [/^polymind\.ide\.file\.|^files?\./, "m_files"],
  [/^polymind\.ide\./, "m_ide"],
  [/^(exec|plugin)?\.?approval\./, "m_approval"],
  [/^chat\./, "m_chat"],
  [/^sessions?\./, "m_sessions"],
  [/^agents?\./, "m_agents"],
  [/^(run|runs|cron|automation)\./, "m_run"],
  [/^(config|settings|polymind\.(secrets|settings|local|system))\./, "m_settings"],
];

/** What a refused method was about, in words (the raw id stays available as a tooltip). */
export function methodLabel(method: string): string {
  for (const [re, key] of METHOD_GROUPS) {
    if (re.test(method)) {
      return rs(key);
    }
  }
  return rs("m_other");
}

/** Words for an audit event, as a sentence tail: "<phone> <this>". */
export function auditEventText(event: string, method: string | null): string {
  switch (event) {
    case "connected":
      return rs("ev_connected");
    case "disconnected":
      return rs("ev_disconnected");
    case "method_denied":
      return method ? rs("ev_method_denied", { method: methodLabel(method) }) : rs("ev_method_denied_plain");
    case "rate_limited":
      return rs("ev_rate_limited");
    case "approval_resolved_remote":
      return rs("ev_approval_resolved_remote");
    case "approval_dangerous_remote":
      return rs("ev_approval_dangerous_remote");
    case "approval_needs_confirm":
      return rs("ev_approval_needs_confirm");
    case "approval_confirmed":
      return rs("ev_approval_confirmed");
    case "approval_declined":
      return rs("ev_approval_declined");
    case "approval_confirm_expired":
      return rs("ev_approval_confirm_expired");
    case "approval_confirm_closed":
      return rs("ev_approval_confirm_closed");
    case "scope_changed":
      return rs("ev_scope_changed");
    case "dangerous_allowed":
      return rs("ev_dangerous_allowed");
    case "dangerous_blocked":
      return rs("ev_dangerous_blocked");
    case "paired":
      return rs("ev_paired");
    case "revoked":
      return rs("ev_revoked");
    default:
      return rs("ev_other", { event });
  }
}

/** A short day ("22 Dec") in the language of the UI, used to tell phones with the same name apart. */
export function dayText(ms: number | null | undefined): string {
  if (!ms) {
    return "";
  }
  try {
    return new Date(ms).toLocaleDateString(getLocale() === "tr" ? "tr-TR" : undefined, { day: "numeric", month: "short" });
  } catch {
    return "";
  }
}

/** A time for "connected since": only the clock time when it is today, otherwise the date too. */
export function sinceText(ms: number, nowMs: number = Date.now()): string {
  const d = new Date(ms);
  const today = new Date(nowMs).toDateString() === d.toDateString();
  try {
    const locale = getLocale() === "tr" ? "tr-TR" : undefined;
    // "4:29 PM" like the other times on the card (no leading zero); Turkish keeps "16:29".
    return today ? d.toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" }) : dateText(ms);
  } catch {
    return "";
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
