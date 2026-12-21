// POLYMIND: per-provider "how do I get a key" guides for the setup wizard (EN + TR).
// Only facts that come from the catalog (sign-up URL, tier, notes) or that the provider documents itself are stated;
// the sign-up link always opens the provider's own page. Polymind never signs up, pays or bills on anyone's behalf.
type Pair = readonly [en: string, tr: string];

export type Guide = {
  /** Shown first in the list when the user has nothing yet. Lower = earlier. */
  rank: number;
  /** A card / payment method is required by the provider (shown as a clear warning, never hidden). */
  needsCard?: boolean;
  /** Needs more than a key (e.g. an account id): shown as advanced, not preselected. */
  advanced?: Pair;
  /** Typical key prefix, used only as a soft hint (never blocks saving). */
  prefix?: string;
  /** Provider-specific steps. When absent the generic steps are used. */
  steps?: Pair[];
  /** One-line plain-language summary of what you get. */
  gets: Pair;
};

export const GUIDES: Record<string, Guide> = {
  groq: {
    rank: 1,
    prefix: "gsk_",
    gets: ["Very fast open models, small daily limits, no card.", "Çok hızlı açık modeller, küçük günlük limitler, kart gerekmez."],
    steps: [
      ["Open the Groq console and sign up (Google, GitHub or email).", "Groq konsolunu açın ve kaydolun (Google, GitHub veya e-posta)."],
      ["Go to API Keys and press Create API Key.", "API Keys bölümüne gidip Create API Key düğmesine basın."],
      ["Give it any name and copy the key now: it is shown only once.", "Herhangi bir ad verin ve anahtarı hemen kopyalayın: yalnızca bir kez gösterilir."],
    ],
  },
  gemini: {
    rank: 2,
    prefix: "AIza",
    gets: ["Google Gemini models with a free tier, no card.", "Ücretsiz katmanlı Google Gemini modelleri, kart gerekmez."],
    steps: [
      ["Open Google AI Studio and sign in with a Google account.", "Google AI Studio'yu açın ve Google hesabınızla giriş yapın."],
      ["Press Create API key (pick or create a project when asked).", "Create API key düğmesine basın (istenirse bir proje seçin veya oluşturun)."],
      ["Copy the key.", "Anahtarı kopyalayın."],
    ],
  },
  nvidia: {
    rank: 3,
    prefix: "nvapi-",
    gets: ["Many hosted open models for prototyping, free with a developer account.", "Geliştirici hesabıyla ücretsiz, prototip için barındırılan birçok açık model."],
    steps: [
      ["Open NVIDIA Build and sign in or create a free NVIDIA account (email verification may be required).", "NVIDIA Build'i açın ve giriş yapın ya da ücretsiz NVIDIA hesabı oluşturun (e-posta doğrulaması istenebilir)."],
      ["Open the API keys page and generate a key.", "API anahtarları sayfasını açıp bir anahtar üretin."],
      ["Copy the key (it starts with nvapi-).", "Anahtarı kopyalayın (nvapi- ile başlar)."],
    ],
  },
  openrouter: {
    rank: 4,
    prefix: "sk-or-",
    gets: ["Hundreds of models behind one key; the :free ones cost nothing.", "Tek anahtarla yüzlerce model; :free olanlar ücretsizdir."],
    steps: [
      ["Open OpenRouter and sign up.", "OpenRouter'ı açın ve kaydolun."],
      ["Open Settings → Keys and create a key.", "Settings → Keys bölümünde bir anahtar oluşturun."],
      ["Copy the key. Polymind uses only the :free models unless you choose otherwise.", "Anahtarı kopyalayın. Aksini seçmezseniz Polymind yalnızca :free modelleri kullanır."],
    ],
  },
  sambanova: {
    rank: 15,
    needsCard: true,
    gets: ["Fast open models. A new key answered HTTP 402 until a payment method was added.", "Hızlı açık modeller. Yeni bir anahtar, ödeme yöntemi eklenene kadar HTTP 402 verdi."],
  },
  cohere: {
    rank: 6,
    gets: ["Command models with a free trial key (rate limited, not for production).", "Ücretsiz deneme anahtarıyla Command modelleri (hız sınırlı, üretim için değil)."],
  },
  zhipu: {
    rank: 7,
    gets: ["GLM Flash models priced free.", "Ücretsiz fiyatlı GLM Flash modelleri."],
  },
  requesty: {
    rank: 8,
    gets: ["A router with a few free-priced models.", "Birkaç ücretsiz fiyatlı modeli olan bir yönlendirici."],
  },
  opencode: {
    rank: 9,
    gets: ["A rotating set of free-priced models (limited-time promotions).", "Dönüşümlü, ücretsiz fiyatlı modeller (süreli kampanyalar)."],
  },
  cerebras: {
    rank: 20,
    needsCard: true,
    prefix: "csk-",
    gets: ["Extremely fast inference. This is a $5 / 30 day trial, not a free tier.", "Çok hızlı çıkarım. Bu 5$ / 30 günlük bir deneme, ücretsiz katman değil."],
    steps: [
      ["Open Cerebras Cloud and create an account.", "Cerebras Cloud'u açın ve hesap oluşturun."],
      ["The trial credit is granted only after you add a verified payment method. Polymind never sees or uses it; if you do not want to add a card, skip this provider.", "Deneme kredisi yalnızca doğrulanmış bir ödeme yöntemi eklediğinizde verilir. Polymind bunu görmez ve kullanmaz; kart eklemek istemiyorsanız bu sağlayıcıyı atlayın."],
      ["Create an API key and copy it.", "Bir API anahtarı oluşturup kopyalayın."],
    ],
  },
  cloudflare: {
    rank: 30,
    advanced: [
      "Needs an API token AND your Cloudflare account id (set the base URL in Accounts & models afterwards).",
      "Bir API belirteci VE Cloudflare hesap kimliği gerekir (sonrasında Hesaplar ve modeller'de taban adresi ayarlayın).",
    ],
    gets: ["Open models on Cloudflare GPUs, 10,000 free Neurons per day.", "Cloudflare GPU'larında açık modeller, günde 10.000 ücretsiz Neuron."],
  },
};

export const GENERIC_STEPS: Pair[] = [
  ["Open the sign-up page below and create a free account.", "Aşağıdaki kayıt sayfasını açın ve ücretsiz bir hesap oluşturun."],
  ["Find the “API keys” section of the dashboard and create a new key.", "Panelde “API keys” bölümünü bulup yeni bir anahtar oluşturun."],
  ["Copy the key and paste it here.", "Anahtarı kopyalayıp buraya yapıştırın."],
];
