// POLYMIND: Turkish one-liners for the catalog providers (description and free-tier note), keyed by provider id.
// The server sends the English text; Turkish UIs look it up here and fall back to the English text for ids that are
// not listed (custom endpoints). A cheap guard drops leftover developer notes.
import { getLocale } from "../../lib/reactive/i18n.ts";
import { joinSentences } from "./logic.ts";

type Pair = readonly [description: string, notes?: string];

const TR: Record<string, Pair> = {
  nvidia: ["NVIDIA Developer hesabıyla prototip için barındırılan modeller.", "Değerlendirme içindir; sınırlar modele göre değişir."],
  groq: ["Çok hızlı çıkarım.", "Sınırlar modele göre değişir; Groq konsolundan bakın."],
  cerebras: ["Cerebras API anahtarıyla çok hızlı çıkarım.", "Hesap koşullarını ve sınırları Cerebras belirler; Cerebras konsolundan bakın."],
  sambanova: ["Hızlı açık model çıkarımı.", "Yalnızca birkaç model var ve günlük sınırlar düşük."],
  gemini: ["AI Studio anahtarıyla Google Gemini modelleri.", "Hesap ayarlarınıza bağlı olarak Google istemleri ürünlerini geliştirmek için kullanabilir."],
  openrouter: ["Tek anahtarla yüzlerce model.", "(free) işaretli modeller: dakikada yaklaşık 20, günde 50 istek. Bu küme zamanla değişir; bu uç noktaların bazıları istemleri kaydedebilir."],
  mistral: ["Mistral modelleri.", "API erişimi Mistral hesabınıza bağlıdır; Mistral konsolundan bakın."],
  cloudflare: ["Cloudflare GPU'larında açık modeller.", "Günlük kullanım hakkı her gün yenilenir; bitince istekler durur. Adresteki {account_id} yerine kendi hesap kimliğinizi yazın."],
  huggingface: ["Birçok çıkarım sağlayıcısı için tek yönlendirici.", "Kullanım sınırları Hugging Face hesabınıza bağlıdır."],
  together: ["Açık model çıkarımı.", "API anahtarı oluşturabilmek için Together AI hesabınızın kurulmuş olması gerekir."],
  cohere: ["Cohere API anahtarıyla Command modelleri.", "Değerlendirme anahtarları: dakikada yaklaşık 20 istek, ayda 1.000 çağrı; ticari olmayan kullanım içindir."],
  chutes: ["Merkeziyetsiz GPU çıkarımı."],
  pollinations: ["Hızlı denemeler için anahtarsız metin uç noktası.", "Anonim erişim tek modelle sınırlıdır ve değişebilir ya da kalkabilir."],
  llm7: ["Açık modellere anahtarsız erişim. LLM7'den alınan bir belirteç sınırları yükseltir.", "En iyi çaba: anonim erişim kısıtlanabilir ya da kaldırılabilir."],
  ovh: ["Anahtar gerektirmeden kullanabileceğiniz, Avrupa'da barındırılan açık modeller.", "Anahtarsız: model başına dakikada yaklaşık 2 istek. Araç çağırma çalışır."],
  scaleway: ["Avrupa'da barındırılan açık modeller.", "IAM gizli anahtarı gerekir."],
  nebius: ["Açık model çıkarımı (eski adıyla AI Studio).", "Anahtarın çalışması için Nebius'ta hesap kurulumu gerekir."],
  novita: ["Açık model çıkarımı."],
  hyperbolic: ["GPU pazar yeri üzerinden çıkarım."],
  fireworks: ["Hızlı açık model çıkarımı. Fireworks hesabınız tam kurulana kadar istekler dakikada yaklaşık 10 ile sınırlıdır."],
  openai: ["OpenAI GPT modelleri. OpenAI'dan API anahtarı."],
  anthropic: ["Anthropic Claude modelleri. Anthropic'ten API anahtarı."],
  deepseek: ["DeepSeek modelleri. DeepSeek'ten API anahtarı."],
  xai: ["xAI Grok modelleri. xAI'dan API anahtarı."],
  moonshot: ["Moonshot Kimi modelleri. Moonshot'tan API anahtarı."],
  qwen: ["Alibaba Model Studio üzerinde Qwen modelleri (Singapur bölgesi).", "Kullanım sınırları Model Studio'da model başına belirlenir."],
  zhipu: ["Zhipu AI'ın GLM modelleri.", "Flash modellerinin eşzamanlılık sınırları belgelenmemiştir."],
  minimax: ["MiniMax M serisi modeller. MiniMax'tan API anahtarı."],
  perplexity: ["Birkaç model üreticisi arasında Perplexity yönlendiricisi. Perplexity'den API anahtarı."],
  azure: ["Kendi Azure kaynağınızda çalışan modeller.", "Kendi Azure kaynağınız gerekir. Adresteki {resource} yerine kaynağınızın adını yazın."],
  vercel: ["Vercel AI Gateway üzerinden birçok sağlayıcı için tek anahtar.", "İstekler hız sınırlıdır; sınırlar için Vercel panelinize bakın."],
  ollama: ["Modelleri Ollama ile bu bilgisayarda çalıştırın."],
  "ollama-cloud": ["Barındırılan Ollama modelleri. Ollama hesabınızdan API anahtarı."],
  lmstudio: ["LM Studio sunucusu üzerinden yerel modeller (1234 numaralı kapı)."],
  llamacpp: ["llama.cpp'nin llama-server programı üzerinden yerel modeller. --port 9931 ile başlatın; kendi varsayılanı olan 8080 portunu başka yerel sunucular da sık kullanır."],
  vllm: ["Kendi barındırdığınız vLLM sunucusu. Araç çağırma için sunucunun --enable-auto-tool-choice ve bir araç çağrısı ayrıştırıcısıyla başlatılması gerekir."],
  jan: ["Jan'ın yerel API sunucusu üzerinden yerel modeller (1337 numaralı kapı). Jan'da \"Execute Tools on Server\" seçeneğini kapalı tutun."],
  localai: ["LocalAI sunucusu üzerinden yerel modeller (8080 numaralı kapı)."],
  "docker-model-runner": ["Docker Desktop Model Runner. Ana makine TCP erişimini açın (12434 numaralı kapı)."],
  lemonade: ["Lemonade sunucusu üzerinden yerel modeller (13305 numaralı kapı)."],
  "claude-cli": ["Kendi kurulu Claude Code'unuzu kendi oturumunuzla kullanın. Polymind Claude kimlik bilgilerinize hiç dokunmaz."],
  "codex-cli": ["Kendi kurulu Codex CLI'ınızı, codex login çalıştırdıktan sonra kullanın."],
  "gemini-cli": ["Kendi kurulu Gemini CLI'ınızı kullanın. Code Assist ile oturum açın ya da bir API anahtarı kullanın; bireysel Google hesapları için Google artık Antigravity CLI'ı öneriyor."],
  "antigravity-cli": ["Kendi kurulu Antigravity CLI'ınızı kullanın (Gemini CLI'ın devamı)."],
  "grok-cli": ["Kendi kurulu Grok CLI'ınızı kullanın. CLI içinde xAI hesabınızla oturum açın."],
  "qwen-code": ["Kendi kurulu Qwen Code CLI'ınızı kullanın. CLI içinde Qwen hesabınızla ya da bir sağlayıcı anahtarıyla oturum açın."],
  "copilot-cli": ["Kendi kurulu GitHub Copilot CLI'ınızı kullanın. GitHub hesabınızda Copilot erişimi gerekir."],
  requesty: ["Tek anahtarla 800'den fazla model sunan LLM ağ geçidi.", "Bazı modellerde günlük istek sınırı vardır."],
  kilo: ["Kilo Code'un ağ geçidi. Bazı modeller anahtarsız çalışır; anahtar sınırları yükseltir.", "Anahtarsız IP başına saatte yaklaşık 200 istek. Anahtarsız küme dönüşümlüdür; sağlayıcıları istemleri kaydedebilir."],
  fal: ["Studio için görsel ve video modelleri. Sohbet modeli yok."],
  replicate: ["Studio için görsel, video ve müzik modelleri. Sohbet modeli yok."],
  runway: ["Studio için video modelleri. Sohbet modeli yok."],
  elevenlabs: ["Studio, Sesli konuşma ve Toplantılar için konuşma, yazıya dökme ve müzik modelleri. Sohbet modeli yok."],
  opencode: ["OpenCode'un ağ geçidi; sınırlı süre sunulan, dönüşümlü bir model kümesi.", "Bu modellerin hız sınırları açıklanmamıştır ve istemleri eğitimde kullanabilir: gizli veri göndermeyin."],
};

const DEV_NOTE = /\b(OBSERVED|unverified|HTTP\s?\d{3})\b|\b20\d\d-\d\d-\d\d\b/i;
const SPLIT = /(?<=[.;!?])\s+/;

type Sanitize = (text: string | null | undefined) => string | null;

function guard(text: string | null | undefined): string | null {
  const t = text?.trim();
  if (!t || t === "None" || DEV_NOTE.test(t)) {
    return null;
  }
  return t;
}

// The English text has already lost its money talk in `sanitize`. Keep the Turkish sentences whose English
// counterpart survived; when the two texts do not line up sentence by sentence, use the Turkish text only if nothing
// was dropped, else the sanitized English.
function localize(tr: string | undefined, raw: string | null | undefined, sanitize: Sanitize): string | null {
  const clean = sanitize(guard(raw));
  if (!tr || !raw || !clean) {
    return clean;
  }
  const en = raw.trim().split(SPLIT);
  const trParts = tr.split(SPLIT);
  if (en.length === trParts.length) {
    const kept = trParts.filter((_, i) => sanitize(en[i]) !== null);
    return kept.length > 0 ? joinSentences(kept, "tr") : null;
  }
  return clean === raw.trim() ? tr : clean;
}

export function providerDescription(id: string, raw: string | null | undefined, sanitize: Sanitize): string | null {
  return localize(getLocale() === "tr" ? TR[id]?.[0] : undefined, raw, sanitize);
}

export function providerFreeNote(id: string, raw: string | null | undefined, sanitize: Sanitize): string | null {
  const note = localize(getLocale() === "tr" ? TR[id]?.[1] : undefined, raw, sanitize);
  return note?.replace(/^\s*(free tier|ücretsiz katman)\s*:\s*/i, "") ?? null;
}

// Display names the server sends in English. "(no key)" is already localized by the gateway text layer; the other
// parenthesised qualifiers are mapped here, so a Turkish name never mixes both languages.
const NAME_TR: [RegExp, string][] = [
  [/\(fast, (?:no key|anahtarsız)\)/, "(hızlı, anahtarsız)"],
  [/\(no key\)/, "(anahtarsız)"],
  [/\(fast\)/, "(hızlı)"],
];

export function localizeName(name: string): string {
  if (getLocale() !== "tr") {
    return name;
  }
  return NAME_TR.reduce((acc, [re, to]) => acc.replace(re, to), name);
}
