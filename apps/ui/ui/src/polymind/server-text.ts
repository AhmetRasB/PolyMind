// POLYMIND: a few strings the Polymind server sends in English (the built-in "Auto" model, the main agent's subtitle
// and the default session title). They are shown in the UI language here, so the server stays language neutral.
import { getLocale } from "../lib/reactive/i18n.ts";

const TR: Record<string, string> = {
  "Auto (free first)": "Otomatik (önce ücretsiz)",
  "General assistant": "Genel asistan",
  "New chat": "Yeni sohbet",
  // one-line descriptions of the built-in agents, as the server seeds them
  "Explores the codebase read-only and produces a step-by-step implementation plan.": "Kod tabanını salt okunur inceler ve adım adım bir uygulama planı çıkarır.",
  "Implements features and fixes bugs with full tool access.": "Tüm araçlara erişerek özellik geliştirir ve hataları düzeltir.",
  "Reviews code for bugs, security issues and style. Read-only.": "Kodu hatalar, güvenlik sorunları ve üslup açısından inceler. Salt okunur.",
  "Searches the web and reads pages to answer questions with sources.": "Web'de arar, sayfaları okur ve soruları kaynaklarıyla yanıtlar.",
  "Writes and runs tests, reports failures and fixes flaky ones.": "Testleri yazar ve çalıştırır, hataları bildirir, kararsız testleri düzeltir.",
  "Writes and updates documentation, READMEs and code comments.": "Belgeleri, README dosyalarını ve kod yorumlarını yazar ve günceller.",
};

// Labels and help the server puts in the settings form (config.schema uiHints and titles).
const CONFIG_TR: Record<string, string> = {
  "Auto-approve": "Otomatik onay",
  "Which tool calls run without asking.": "Hangi araç çağrılarının sormadan çalışacağı.",
  "Approve everything (YOLO)": "Her şeyi onayla (YOLO)",
  "@mention aliases": "@ takma adları",
  "e.g. claude -> anthropic/claude-sonnet-4-5": "Örnek: claude -> anthropic/claude-sonnet-4-5",
  "Checkpoints": "Kontrol noktaları",
  "Snapshot the project after every edit so you can restore it.": "Her düzenlemeden sonra projenin anlık görüntüsünü alır; böylece geri yükleyebilirsiniz.",
  "Global instructions": "Genel yönergeler",
  "Max agent turns per run": "Çalıştırma başına en fazla ajan turu",
  "Routing": "Yönlendirme",
  "OpenRouter-style provider routing for auto/fallback requests.": "Otomatik ve yedek istekler için OpenRouter tarzı sağlayıcı yönlendirmesi.",
  "Sort candidates by": "Adayları şuna göre sırala",
  "Only free models": "Yalnızca ücretsiz modeller",
  "Default model": "Varsayılan model",
  "Used for new chats. polymind/auto routes to the best free model.": "Yeni sohbetlerde kullanılır. polymind/auto en iyi ücretsiz modele yönlendirir.",
  "Fallback models": "Yedek modeller",
  "Plan mode model": "Plan kipi modeli",
  "Models": "Modeller",
  "Agents": "Ajanlar",
  "Value": "Değer",
};

const LOCALIZED_METHODS = /^(models\.list|chat\.metadata|agents\.list|sessions\.(list|get|resolve|create|patch|preview)|config\.schema(\.lookup)?)$/;

// Names of the built-in agents. Only applied to agents the server marks as built in (a user's own agent called
// "Coder" keeps its name).
const AGENT_TR: Record<string, string> = {
  Planner: "Planlayıcı",
  Coder: "Kodlayıcı",
  Reviewer: "İnceleyici",
  Researcher: "Araştırmacı",
  Tester: "Test uzmanı",
  "Docs writer": "Belge yazarı",
};

export function localizeBuiltinAgentName(name: string, builtin: boolean): string {
  return builtin && getLocale() === "tr" ? (AGENT_TR[name] ?? name) : name;
}

export function localizeServerString(value: string): string {
  return getLocale() === "tr" ? (TR[value] ?? value) : value;
}

function noKey(value: string): string {
  return value.includes("no key") ? value.replace("(no key)", "(anahtarsız)").replace(", no key)", ", anahtarsız)") : value;
}

type Transform = (value: string) => string;

// The `/council` answer is written by the server with English headings ("## Council answers", "## Synthesis").
const COUNCIL_HEAD = "## Council answers\n";
function councilHeadings(value: string): string {
  return value.startsWith(COUNCIL_HEAD)
    ? value.replace(COUNCIL_HEAD, "## Konsey yanıtları\n").replace(/\n## Synthesis\n/u, "\n## Sentez\n")
    : value;
}

function walk(value: unknown, depth: number, fn: Transform): unknown {
  if (typeof value === "string") {
    return fn(value);
  }
  if (depth > 8 || value === null || typeof value !== "object") {
    return value;
  }
  if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i += 1) {
      value[i] = walk(value[i], depth + 1, fn);
    }
    return value;
  }
  const record = value as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    const item = record[key];
    if (typeof item === "string" || (item !== null && typeof item === "object")) {
      record[key] = walk(item, depth + 1, fn);
    }
  }
  return value;
}

/** Localizes the known server strings in the result of the listed gateway methods (Turkish UI only). */
export function localizeGatewayResult<T>(method: string, result: T): T {
  if (getLocale() !== "tr") {
    return result;
  }
  let fn: Transform | null = null;
  if (LOCALIZED_METHODS.test(method)) {
    const map = method.startsWith("config.") ? CONFIG_TR : TR;
    fn = (v) => map[v] ?? v;
  } else if (/^polymind\.(providers|models)\./.test(method)) {
    fn = noKey;
  } else if (method === "chat.history") {
    fn = councilHeadings;
  }
  return fn ? (walk(result, 0, fn) as T) : result;
}

/** Session events carry the same server strings (default title "New chat"): localize them like the list results. */
export function localizeGatewayEvent<T extends { event?: string }>(event: T): T {
  if (getLocale() !== "tr") {
    return event;
  }
  if (/^(session\.message|chat)$/.test(event.event ?? "")) {
    return walk(event, 0, councilHeadings) as T;
  }
  if (!/^sessions\.changed$/.test(event.event ?? "")) {
    return event;
  }
  return walk(event, 0, (v) => TR[v] ?? v) as T;
}
