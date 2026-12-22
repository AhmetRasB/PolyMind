// POLYMIND: per-provider "how do I get a key" guides for the setup wizard (EN + TR).
// Only facts that come from the catalog (sign-up URL, tier, notes) or that the provider documents itself are stated;
// the sign-up link always opens the provider's own page. Polymind never signs up, pays or bills on anyone's behalf.
type Pair = readonly [en: string, tr: string];

export type Guide = {
  /** Shown first in the list when the user has nothing yet. Lower = earlier. */
  rank: number;
  /** The provider asks for extra account details on its own site before the key works (shown as a clear warning, never hidden). */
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
    gets: ["Fast open models. The provider asks for extra account details at sign-up.", "Hızlı açık modeller. Sağlayıcı kayıt sırasında ek hesap bilgisi ister."],
  },
  cohere: {
    rank: 6,
    gets: ["Command models with a Cohere API key (rate limited, not for production).", "Cohere API anahtarıyla Command modelleri (hız sınırlı, üretim için değil)."],
  },
  zhipu: {
    rank: 7,
    gets: ["Free GLM Flash models.", "Ücretsiz GLM Flash modelleri."],
  },
  opencode: {
    rank: 9,
    gets: ["A rotating set of free models (limited-time promotions).", "Dönüşümlü ücretsiz modeller (süreli kampanyalar)."],
  },
  // Requesty has no guide: it is a paid gateway now, so the wizard (free providers only) does not list it.
  elevenlabs: {
    rank: 40,
    gets: [
      "Speech, transcription and music for Studio, Talk and Meetings. No chat models.",
      "Studio, Konuşma ve Toplantılar için seslendirme, yazıya dökme ve müzik. Sohbet modeli yok.",
    ],
    steps: [
      ["Open the ElevenLabs API keys page and sign up or sign in.", "ElevenLabs API anahtarları sayfasını açın ve kaydolun ya da giriş yapın."],
      ["Create an API key and copy it.", "Bir API anahtarı oluşturup kopyalayın."],
      ["Paste the key here. Studio, Talk and Meetings pick it up; chat does not use it.", "Anahtarı buraya yapıştırın. Studio, Konuşma ve Toplantılar onu kullanır; sohbet kullanmaz."],
    ],
  },
  cerebras: {
    rank: 20,
    needsCard: true,
    prefix: "csk-",
    gets: ["Extremely fast inference. The provider asks for extra account details at sign-up.", "Çok hızlı çıkarım. Sağlayıcı kayıt sırasında ek hesap bilgisi ister."],
    steps: [
      ["Open Cerebras Cloud and create an account.", "Cerebras Cloud'u açın ve hesap oluşturun."],
      ["Cerebras asks you to verify an account detail on its own site before the key works. Polymind never sees it; if you would rather not, skip this provider.", "Cerebras, anahtar çalışmadan önce kendi sitesinde bir hesap bilgisini doğrulamanızı ister. Polymind bunu görmez; istemezseniz bu sağlayıcıyı atlayın."],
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
    steps: [
      ["Open the Cloudflare dashboard and sign up or sign in.", "Cloudflare panelini açın ve kaydolun ya da giriş yapın."],
      ["Copy your account id (Account home → the account's menu → Copy account ID).", "Hesap kimliğinizi kopyalayın (Account home → hesabın menüsü → Copy account ID)."],
      ["Create an API token with the Workers AI template and copy it.", "Workers AI şablonuyla bir API belirteci oluşturup kopyalayın."],
      ["Paste the token here. Afterwards, in Accounts & models, set Cloudflare's base URL with your account id, or the test fails.", "Belirteci buraya yapıştırın. Sonra Hesaplar ve modeller'de Cloudflare taban adresini hesap kimliğinizle ayarlayın; yoksa test başarısız olur."],
    ],
  },
};

export const GENERIC_STEPS: Pair[] = [
  ["Open the sign-up page below and create a free account.", "Aşağıdaki kayıt sayfasını açın ve ücretsiz bir hesap oluşturun."],
  ["Find the “API keys” section of the dashboard and create a new key.", "Panelde “API keys” bölümünü bulup yeni bir anahtar oluşturun."],
  ["Copy the key and paste it here.", "Anahtarı kopyalayıp buraya yapıştırın."],
];
