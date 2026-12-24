// POLYMIND: Skills & plugins page strings (EN + TR). Read through `tl()`, which follows the UI locale reactively and falls
// back to English for locales other than Turkish. The route title/subtitle used by the sidebar live in the regular
// catalogs (tabs.skillPacks / subtitles.skillPacks).
import { getLocale } from "../../lib/reactive/i18n.ts";

type Entry = readonly [en: string, tr: string];

const S = {
  unavailable: ["Skills and plugins are not available on this gateway.", "Beceri ve eklentiler bu ağ geçidinde kullanılamıyor."],
  loading: ["Loading skills…", "Beceriler yükleniyor…"],
  retry: ["Retry", "Yeniden dene"],
  refresh: ["Refresh", "Yenile"],
  close: ["Close", "Kapat"],
  notConnected: ["Connecting to Polymind…", "Polymind'e bağlanılıyor…"],
  connecting: [
    "Connecting to Polymind… Skills and plugins show again when the connection is back.",
    "Polymind'e bağlanılıyor… Bağlantı gelince beceriler ve eklentiler yeniden görünür.",
  ],
  intro: [
    "Skills are folders with a SKILL.md that teach the agent a task; plugins bundle skills, slash commands and MCP servers. Only a skill's name and description are sent to the model: the full text is loaded when it is needed. Nothing in a plugin is ever run when you install it.",
    "Beceriler, ajana bir işi öğreten ve SKILL.md içeren klasörlerdir; eklentiler beceri, slash komutu ve MCP sunucularını bir arada getirir. Modele yalnızca becerinin adı ve açıklaması gönderilir, tam metin gerektiğinde yüklenir. Bir eklentideki hiçbir şey kurulurken çalıştırılmaz.",
  ],
  // import
  impTitle: ["Import", "İçe aktar"],
  impDesc: [
    "From a folder on this computer, or a git URL (https:// or owner/repo on GitHub). A plugin, a single skill, or a marketplace.",
    "Bu bilgisayardaki bir klasörden ya da git adresinden (https:// veya GitHub'da kullanıcı/depo). Bir eklenti, tek bir beceri ya da bir pazar yeri olabilir.",
  ],
  impPlaceholder: ["https://github.com/owner/repo   or   ~/skills/my-skill", "https://github.com/kullanici/depo   veya   ~/skills/becerim"],
  impButton: ["Import", "İçe aktar"],
  impBusy: ["Importing…", "İçe aktarılıyor…"],
  impOnlyHttps: [
    "Only https:// git links (or owner/repo for GitHub) can be imported. For a folder, paste its path.",
    "Yalnızca https:// git adresleri (veya GitHub için kullanici/depo) içe aktarılabilir. Bir klasör için yolunu yapıştırın.",
  ],
  impDone: ["Installed {name}: {what}.", "{name} kuruldu: {what}."],
  impMarket: ["Added the marketplace {name} with {n} plugins.", "{name} pazar yeri {n} eklentiyle eklendi."],
  impMcpOne: [
    "It includes 1 MCP server ({list}). It is not started: review it under MCP servers first.",
    "1 MCP sunucusu içeriyor ({list}). Başlatılmadı: önce MCP sunucuları bölümünden gözden geçirin.",
  ],
  impMcp: [
    "It includes {n} MCP servers ({list}). They are not started: review them under MCP servers first.",
    "{n} MCP sunucusu içeriyor ({list}). Başlatılmadılar: önce MCP sunucuları bölümünden gözden geçirin.",
  ],
  impHooks: ["Hooks in this plugin are ignored; Polymind never runs them.", "Bu eklentideki kancalar (hooks) yok sayılır, Polymind bunları hiç çalıştırmaz."],
  // confirm before installing
  cfTitle: ["Install {name}?", "{name} kurulsun mu?"],
  cfLead: ["This copies the plugin into Polymind. Nothing in it runs during installation.", "Eklenti Polymind'e kopyalanır. Kurulum sırasında içindeki hiçbir şey çalıştırılmaz."],
  cfName: ["Name", "Ad"],
  cfSource: ["Source", "Kaynak"],
  cfSourceGit: ["downloaded from {url}", "{url} adresinden indirilir"],
  cfSourceBundled: ["bundled catalog: {name}", "uygulamayla gelen katalog: {name}"],
  cfSourceAdded: ["copied from the marketplace you added: {name}", "eklediğiniz pazar yerinden kopyalanır: {name}"],
  cfImportGithub: [
    "This looks like a GitHub repository: Polymind will download {url}. For a folder on this computer, enter its full path (starting with / or ~).",
    "Bu bir GitHub deposuna benziyor: Polymind {url} adresinden indirir. Bu bilgisayardaki bir klasör için tam yolunu girin (/ ya da ~ ile başlayan).",
  ],
  cfAdds: ["Adds", "Ekler"],
  cfAddsUnknown: ["The contents are shown after installing.", "İçeriği kurulumdan sonra görünür."],
  cfMcp: ["MCP servers (stay off until you approve each): {list}", "MCP sunucuları (siz tek tek onaylayana kadar kapalı kalır): {list}"],
  cfLicense: ["License: {l}", "Lisans: {l}"],
  cfImportTitle: ["Import from this source?", "Bu kaynaktan içe aktarılsın mı?"],
  cfImportLead: ["Polymind copies a plugin, skill or marketplace from here. Hooks and MCP servers do not start on their own.", "Polymind buradan bir eklenti, beceri ya da pazar yeri kopyalar. Kancalar ve MCP sunucuları kendiliğinden başlamaz."],
  // installed
  instTitle: ["Installed plugins", "Kurulu eklentiler"],
  instDesc: ["Switch a plugin off to hide all its skills and commands without deleting it.", "Bir eklentiyi kapatınca tüm becerileri ve komutları silinmeden gizlenir."],
  instEmpty: ["No plugins installed yet. Pick some from the catalog below.", "Henüz eklenti kurulu değil. Aşağıdaki katalogdan seçin."],
  skillsOne: ["1 skill", "1 beceri"],
  skillsMany: ["{n} skills", "{n} beceri"],
  commandsOne: ["1 command", "1 komut"],
  commandsMany: ["{n} commands", "{n} komut"],
  mcpOne: ["1 MCP server", "1 MCP sunucusu"],
  mcpMany: ["{n} MCP servers", "{n} MCP sunucusu"],
  sourceCatalog: ["from the catalog", "katalogdan"],
  sourceFolder: ["from a folder", "klasörden"],
  sourceGit: ["from git", "git'ten"],
  uninstall: ["Remove", "Kaldır"],
  uninstallConfirm: ["Remove {name}? Its skills and commands disappear.", "{name} kaldırılsın mı? Becerileri ve komutları kaybolur."],
  uninstallServers: [
    "Also remove the MCP servers imported from it, with every approval given to their tools: {list}",
    "Ondan içe aktarılan MCP sunucularını, araçlarına verilen tüm onaylarla birlikte kaldır: {list}",
  ],
  serversLeft: ["These MCP servers stay and can still run: {list}. You can remove them in Studio.", "Şu MCP sunucuları kalıyor ve çalışmaya devam edebilir: {list}. Onları Stüdyo'dan kaldırabilirsiniz."],
  serversNotRemoved: [
    "These MCP servers could not be removed. They stay and can still run: {list}. Try removing them in Studio.",
    "Şu MCP sunucuları kaldırılamadı; kalıyorlar ve çalışmaya devam edebilirler: {list}. Onları Stüdyo'dan kaldırmayı deneyin.",
  ],
  replaceTitle: ["Replace the installed plugin?", "Kurulu eklentinin yerine geçsin mi?"],
  replaceMessage: [
    "A plugin named {name} is already installed from another source. Replacing it deletes its skills and commands and installs the new ones. MCP servers imported from it stay.",
    "{name} adında bir eklenti başka bir kaynaktan zaten kurulu. Yerine geçirilirse becerileri ve komutları silinir, yenileri kurulur. Ondan içe aktarılan MCP sunucuları kalır.",
  ],
  replaceMessageUnnamed: [
    "A plugin with this name is already installed from another source. Replacing it deletes its skills and commands and installs the new ones. MCP servers imported from it stay.",
    "Bu adda bir eklenti başka bir kaynaktan zaten kurulu. Yerine geçirilirse becerileri ve komutları silinir, yenileri kurulur. Ondan içe aktarılan MCP sunucuları kalır.",
  ],
  replaceButton: ["Replace", "Değiştir"],
  removed: ["Removed {name}.", "{name} kaldırıldı."],
  enabled: ["On", "Açık"],
  disabled: ["Off", "Kapalı"],
  mcpReview: ["MCP servers…", "MCP sunucuları…"],
  mcpShowsSecrets: ["Passwords and keys are shown in full on this screen, so you see exactly what will run. The server list hides them.", "Parolalar ve anahtarlar bu ekranda tam gösterilir; böylece neyin çalışacağını aynen görürsünüz. Sunucu listesi onları gizler."],
  mcpTitle: ["MCP servers of {name}", "{name} MCP sunucuları"],
  mcpIntro: [
    "Opening this list starts nothing. Tick the ones you trust: each is saved with exactly the command or address shown, and runs with this computer's permissions. A server marked as saved switched off starts only when you switch it on; the others start as soon as you import them.",
    "Bu listeyi açmak hiçbir şeyi başlatmaz. Güvendiklerinizi işaretleyin: her biri tam olarak gösterilen komut ya da adresle kaydedilir ve bu bilgisayarın yetkileriyle çalışır. Kapalı olarak kaydedileceği belirtilen sunucu ancak siz açınca başlar; diğerleri içe aktarır aktarmaz başlar.",
  ],
  mcpExists: ["already exists, will not be replaced", "zaten var, değiştirilmeyecek"],
  mcpImported: ["imported", "içe aktarıldı"],
  mcpProblem: ["cannot be used as is: {why}", "olduğu gibi kullanılamaz: {why}"],
  mcpNeedsSetup: ["Fill in the address in the plugin's .mcp.json first (it ships empty).", "Önce eklentinin .mcp.json dosyasında adresi doldurun (boş geliyor)."],
  mcpEnv: ["Sets these environment variables:", "Şu ortam değişkenlerini ayarlar:"],
  mcpHeaders: ["Sends these headers:", "Şu üst bilgileri gönderir:"],
  mcpConnects: ["Connects to {url}", "{url} adresine bağlanır"],
  mcpMissing: ["“{cmd}” was not found on this computer. Install it first or the server will fail to start.", "“{cmd}” bu bilgisayarda bulunamadı. Önce kurun, aksi halde sunucu başlamaz."],
  mcpTimeout: ["Time limit for each call: {n} seconds", "Her çağrı için süre sınırı: {n} saniye"],
  mcpSettingsIgnored: ["These settings are not used: {names}.", "Şu ayarlar kullanılmaz: {names}."],
  mcpAutoIgnored: ["Not taken over: automatic approval for {tools}. You approve tools yourself.", "Alınmadı: {tools} için otomatik onay. Araçları siz onaylarsınız."],
  mcpChanged: ["The plugin's file changed since you opened this list. Review the servers again.", "Bu listeyi açtığınızdan beri eklentinin dosyası değişti. Sunucuları yeniden inceleyin."],
  mcpResultOne: ["1 server added.", "1 sunucu eklendi."],
  mcpResult: ["{n} servers added.", "{n} sunucu eklendi."],
  // catalog
  catTitle: ["Catalog", "Katalog"],
  catDesc: ["Bundled collections and the marketplaces you add. Only what you install is used.", "Uygulamayla gelen koleksiyonlar ve eklediğiniz pazar yerleri. Yalnızca kurduklarınız kullanılır."],
  catSearch: ["Search plugins", "Eklenti ara"],
  catInstall: ["Install", "Kur"],
  catInstalling: ["Installing…", "Kuruluyor…"],
  catInstalled: ["Installed", "Kurulu"],
  catRemote: ["Downloads from git", "git'ten indirilir"],
  catUnavailable: ["Not available", "Kullanılamıyor"],
  catMore: ["Show {n} more", "{n} tane daha göster"],
  catNone: ["Nothing matches.", "Eşleşen yok."],
  catEmpty: ["No bundled catalog was found next to the app.", "Uygulamanın yanında paketli katalog bulunamadı."],
  fromBundled: ["Bundled", "Uygulamayla gelir"],
  // marketplaces
  mkTitle: ["Marketplaces", "Pazar yerleri"],
  mkDesc: ["A marketplace is a git repository or folder with .claude-plugin/marketplace.json listing plugins.", "Pazar yeri, eklentileri listeleyen .claude-plugin/marketplace.json içeren bir git deposu ya da klasördür."],
  mkRemove: ["Remove", "Kaldır"],
  mkRemoveTitle: ["Remove the marketplace {name}?", "{name} pazar yeri kaldırılsın mı?"],
  mkRemoveConfirm: [
    "Its plugins leave the catalog. Plugins you already installed from it stay installed.",
    "Eklentileri katalogdan çıkar. Ondan daha önce kurduğunuz eklentiler kurulu kalır.",
  ],
  mkRemoved: ["Removed the marketplace {name}.", "{name} pazar yeri kaldırıldı."],
  originGit: ["git", "git"],
  originFolder: ["folder", "klasör"],
  mkPluginsOne: ["1 plugin", "1 eklenti"],
  mkPlugins: ["{n} plugins", "{n} eklenti"],
  mkBundled: ["Bundled", "Uygulamayla gelir"],
  // folders
  dirsTitle: ["Where skills live", "Becerilerin yeri"],
  dirsDesc: [
    "The agent also reads .polymind/skills, .claude/skills and .agents/skills in the open project, and ~/.polymind/skills, ~/.claude/skills and ~/.agents/skills.",
    "Ajan ayrıca açık projedeki .polymind/skills, .claude/skills, .agents/skills klasörlerini ve ~/.polymind/skills, ~/.claude/skills, ~/.agents/skills klasörlerini okur.",
  ],
  dirPlugins: ["Installed plugins", "Kurulu eklentiler"],
  dirUser: ["Your skills", "Kendi becerileriniz"],
  dirBundled: ["Bundled catalog", "Paketli katalog"],
  skillTotal: ["{n} skills available to the agent", "Ajanın kullanabildiği {n} beceri"],
  skillTotalOne: ["1 skill available to the agent", "Ajanın kullanabildiği 1 beceri"],
  // skills outside plugins
  ownTitle: ["Your skills", "Kendi becerileriniz"],
  ownDesc: [
    "Skills found in your skill folders and in the open project. Switch one off to hide it from the agent.",
    "Beceri klasörlerinizde ve açık projede bulunan beceriler. Ajandan gizlemek için kapatın.",
  ],
  ownSource: ["from {where}", "kaynak: {where}"],
  whereUser: ["your skill folder", "beceri klasörünüz"],
  whereProject: ["this project", "bu proje"],
  whereCompat: ["another app's skill folder", "başka bir uygulamanın beceri klasörü"],
  whereBundled: ["the bundled catalog", "uygulamayla gelen katalog"],
  // errors
  errFolderNotFound: ["That folder was not found. Check the path (a path that starts with ~ means your home folder).", "Klasör bulunamadı. Yolu kontrol edin (~ ile başlayan yol ana klasörünüz demektir)."],
  errNotMarketplace: ["This is not a marketplace: it has no .claude-plugin/marketplace.json. To install a single plugin, use Import above.", "Bu bir pazar yeri değil: .claude-plugin/marketplace.json dosyası yok. Tek bir eklenti kurmak için yukarıdaki İçe aktar'ı kullanın."],
  errGitMissing: ["Git is not installed on this computer. Install git to import from a link, or import a folder instead.", "Bu bilgisayarda git kurulu değil. Bağlantıdan içe aktarmak için git kurun ya da bir klasörden içe aktarın."],
  errGitFailed: ["Could not download the repository. Check the address and your internet connection.", "Depo indirilemedi. Adresi ve internet bağlantınızı kontrol edin."],
  errGitTimeout: ["Downloading the repository took too long. Try again later.", "Depoyu indirmek çok uzun sürdü. Daha sonra yeniden deneyin."],
  errNoContent: ["No skills (SKILL.md), commands or MCP servers were found in this folder.", "Bu klasörde beceri (SKILL.md), komut ya da MCP sunucusu bulunamadı."],
  errNameTaken: ["A plugin with this name is already installed from another source. Remove it first.", "Bu adda bir eklenti başka bir kaynaktan zaten kurulu. Önce onu kaldırın."],
  errNameTooLong: ["A file or folder name in this package is too long for this computer.", "Bu paketteki bir dosya ya da klasör adı bu bilgisayar için çok uzun."],
  errBusy: ["A file Polymind needed was missing. If another install was running, wait for it to finish and try again.", "Polymind'in ihtiyaç duyduğu bir dosya eksikti. Başka bir kurulum sürüyorsa bitmesini bekleyip yeniden deneyin."],
  errOther: ["Failed: {message}", "Başarısız: {message}"],
} as const satisfies Record<string, Entry>;

export type SkillStringKey = keyof typeof S;

export function tl(key: SkillStringKey, params?: Record<string, string | number>): string {
  const entry: Entry = S[key];
  const text = getLocale() === "tr" ? entry[1] : entry[0];
  return params ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? `{${k}}`)) : text;
}
