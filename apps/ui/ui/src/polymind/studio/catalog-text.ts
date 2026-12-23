// POLYMIND: Turkish texts for the MCP marketplace. The catalog (catalog/mcp.json) is English only, so the Turkish
// one-liners, category names and form field labels live here, keyed by catalog id / slug / parameter name.
// English falls back to the catalog text itself; unknown ids, slugs and names fall back gracefully.

export type Lang = "en" | "tr";

/** One-line Turkish descriptions, keyed by catalog entry id. */
export const ENTRY_TR: Record<string, string> = {
  filesystem: "Seçtiğiniz klasörlerdeki dosyaları okur, arar ve düzenler.",
  "desktop-commander": "Terminal denetimi, dosya arama ve fark tabanlı düzenleme; bilgisayarınızın tamamında çalışır.",
  markitdown: "PDF, Word, Excel, PowerPoint, görsel ve ses dosyalarını Markdown'a çevirir (Microsoft). Paket ön sürüm olarak yayımlanıyor.",
  pandoc: "Belgeleri biçimler arasında dönüştürür (Markdown, HTML, DOCX, PDF, LaTeX...). Pandoc programının kurulu olması gerekir.",
  git: "Yerel bir Git deposunu inceler, farkları gösterir, commit atar ve dallarla çalışır.",
  github: "Resmi GitHub MCP sunucusu: depolar, issue'lar, pull request'ler, kod arama ve Actions (barındırılan).",
  gitlab: "GitLab projeleri, merge request'ler, issue'lar ve pipeline'lar.",
  docker: "Docker konteynerlerini, imajlarını, birimlerini ve ağlarını doğal dille yönetir.",
  kubernetes: "kubeconfig dosyanızı kullanarak Kubernetes kümelerini inceler ve yönetir.",
  serena: "Dil sunucuları üzerinden anlamsal kod zekâsı: semboller, referanslar ve güvenli düzenlemeler.",
  context7: "Güncel ve sürüme özel kütüphane belgelerini istemlere ekler.",
  deepwiki: "Herkese açık herhangi bir GitHub deposu hakkında yapay zekâ üretimi vikilerle soru sorun (barındırılan, anahtarsız).",
  figma: "Tasarımları koda dökebilmesi için ajana Figma dosyanızın yerleşimini ve stillerini verir.",
  blender: "Blender'ı (sahneler, nesneler, malzemeler) modelden yönetir. Blender eklentisinin açık olması gerekir.",
  everything: "MCP'nin her özelliğini deneyen örnek sunucu; kurulumunuzu denemek için kullanışlı.",
  supabase: "Resmi Supabase MCP (barındırılan): projeler, tablolar, SQL ve edge function'lar. Tek projeyle ve salt okunur kipiyle sınırlıdır.",
  playwright: "Erişilebilirlik görüntüleriyle tarayıcı otomasyonu (Microsoft).",
  "chrome-devtools": "Ajanın çalışan bir Chrome'da hata ayıklamasını ve profil çıkarmasını sağlar: ağ, konsol, performans izleri.",
  browsermcp: "Browser MCP eklentisi üzerinden, oturumları açık olan kendi Chrome'unuzu kullanır.",
  "browser-use": "Chrome'a karşı Python çalıştıran tek bir browser_exec aracıyla tarayıcıyı yönetir (browser-use projesi).",
  freefall: "Güvenlik kapısından geçerek çalışan sesli ve ekranlı bilgisayar kullanımı ajanı (macOS; Windows/Linux önizleme). Önce Freefall'ı kurun, sonra `freefall mcp` çalıştırın.",
  deskdive: "Rust ile yazılmış masaüstü denetim sunucusu: ekranı izler, işlem yapar, işaret koyar. Önce deskdive programını kurun.",
  "open-skydive": "Açık kaynaklı, Skydive tarzı masaüstü ajan köprüsü. npm ci çalıştırılmış bir kopya gerekir.",
  duckduckgo: "Web araması ve sayfa getirme; API anahtarı gerekmez.",
  searxng: "Kendi SearXNG sunucunuz üzerinden özel meta arama.",
  "brave-search": "Web, yerel ve haber araması. Brave Search API anahtarı gerekir; Brave artık kayıt olurken kart istiyor.",
  exa: "Nöral web ve kod araması (barındırılan). Anahtarsız düşük hız sınırıyla çalışır; daha fazlası için API anahtarı ekleyin.",
  tavily: "Ajanlar için geliştirilmiş arama ve içerik ayıklama (barındırılan). Tavily API anahtarı gerekir.",
  fetch: "Bir adresi getirir ve model için temiz Markdown olarak döndürür.",
  crawl4ai: "Yerel bir Crawl4AI Docker konteyneriyle web sayfalarını tarar ve içeriğini ayıklar (çalıştırın: docker run -p 11235:11235 unclecode/crawl4ai).",
  firecrawl: "Barındırılan hizmet yerine kendi barındırdığınız Firecrawl API'sine bağlanan Firecrawl MCP.",
  memory: "Yerel bir dosyada tutulan kalıcı bilgi grafiği belleği.",
  "basic-memory": "Yerel öncelikli bilgi tabanı: Obsidian'da da açabileceğiniz Markdown notları.",
  "sequential-thinking": "Düzeltme ve dallanma destekli, adım adım yapılandırılmış akıl yürütme.",
  postgres: "İndeks ayarı, sağlık kontrolleri ve güvenli salt okunur kipiyle Postgres erişimi.",
  duckdb: "Yerel dosyalar (CSV, Parquet, JSON) ile DuckDB ve SQLite veritabanları üzerinde analitik SQL (MotherDuck sunucusu).",
  redis: "Anahtar-değer, JSON ve arama işlemleri için resmi Redis MCP sunucusu.",
  mongodb: "Koleksiyonlar ve toplulaştırmalar için resmi MongoDB MCP sunucusu.",
  obsidian: "Local REST API eklentisi üzerinden Obsidian kasanızı okur ve arar.",
  notion: "Sayfalar ve veritabanları için resmi Notion MCP sunucusu.",
  slack: "Slack'te kanalları ve konuşmaları okur, arar, mesaj gönderir (kullanıcı jetonuyla; çalışma alanı uygulaması onayı gerekmez).",
  "google-workspace": "Kendi Google OAuth istemcinizle Gmail, Drive, Docs, Sheets, Takvim ve daha fazlası.",
  "youtube-transcript": "YouTube videolarının dökümünü getirir.",
  time: "Geçerli saat ve saat dilimi dönüştürme.",
  arxiv: "arXiv'deki makaleleri arar ve okur.",
  huggingface: "Hugging Face Hub'da model, veri kümesi ve Space arar (barındırılan).",
  "polymind-self": "Polymind'in model havuzunu başka araçlardan kullanın: list_models, ask_model, council. Önce ağ geçidi MCP sunucusunu açın.",
  "windows-mcp": "Windows masaüstünü yönetir: arayüz durumunu görür, tıklar, yazar, PowerShell çalıştırır, uygulama açar. Yalnızca Windows.",
  linear: "Linear issue'ları, projeleri ve yorumları (barındırılan, resmi).",
  "microsoft-learn": "Resmi Microsoft ve Azure belgelerinde arar, sayfaları getirir (barındırılan, anahtarsız).",
  "aws-documentation": "AWS belge sayfalarını arar ve okur (AWS Labs).",
  "microsoft-365": "Kendi Azure uygulama kaydınızla Microsoft Graph üzerinden Outlook, Takvim (Teams toplantıları) ve daha fazlası. Salt okunur, yalnızca takvim araçları. Cihaz koduyla bir kez oturum açın: npx @softeria/ms-365-mcp-server@0.207.1 --login",
  wikipedia: "Vikipedi'de arar; makaleleri, özetleri ve ilgili konuları okur.",
};

const CATEGORY: Record<string, { en: string; tr: string }> = {
  search: { en: "Search", tr: "Arama" },
  dev: { en: "Development", tr: "Geliştirme" },
  data: { en: "Data", tr: "Veri" },
  productivity: { en: "Productivity", tr: "Üretkenlik" },
  docs: { en: "Documentation", tr: "Belgeler" },
  browser: { en: "Browser", tr: "Tarayıcı" },
  "computer-use": { en: "Computer use", tr: "Bilgisayar kullanımı" },
  files: { en: "Files", tr: "Dosyalar" },
  media: { en: "Media", tr: "Medya" },
  memory: { en: "Memory", tr: "Bellek" },
  ai: { en: "AI", tr: "Yapay zekâ" },
  reasoning: { en: "Reasoning", tr: "Akıl yürütme" },
};

function capitalise(word: string): string {
  return word ? word[0]!.toUpperCase() + word.slice(1) : word;
}

/** "computer-use" -> "Bilgisayar kullanımı" / "Computer use". Unknown slugs become a readable phrase. */
export function categoryLabel(slug: string, lang: Lang): string {
  const hit = CATEGORY[slug];
  if (hit) {
    return hit[lang];
  }
  return capitalise(slug.replace(/[-_]+/gu, " ").trim());
}

/** Generic phrases in a catalog entry's "replaces" text; product names stay as they are. */
const REPLACES_TR: Record<string, string> = {
  "hosted search APIs": "barındırılan arama API'leri",
  "Cloud memory services": "Bulut bellek hizmetleri",
};

/** "Perplexity / hosted search APIs" -> "Perplexity / barındırılan arama API'leri" in the Turkish UI. */
export function replacesLabel(text: string, lang: Lang): string {
  if (lang !== "tr") {
    return text;
  }
  return text
    .split(" / ")
    .map((part) => REPLACES_TR[part.trim()] ?? part)
    .join(" / ");
}

/** English notes in brackets after catalog names ("Freefall (computer use)"), in Turkish. */
const NAME_NOTE_TR: Record<string, string> = {
  "test server": "test sunucusu",
  "computer use": "bilgisayar kullanımı",
};

/** The name shown for a catalog entry: the product name stays, a known note in brackets is translated. */
export function entryName(name: string, lang: Lang): string {
  if (lang !== "tr") {
    return name;
  }
  return name.replace(/\(([^()]+)\)\s*$/, (whole, note: string) => {
    const tr = NAME_NOTE_TR[note.trim().toLowerCase()];
    return tr ? `(${tr})` : whole;
  });
}

/** The description shown for a catalog entry: Turkish one-liner when there is one, else the catalog text. */
export function entryDescription(entry: { id: string; description: string }, lang: Lang): string {
  return (lang === "tr" ? ENTRY_TR[entry.id] : undefined) ?? entry.description;
}

type ParamText = { en: string; tr: string; hintEn?: string; hintTr: string };

const PARAMS: Record<string, ParamText> = {
  ROOT_DIR: { en: "Folder", tr: "Klasör", hintEn: "The folder this server may read and change", hintTr: "Sunucunun okuyup değiştirebileceği klasör" },
  REPO_PATH: { en: "Git repository", tr: "Git deposu", hintEn: "Folder of the Git repository", hintTr: "Git deposunun klasörü" },
  PROJECT_DIR: { en: "Project folder", tr: "Proje klasörü", hintEn: "Project folder to analyse", hintTr: "İncelenecek proje klasörü" },
  OPEN_SKYDIVE_DIR: { en: "open-skydive folder", tr: "open-skydive klasörü", hintTr: "open-skydive kopyanızın bulunduğu klasör" },
  MEMORY_FILE_PATH: { en: "Memory file", tr: "Bellek dosyası", hintTr: "Bellek grafiğinin yazılacağı JSON dosyası" },
  GITHUB_TOKEN: { en: "GitHub access token", tr: "GitHub erişim jetonu", hintTr: "GitHub kişisel erişim jetonu (github.com/settings/tokens)" },
  GITLAB_TOKEN: { en: "GitLab access token", tr: "GitLab erişim jetonu", hintTr: "GitLab kişisel erişim jetonu" },
  GITLAB_API_URL: { en: "GitLab API address", tr: "GitLab API adresi", hintTr: "Kendi barındırdığınız GitLab için API adresi, örn. https://gitlab.example.com/api/v4" },
  FIGMA_API_KEY: { en: "Figma access token", tr: "Figma erişim jetonu", hintTr: "Figma kişisel erişim jetonu (Figma > Settings > Security)" },
  SUPABASE_ACCESS_TOKEN: { en: "Supabase access token", tr: "Supabase erişim jetonu", hintTr: "Supabase kişisel erişim jetonu (supabase.com/dashboard/account/tokens)" },
  SUPABASE_PROJECT_REF: { en: "Supabase project reference", tr: "Supabase proje kimliği", hintTr: "Proje kimliği (Project settings > General)" },
  SEARXNG_URL: { en: "SearXNG address", tr: "SearXNG adresi", hintTr: "SearXNG sunucunuzun temel adresi, örn. http://localhost:8080" },
  BRAVE_API_KEY: { en: "Brave Search API key", tr: "Brave Search API anahtarı", hintTr: "Brave Search API anahtarı (brave.com/search/api)" },
  EXA_API_KEY: { en: "Exa API key", tr: "Exa API anahtarı", hintTr: "Exa API anahtarı (dashboard.exa.ai/api-keys)" },
  TAVILY_API_KEY: { en: "Tavily API key", tr: "Tavily API anahtarı", hintTr: "Tavily API anahtarı (app.tavily.com)" },
  FIRECRAWL_API_URL: { en: "Firecrawl address", tr: "Firecrawl adresi", hintTr: "Kendi barındırdığınız Firecrawl'ın adresi, örn. http://localhost:3002" },
  FIRECRAWL_API_KEY: { en: "Firecrawl API key", tr: "Firecrawl API anahtarı", hintTr: "Sunucunuz istiyorsa API anahtarı" },
  DATABASE_URI: { en: "Database address", tr: "Veritabanı adresi", hintTr: "Bağlantı adresi: postgresql://kullanici:parola@sunucu:5432/veritabani" },
  REDIS_URL: { en: "Redis address", tr: "Redis adresi", hintTr: "örn. redis://127.0.0.1:6379/0" },
  MONGODB_URI: { en: "MongoDB address", tr: "MongoDB adresi", hintTr: "örn. mongodb://localhost:27017" },
  OBSIDIAN_API_KEY: { en: "Obsidian API key", tr: "Obsidian API anahtarı", hintTr: "Obsidian Local REST API eklentisinin verdiği anahtar" },
  NOTION_TOKEN: { en: "Notion token", tr: "Notion jetonu", hintTr: "Notion entegrasyon jetonu (notion.so/profile/integrations)" },
  SLACK_USER_TOKEN: { en: "Slack user token", tr: "Slack kullanıcı jetonu", hintTr: "Slack kullanıcı OAuth jetonu (xoxp-...)" },
  GOOGLE_CLIENT_ID: { en: "Google client ID", tr: "Google istemci kimliği", hintTr: "Google Cloud OAuth istemci kimliği" },
  GOOGLE_CLIENT_SECRET: { en: "Google client secret", tr: "Google istemci sırrı", hintTr: "Google Cloud OAuth istemci sırrı" },
  MS365_CLIENT_ID: { en: "Azure app (client) ID", tr: "Azure uygulama (istemci) kimliği", hintTr: "Azure portalında kendi uygulama kaydınızın Application (client) ID değeri" },
  MS365_TENANT_ID: { en: "Tenant ID", tr: "Kiracı (tenant) kimliği", hintEn: "Leave empty for work and school accounts; use consumers for a personal Outlook.com account", hintTr: "İş/okul hesapları için boş bırakın; kişisel Outlook.com hesabı için consumers yazın" },
  HF_TOKEN: { en: "Hugging Face token", tr: "Hugging Face jetonu", hintTr: "Hugging Face erişim jetonu (huggingface.co/settings/tokens)" },
  LINEAR_API_KEY: { en: "Linear API key", tr: "Linear API anahtarı", hintTr: "Linear kişisel API anahtarı (Linear > Settings > Security & access)" },
};

const WORDS: Record<string, { en: string; tr: string }> = {
  dir: { en: "folder", tr: "klasör" },
  path: { en: "path", tr: "yol" },
  file: { en: "file", tr: "dosya" },
  url: { en: "address", tr: "adres" },
  uri: { en: "address", tr: "adres" },
  key: { en: "key", tr: "anahtar" },
  token: { en: "token", tr: "jeton" },
  secret: { en: "secret", tr: "sır" },
  id: { en: "ID", tr: "kimlik" },
  ref: { en: "reference", tr: "kimlik" },
  api: { en: "API", tr: "API" },
  project: { en: "project", tr: "proje" },
  repo: { en: "repository", tr: "depo" },
  root: { en: "root", tr: "kök" },
  client: { en: "client", tr: "istemci" },
};

/** Form label for a parameter: the catalog's own label if it has one, else a friendly name for ROOT_DIR-style keys. */
export function paramLabel(param: { name: string; label?: string | null }, lang: Lang): string {
  if (param.label) {
    return param.label;
  }
  const hit = PARAMS[param.name];
  if (hit) {
    return hit[lang];
  }
  const words = param.name
    .split(/[_\s.-]+/u)
    .filter(Boolean)
    .map((w) => {
      const known = WORDS[w.toLowerCase()];
      return known ? known[lang] : w.toLowerCase();
    });
  return capitalise(words.join(" ")) || param.name;
}

/** Helper text for a parameter: Turkish text in the Turkish UI, else the catalog text without its "(optional)" prefix. */
export function paramHint(param: { name: string; description: string }, lang: Lang): string {
  const hit = PARAMS[param.name];
  if (lang === "tr" && hit) {
    return hit.hintTr;
  }
  if (lang === "en" && hit?.hintEn) {
    return hit.hintEn;
  }
  return param.description.replace(/^\(optional\)\s*/iu, "");
}
