// POLYMIND: Turkish one-liners for the catalog providers (description and free-tier note), keyed by provider id.
// The server sends the English text; Turkish UIs look it up here and fall back to the English text for ids that are
// not listed (custom endpoints). A cheap guard drops leftover developer notes.
import { getLocale } from "../../lib/reactive/i18n.ts";
import { joinSentences } from "./logic.ts";

type Pair = readonly [description: string, notes?: string];

const TR: Record<string, Pair> = {
  nvidia: ["NVIDIA Developer hesabıyla prototip için ücretsiz barındırılan modeller.", "Değerlendirme için ücretsiz; sınırlar modele göre değişir."],
  groq: ["Ücretsiz planı olan çok hızlı çıkarım.", "Ücretsiz plan sınırları modele göre değişir; Groq konsolundan bakın."],
  cerebras: ["Çok hızlı çıkarım. Deneme olarak başlar.", "Yalnızca deneme kredisi var ve ödeme yöntemi gerekir. Denemeden sonra kullanımı Polymind değil Cerebras faturalar."],
  sambanova: ["Küçük bir ücretsiz katmanı olan hızlı açık model çıkarımı.", "Ücretsiz katman için kayıtlı ödeme yöntemi istenebilir. Yalnızca birkaç model var ve günlük sınırlar düşük."],
  gemini: ["AI Studio anahtarıyla ücretsiz katmanı olan Google Gemini modelleri.", "Ücretsiz katman için kart gerekmez. Ücretsiz katmandaki istemleri Google ürünlerini geliştirmek için kullanabilir."],
  openrouter: ["Tek anahtarla yüzlerce model. Ücretsiz işaretli modeller para harcatmaz.", "Ücretsiz modeller: dakikada yaklaşık 20, günde 50 istek. Ücretsiz küme zamanla değişir; bazı ücretsiz uç noktalar istemleri kaydedebilir."],
  mistral: ["Mistral modelleri.", "Ücretsiz hesaplar, kredi ya da ücretli plan eklenene kadar API'yi kullanamayabilir."],
  cloudflare: ["Cloudflare GPU'larında günlük ücretsiz kotası olan açık modeller.", "Ücretsiz kota her gün yenilenir; bitince istekler durur. Adresteki {account_id} yerine kendi hesap kimliğinizi yazın."],
  huggingface: ["Birçok çıkarım sağlayıcısı için tek yönlendirici.", "Kullandıkça öde; ücretsiz hesaplarda aylık kredi yok."],
  together: ["Açık model çıkarımı.", "API anahtarı oluşturulabilmesi için bakiyesi yüklü bir hesap gerekir."],
  cohere: ["Ücretsiz deneme anahtarıyla Command modelleri.", "Deneme anahtarı: dakikada yaklaşık 20 istek, ayda 1.000 çağrı. Deneme anahtarları ticari olmayan kullanım içindir."],
  chutes: ["Merkeziyetsiz GPU çıkarımı. Ön ödemeli bakiye; ücretsiz katman yok."],
  pollinations: ["Hızlı denemeler için anahtarsız metin uç noktası.", "Anonim erişim tek modelle sınırlıdır ve değişebilir ya da kalkabilir."],
  llm7: ["Açık modellere anahtarsız erişim. Ücretsiz bir belirteç sınırları yükseltir.", "En iyi çaba: anonim erişim kısıtlanabilir ya da kaldırılabilir."],
  ovh: ["Anahtar gerektirmeden kullanabileceğiniz, Avrupa'da barındırılan açık modeller.", "Anahtarsız: model başına dakikada yaklaşık 2 istek. Araç çağırma çalışır."],
  scaleway: ["Avrupa'da barındırılan açık modeller.", "Yeni hesaplara ücretsiz belirteç hakkı dahildir. IAM gizli anahtarı gerekir."],
  nebius: ["Açık model çıkarımı (eski adıyla AI Studio).", "Yeni hesaplara deneme kredisi verilir; faturalandırma kurulumu gerekir."],
  novita: ["Açık model çıkarımı. Kullandıkça öde."],
  hyperbolic: ["GPU pazar yeri üzerinden çıkarım. Ön ödemeli bakiye gerekir; ücretsiz katman yok."],
  fireworks: ["Hızlı açık model çıkarımı. Ödeme yöntemi eklenmediğinde istekler dakikada yaklaşık 10 ile sınırlıdır."],
  openai: ["OpenAI GPT modelleri. OpenAI'dan API anahtarı."],
  anthropic: ["Anthropic Claude modelleri. Anthropic'ten API anahtarı."],
  deepseek: ["DeepSeek modelleri. API anahtarı."],
  xai: ["xAI Grok modelleri. API anahtarı; yeni hesaplara ücretsiz kredi verilebilir."],
  moonshot: ["Moonshot Kimi modelleri. API anahtarı."],
  qwen: ["Alibaba Model Studio üzerinde Qwen modelleri (Singapur bölgesi).", "Yeni hesaplara model başına 90 gün geçerli ücretsiz belirteç kotası verilir."],
  zhipu: ["Zhipu AI'ın GLM modelleri. Flash modelleri ücretsizdir.", "Ücretsiz modellerin eşzamanlılık sınırları belgelenmemiştir."],
  minimax: ["MiniMax M serisi modeller. API anahtarı."],
  perplexity: ["Birkaç model üreticisi arasında Perplexity yönlendiricisi. API anahtarı."],
  azure: ["Kendi Azure kaynağınızda çalışan modeller.", "Kendi Azure kaynağınız gerekir; ücretsiz katman yok. Adresteki {resource} yerine kaynağınızın adını yazın."],
  vercel: ["Vercel AI Gateway üzerinden birçok sağlayıcı için tek anahtar.", "Ücretsiz bir hak bazı modelleri karşılayabilir; hız sınırı vardır."],
  ollama: ["Modelleri Ollama ile bu bilgisayarda çalıştırın."],
  "ollama-cloud": ["Barındırılan Ollama modelleri. Ücretli planlar (kullandıkça öde, Pro, Max)."],
  lmstudio: ["LM Studio sunucusu üzerinden yerel modeller (1234 numaralı kapı)."],
  llamacpp: ["llama.cpp'nin llama-server programı üzerinden yerel modeller."],
  vllm: ["Kendi barındırdığınız vLLM sunucusu. Araç çağırma için sunucunun --enable-auto-tool-choice ve bir araç çağrısı ayrıştırıcısıyla başlatılması gerekir."],
  jan: ["Jan'ın yerel API sunucusu üzerinden yerel modeller (1337 numaralı kapı). Jan'da \"Execute Tools on Server\" seçeneğini kapalı tutun."],
  localai: ["LocalAI sunucusu üzerinden yerel modeller (8080 numaralı kapı)."],
  "docker-model-runner": ["Docker Desktop Model Runner. Ana makine TCP erişimini açın (12434 numaralı kapı)."],
  lemonade: ["Lemonade sunucusu üzerinden yerel modeller (13305 numaralı kapı)."],
  "claude-cli": ["Kendi kurulu Claude Code'unuzu kendi oturumunuzla kullanın. Polymind Claude kimlik bilgilerinize hiç dokunmaz."],
  "codex-cli": ["Kendi kurulu Codex CLI'ınızı, codex login çalıştırdıktan sonra kullanın."],
  "gemini-cli": ["Kendi kurulu Gemini CLI'ınızı kullanın. Google ücretsiz bireysel erişimi Antigravity CLI'a taşıdı; Gemini CLI artık bir Code Assist planı ya da API anahtarı gerektiriyor."],
  "antigravity-cli": ["Kendi kurulu Antigravity CLI'ınızı kullanın (Gemini CLI'ın devamı)."],
  "grok-cli": ["Kendi kurulu Grok CLI'ınızı kullanın. Ücretsiz planda erişim sınırlıdır."],
  "qwen-code": ["Kendi kurulu Qwen Code CLI'ınızı kullanın. CLI içinde Qwen hesabınızla ya da bir sağlayıcı anahtarıyla oturum açın."],
  "copilot-cli": ["Kendi kurulu GitHub Copilot CLI'ınızı kullanın. GitHub Copilot planı gerekir."],
  requesty: ["800'den fazla modeli olan LLM ağ geçidi. Ücretsiz fiyatlı modeller ücretsiz bir anahtarla, kartsız çalışır.", "Ücretsiz modellerde günlük istek sınırı var; ücretli modeller kredi gerektirir."],
  kilo: ["Kilo Code'un ağ geçidi. Ücretsiz modeller anahtarsız çalışır; anahtar sınırları yükseltir.", "Anahtarsız IP başına saatte yaklaşık 200 istek. Ücretsiz küme dönüşümlüdür; ücretsiz sağlayıcılar istemleri kaydedebilir."],
  opencode: ["OpenCode'un ağ geçidi; dönüşümlü ücretsiz modeller sunar (sınırlı süreli kampanyalar).", "Ücretsiz modellerin hız sınırları açıklanmamıştır ve istemleri eğitimde kullanabilir: gizli veri göndermeyin."],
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
  [/\(trial key\)/, "(deneme anahtarı)"],
  [/\(no key\)/, "(anahtarsız)"],
  [/\(fast\)/, "(hızlı)"],
];

export function localizeName(name: string): string {
  if (getLocale() !== "tr") {
    return name;
  }
  return NAME_TR.reduce((acc, [re, to]) => acc.replace(re, to), name);
}
