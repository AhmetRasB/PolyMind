// OWNER: UI hubs/settings agent. Realistic mock data for providers, models, presets, usage, MCP, media, gateway, channels, automations.
import type { Handler } from "./mock";
import { emit } from "./mock-bus";
import type * as T from "./types";
import { MCP_CATALOG, mkMcpStatus } from "@/features/hubs-shared/mock-mcp-data";

const now = () => Date.now();
const DAY = 86_400_000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
let uid = 0;
const id = (p: string) => `${p}_${now().toString(36)}${(uid++).toString(36)}`;
const clone = <X,>(x: X): X => JSON.parse(JSON.stringify(x));

// ------------------------------------------------------------------ models
const caps = (tools = true, vision = false, reasoning = false): T.Capabilities => ({ tools, vision, reasoning, streaming: true, jsonMode: true });
function m(provider: string, mid: string, name: string, ctx: number, o: { tools?: boolean; vision?: boolean; reasoning?: boolean; free?: boolean; pricing?: T.Pricing; tags?: string[]; inMod?: T.Modality[]; max?: number; desc?: string } = {}): T.ModelInfo {
  const free = o.free ?? false;
  return {
    id: mid, provider, displayName: name, description: o.desc ?? null, contextWindow: ctx, maxOutput: o.max ?? 8192,
    capabilities: caps(o.tools ?? true, o.vision ?? false, o.reasoning ?? false),
    inputModalities: o.inMod ?? (o.vision ? ["text", "image"] : ["text"]), outputModalities: ["text"],
    pricing: o.pricing ?? (free ? { type: "free" } : { type: "unknown" }), free, tags: o.tags ?? [],
  };
}
const per = (input: number, output: number): T.Pricing => ({ type: "per_million", input, output });
const MM: T.Modality[] = ["text", "image", "audio", "video", "file"];
let MODELS: T.ModelInfo[] = [
  m("groq", "llama-3.3-70b-versatile", "Llama 3.3 70B", 131072, { free: true, tags: ["fast", "general"] }),
  m("groq", "llama-3.1-8b-instant", "Llama 3.1 8B Instant", 131072, { free: true, tags: ["fast", "small"] }),
  m("groq", "qwen3-32b", "Qwen3 32B", 131072, { free: true, reasoning: true, tags: ["reasoning"] }),
  m("groq", "openai/gpt-oss-120b", "GPT-OSS 120B", 131072, { free: true, reasoning: true, tags: ["reasoning", "coding"] }),
  m("nvidia", "meta/llama-3.1-405b-instruct", "Llama 3.1 405B", 131072, { free: true, tags: ["large"] }),
  m("nvidia", "deepseek-ai/deepseek-r1", "DeepSeek R1", 131072, { free: true, reasoning: true, tags: ["reasoning"] }),
  m("nvidia", "nvidia/llama-3.3-nemotron-super-49b", "Nemotron Super 49B", 131072, { free: true, reasoning: true, tags: ["reasoning"] }),
  m("nvidia", "qwen/qwen3-coder-480b", "Qwen3 Coder 480B", 262144, { free: true, tags: ["coding"] }),
  m("gemini", "gemini-2.5-pro", "Gemini 2.5 Pro", 1048576, { free: true, vision: true, reasoning: true, tags: ["long-context", "quality"], inMod: MM }),
  m("gemini", "gemini-2.5-flash", "Gemini 2.5 Flash", 1048576, { free: true, vision: true, reasoning: true, tags: ["fast", "long-context"], inMod: MM }),
  m("gemini", "gemini-2.5-flash-lite", "Gemini 2.5 Flash-Lite", 1048576, { free: true, vision: true, tags: ["fast", "small"], inMod: ["text", "image", "audio"] }),
  m("openrouter", "deepseek/deepseek-chat-v3.1:free", "DeepSeek V3.1 (free)", 163840, { free: true, tags: ["general"] }),
  m("openrouter", "moonshotai/kimi-k2:free", "Kimi K2 (free)", 131072, { free: true, tags: ["coding", "agentic"] }),
  m("openrouter", "meta-llama/llama-3.3-70b-instruct:free", "Llama 3.3 70B (free)", 131072, { free: true }),
  m("openrouter", "z-ai/glm-4.5-air:free", "GLM 4.5 Air (free)", 131072, { free: true, reasoning: true }),
  m("openrouter", "qwen/qwen3-coder:free", "Qwen3 Coder (free)", 262144, { free: true, tags: ["coding"] }),
  m("cerebras", "llama-3.3-70b", "Llama 3.3 70B", 65536, { free: true, tags: ["fastest"] }),
  m("cerebras", "qwen-3-235b-a22b-instruct", "Qwen3 235B Instruct", 131072, { free: true, tags: ["fastest", "large"] }),
  m("cerebras", "gpt-oss-120b", "GPT-OSS 120B", 131072, { free: true, reasoning: true, tags: ["fastest"] }),
  m("mistral", "mistral-large-latest", "Mistral Large", 131072, { free: true, tags: ["general"] }),
  m("mistral", "codestral-latest", "Codestral", 262144, { free: true, tags: ["coding"] }),
  m("mistral", "pixtral-large-latest", "Pixtral Large", 131072, { free: true, vision: true }),
  m("github", "openai/gpt-4.1", "GPT-4.1 (GitHub Models)", 1048576, { free: true, vision: true, tags: ["quality"] }),
  m("github", "openai/gpt-4.1-mini", "GPT-4.1 mini (GitHub Models)", 1048576, { free: true, vision: true }),
  m("github", "deepseek/deepseek-r1", "DeepSeek R1 (GitHub)", 65536, { free: true, reasoning: true }),
  m("ollama", "qwen3:8b", "Qwen3 8B", 40960, { pricing: { type: "local" }, free: true, reasoning: true, tags: ["local"] }),
  m("ollama", "llama3.2:3b", "Llama 3.2 3B", 131072, { pricing: { type: "local" }, free: true, tags: ["local", "small"] }),
  m("ollama", "gemma3:12b", "Gemma 3 12B", 131072, { pricing: { type: "local" }, free: true, vision: true, tags: ["local"] }),
  m("claude-cli", "claude-sonnet-4-5", "Claude Sonnet (CLI)", 200000, { pricing: { type: "subscription" }, vision: true, reasoning: true, tags: ["quality", "coding"] }),
  m("claude-cli", "claude-opus-4", "Claude Opus (CLI)", 200000, { pricing: { type: "subscription" }, vision: true, reasoning: true, tags: ["quality"] }),
  m("claude-cli", "claude-haiku-4-5", "Claude Haiku (CLI)", 200000, { pricing: { type: "subscription" }, vision: true, tags: ["fast"] }),
  m("openai", "gpt-5", "GPT-5", 400000, { pricing: per(1.25, 10), vision: true, reasoning: true, tags: ["quality"] }),
  m("openai", "gpt-5-mini", "GPT-5 mini", 400000, { pricing: per(0.25, 2), vision: true, reasoning: true, tags: ["fast"] }),
  m("openai", "gpt-4.1", "GPT-4.1", 1048576, { pricing: per(2, 8), vision: true }),
  m("openai", "o4-mini", "o4-mini", 200000, { pricing: per(1.1, 4.4), vision: true, reasoning: true }),
  m("anthropic", "claude-sonnet-4-5", "Claude Sonnet 4.5", 200000, { pricing: per(3, 15), vision: true, reasoning: true, tags: ["quality", "coding"] }),
  m("anthropic", "claude-opus-4-1", "Claude Opus 4.1", 200000, { pricing: per(15, 75), vision: true, reasoning: true }),
  m("anthropic", "claude-haiku-4-5", "Claude Haiku 4.5", 200000, { pricing: per(1, 5), vision: true, tags: ["fast"] }),
  m("deepseek", "deepseek-chat", "DeepSeek V3.2", 131072, { pricing: per(0.28, 0.42), tags: ["general"] }),
  m("deepseek", "deepseek-reasoner", "DeepSeek R1 (reasoner)", 131072, { pricing: per(0.55, 2.19), reasoning: true, tags: ["reasoning"] }),
  m("xai", "grok-4", "Grok 4", 256000, { pricing: per(3, 15), vision: true, reasoning: true }),
];

let STATS: T.ModelStats[] = ([
  ["groq/llama-3.3-70b-versatile", 38, 1, 210, 380, 290, 2], ["groq/qwen3-32b", 12, 0, 260, 420, 240, 5],
  ["cerebras/llama-3.3-70b", 24, 0, 160, 300, 1100, 1], ["cerebras/gpt-oss-120b", 9, 0, 190, 310, 900, 3],
  ["gemini/gemini-2.5-flash", 61, 3, 480, 900, 160, 1], ["gemini/gemini-2.5-pro", 22, 1, 1200, 2200, 70, 2],
  ["nvidia/deepseek-ai/deepseek-r1", 14, 2, 1700, 3500, 55, 4], ["openrouter/moonshotai/kimi-k2:free", 17, 4, 900, 2100, 60, 3],
  ["ollama/qwen3:8b", 8, 0, 350, 600, 42, 6], ["claude-cli/claude-sonnet-4-5", 46, 0, 1100, 1800, 78, 1],
  ["github/openai/gpt-4.1", 11, 1, 700, 1300, 85, 5],
] as [string, number, number, number, number, number, number][]).map(([model, requests, errors, p50, p90, tps, ago]) => ({ model, requests, errors, p50TtftMs: p50, p90TtftMs: p90, p50TokensPerSec: tps, lastUsed: now() - ago * 3_600_000 }));

// ------------------------------------------------------------------ providers
function pc(idv: string, displayName: string, tier: T.ProviderTier, o: Partial<T.ProviderConfig> & { desc: string }): T.ProviderConfig {
  const { desc, ...rest } = o;
  return {
    id: idv, displayName, kind: "openai_compatible", tier, baseUrl: `https://api.${idv}.com/v1`, auth: tier === "local" ? "none" : tier === "subscription" ? "cli_login" : "api_key",
    extraHeaders: {}, defaultModels: [], builtin: true, description: desc, ...rest,
  } as T.ProviderConfig;
}
const lim = (rpm: number | null, rpd: number | null, notes: string): T.FreeTierLimits => ({ rpm, rpd, tpm: null, tpd: null, notes });
let PROVIDERS: T.ProviderStatus[] = [];
function addProv(cfg: T.ProviderConfig, enabled: boolean, health: T.ProviderHealth, keys: [string, string][] = [], reqs = 0, toks = 0) {
  PROVIDERS.push({
    config: cfg, enabled, health, keys: keys.map(([label, masked], i) => ({ providerId: cfg.id, label, masked, priority: i, enabled: true })),
    modelCount: MODELS.filter((x) => x.provider === cfg.id).length, requestsToday: reqs, tokensToday: toks,
  });
}
addProv(pc("groq", "Groq", "free", { desc: "LPU hızında çok hızlı çıkarım, cömert ücretsiz katman.", signupUrl: "https://console.groq.com/keys", docsUrl: "https://console.groq.com/docs", freeTier: lim(30, 14400, "Modele göre 30 RPM / 14.4K istek gün") }), true, "ok", [["ana", "gsk_…a9F2"], ["yedek", "gsk_…k31Z"]], 54, 182_000);
addProv(pc("nvidia", "NVIDIA NIM", "free", { desc: "build.nvidia.com üzerinden onlarca açık model, ücretsiz kredi.", signupUrl: "https://build.nvidia.com/settings/api-keys", docsUrl: "https://docs.api.nvidia.com", baseUrl: "https://integrate.api.nvidia.com/v1", freeTier: lim(40, null, "40 RPM, hesap başına ücretsiz hız sınırı") }), true, "ok", [["ana", "nvapi-…Q7xP"]], 14, 96_000);
addProv(pc("gemini", "Google Gemini", "free", { desc: "AI Studio ücretsiz katmanı: Gemini 2.5 Pro/Flash.", kind: "gemini", baseUrl: "https://generativelanguage.googleapis.com", signupUrl: "https://aistudio.google.com/apikey", docsUrl: "https://ai.google.dev/gemini-api/docs", freeTier: lim(15, 1500, "Flash: 15 RPM, 1500 RPD; Pro: 5 RPM, 100 RPD") }), true, "ok", [["ana", "AIza…Zk9w"]], 83, 540_000);
addProv(pc("openrouter", "OpenRouter", "free", { desc: ":free etiketli modeller, tek anahtarla yüzlerce model.", baseUrl: "https://openrouter.ai/api/v1", signupUrl: "https://openrouter.ai/keys", docsUrl: "https://openrouter.ai/docs", freeTier: lim(20, 50, "Ücretsiz modeller: 20 RPM, 50 istek/gün (10$ kredi ile 1000)") }), true, "rate_limited", [["ana", "sk-or-…81bd"]], 21, 88_000);
addProv(pc("cerebras", "Cerebras", "free", { desc: "Dünyanın en hızlı çıkarımı (saniyede 1000+ token).", signupUrl: "https://cloud.cerebras.ai", docsUrl: "https://inference-docs.cerebras.ai", freeTier: lim(30, 14400, "1M token/gün ücretsiz") }), true, "ok", [["ana", "csk-…m2Lq"]], 33, 410_000);
addProv(pc("mistral", "Mistral", "free", { desc: "La Plateforme 'Experiment' planı: ücretsiz, ayda 1B token.", signupUrl: "https://console.mistral.ai/api-keys", docsUrl: "https://docs.mistral.ai", freeTier: lim(2, null, "2 RPM, ayda 1B token") }), true, "no_key", [], 0, 0);
addProv(pc("github", "GitHub Models", "free", { desc: "GitHub hesabınızla ücretsiz GPT-4.1, DeepSeek, Llama.", baseUrl: "https://models.github.ai/inference", signupUrl: "https://github.com/settings/personal-access-tokens", docsUrl: "https://docs.github.com/en/github-models", freeTier: lim(15, 150, "Düşük seviye: 15 RPM, 150 RPD") }), true, "ok", [["pat", "github_pat_…Xy2"]], 12, 41_000);
addProv(pc("cloudflare", "Cloudflare Workers AI", "free", { desc: "Günde 10.000 nöron ücretsiz; Llama, Whisper, FLUX.", signupUrl: "https://dash.cloudflare.com/profile/api-tokens", docsUrl: "https://developers.cloudflare.com/workers-ai", freeTier: lim(null, null, "10K nöron/gün") }), false, "no_key");
addProv(pc("huggingface", "Hugging Face", "free", { desc: "Inference Providers: aylık ücretsiz kredi, çok sayıda model.", baseUrl: "https://router.huggingface.co/v1", signupUrl: "https://huggingface.co/settings/tokens", docsUrl: "https://huggingface.co/docs/inference-providers", freeTier: lim(null, null, "Aylık ücretsiz kredi (PRO ile 20x)") }), false, "no_key");
addProv(pc("sambanova", "SambaNova", "free", { desc: "Hızlı Llama / DeepSeek çıkarımı, ücretsiz katman.", baseUrl: "https://api.sambanova.ai/v1", signupUrl: "https://cloud.sambanova.ai/apis", docsUrl: "https://docs.sambanova.ai", freeTier: lim(10, null, "10-30 RPM, modele göre") }), false, "no_key");
addProv(pc("openai", "OpenAI", "paid", { desc: "GPT-5, GPT-4.1, o-serisi. API anahtarınızı bağlayın.", baseUrl: "https://api.openai.com/v1", signupUrl: "https://platform.openai.com/api-keys", docsUrl: "https://platform.openai.com/docs" }), true, "ok", [["şirket", "sk-proj-…vT4"]], 9, 33_000);
addProv(pc("anthropic", "Anthropic", "paid", { desc: "Claude Opus / Sonnet / Haiku — API anahtarı ile.", kind: "anthropic", baseUrl: "https://api.anthropic.com", signupUrl: "https://console.anthropic.com/settings/keys", docsUrl: "https://docs.anthropic.com" }), false, "no_key");
addProv(pc("deepseek", "DeepSeek", "paid", { desc: "Çok ucuz V3.2 ve R1 reasoner.", baseUrl: "https://api.deepseek.com/v1", signupUrl: "https://platform.deepseek.com/api_keys", docsUrl: "https://api-docs.deepseek.com" }), false, "no_key");
addProv(pc("xai", "xAI", "paid", { desc: "Grok 4 ve Grok Code.", baseUrl: "https://api.x.ai/v1", signupUrl: "https://console.x.ai", docsUrl: "https://docs.x.ai" }), false, "no_key");
addProv(pc("together", "Together AI", "paid", { desc: "Açık modeller, toplu çıkarım.", baseUrl: "https://api.together.xyz/v1", signupUrl: "https://api.together.ai/settings/api-keys", docsUrl: "https://docs.together.ai" }), false, "no_key");
addProv(pc("fireworks", "Fireworks", "paid", { desc: "Hızlı açık model barındırma.", baseUrl: "https://api.fireworks.ai/inference/v1", signupUrl: "https://app.fireworks.ai/settings/users/api-keys", docsUrl: "https://docs.fireworks.ai" }), false, "no_key");
addProv(pc("perplexity", "Perplexity", "paid", { desc: "Web aramalı Sonar modelleri.", baseUrl: "https://api.perplexity.ai", signupUrl: "https://www.perplexity.ai/settings/api", docsUrl: "https://docs.perplexity.ai" }), false, "no_key");
addProv(pc("zai", "Z.ai (GLM)", "paid", { desc: "GLM-4.6 ve kodlama planı.", baseUrl: "https://api.z.ai/api/paas/v4", signupUrl: "https://z.ai/manage-apikey/apikey-list", docsUrl: "https://docs.z.ai" }), false, "no_key");
addProv(pc("ollama", "Ollama", "local", { desc: "Yerel modeller, gizlilik ve sıfır maliyet.", kind: "ollama", baseUrl: "http://127.0.0.1:11434", signupUrl: "https://ollama.com/download", docsUrl: "https://github.com/ollama/ollama/blob/main/docs/api.md" }), true, "ok", [], 8, 24_000);
addProv(pc("lmstudio", "LM Studio", "local", { desc: "Masaüstü uygulaması, OpenAI uyumlu yerel sunucu.", baseUrl: "http://127.0.0.1:1234/v1", signupUrl: "https://lmstudio.ai", docsUrl: "https://lmstudio.ai/docs" }), false, "down");
addProv(pc("llamacpp", "llama.cpp", "local", { desc: "llama-server ile GGUF modelleri.", baseUrl: "http://127.0.0.1:8080/v1", signupUrl: "https://github.com/ggml-org/llama.cpp", docsUrl: "https://github.com/ggml-org/llama.cpp/tree/master/tools/server" }), false, "not_installed");
addProv(pc("vllm", "vLLM", "local", { desc: "Yüksek verimli GPU sunucusu.", baseUrl: "http://127.0.0.1:8000/v1", signupUrl: "https://docs.vllm.ai", docsUrl: "https://docs.vllm.ai" }), false, "not_installed");
addProv(pc("jan", "Jan", "local", { desc: "Açık kaynak yerel sohbet uygulaması + API.", baseUrl: "http://127.0.0.1:1337/v1", signupUrl: "https://jan.ai", docsUrl: "https://jan.ai/docs" }), false, "not_installed");
addProv(pc("claude-cli", "Claude Code (abonelik)", "subscription", { desc: "Claude Pro/Max aboneliğinizi `claude` CLI üzerinden kullanın.", kind: "cli_bridge", cliCommand: "claude", baseUrl: null, signupUrl: "https://claude.com/product/claude-code", docsUrl: "https://docs.claude.com/en/docs/claude-code" }), true, "ok", [], 46, 310_000);
addProv(pc("codex-cli", "Codex CLI (ChatGPT)", "subscription", { desc: "ChatGPT Plus/Pro aboneliğiniz `codex` CLI ile.", kind: "cli_bridge", cliCommand: "codex", baseUrl: null, signupUrl: "https://developers.openai.com/codex/cli", docsUrl: "https://developers.openai.com/codex" }), false, "not_installed");
addProv(pc("gemini-cli", "Gemini CLI", "subscription", { desc: "Google hesabınızla ücretsiz Gemini CLI kotası.", kind: "cli_bridge", cliCommand: "gemini", baseUrl: null, signupUrl: "https://github.com/google-gemini/gemini-cli", docsUrl: "https://github.com/google-gemini/gemini-cli#readme" }), false, "not_installed");

const findProv = (pid: string) => PROVIDERS.find((p) => p.config.id === pid);
const recount = () => PROVIDERS.forEach((p) => (p.modelCount = MODELS.filter((x) => x.provider === p.config.id).length));

// ------------------------------------------------------------------ presets
let PRESETS: T.Preset[] = [
  { slug: "fast-free", name: "Hızlı & ücretsiz", description: "En hızlı ücretsiz modeller, yedeklerle.", models: ["cerebras/llama-3.3-70b", "groq/llama-3.3-70b-versatile", "gemini/gemini-2.5-flash"],
    routing: { sort: "throughput", order: [], only: [], ignore: [], allowFallbacks: true, requireCapabilities: true, freeOnly: true }, systemPrompt: "Kısa ve net yanıt ver.", temperature: 0.3, maxTokens: 2048, version: 3, updatedAt: now() - 2 * DAY },
  { slug: "deep-coder", name: "Derin kodlayıcı", description: "Kodlama için akıl yürütme modelleri.", models: ["claude-cli/claude-sonnet-4-5", "nvidia/qwen/qwen3-coder-480b", "openrouter/moonshotai/kimi-k2:free"],
    routing: { sort: "quality", order: [], only: [], ignore: ["mistral"], allowFallbacks: true, requireCapabilities: true, freeOnly: false }, systemPrompt: null, temperature: 0.2, maxTokens: null, version: 1, updatedAt: now() - 6 * DAY },
];

// ------------------------------------------------------------------ usage (30 days)
function rnd(seed: number) { let s = seed; return () => ((s = (s * 1664525 + 1013904223) >>> 0) / 4294967296); }
const USAGE: T.UsageRecord[] = [];
(function genUsage() {
  const r = rnd(42);
  const pool = ["groq/llama-3.3-70b-versatile", "gemini/gemini-2.5-flash", "gemini/gemini-2.5-pro", "cerebras/llama-3.3-70b", "claude-cli/claude-sonnet-4-5", "nvidia/deepseek-ai/deepseek-r1", "openrouter/moonshotai/kimi-k2:free", "ollama/qwen3:8b", "github/openai/gpt-4.1", "openai/gpt-5-mini"];
  const sources = ["chat", "chat", "chat", "agent", "sub_agent", "gateway", "automation", "compare"];
  for (let d = 29; d >= 0; d--) {
    const n = 8 + Math.floor(r() * 26) + (d < 10 ? 8 : 0);
    for (let i = 0; i < n; i++) {
      const model = pool[Math.floor(Math.pow(r(), 1.6) * pool.length)];
      const ok = r() > 0.06;
      USAGE.push({ id: id("u"), sessionId: null, model, inputTokens: Math.floor(400 + r() * 9000), outputTokens: Math.floor(80 + r() * 2200), costUsd: 0,
        ttftMs: Math.floor(120 + r() * 1800), durationMs: Math.floor(900 + r() * 14000), ok, error: ok ? null : "429 rate limited", source: sources[Math.floor(r() * sources.length)],
        createdAt: now() - d * DAY - Math.floor(r() * DAY * 0.9) });
    }
  }
  USAGE.sort((a, b) => b.createdAt - a.createdAt);
})();
const bucket = (key: string): T.UsageBucket => ({ key, requests: 0, errors: 0, inputTokens: 0, outputTokens: 0, costUsd: 0 });
function addTo(b: T.UsageBucket, u: T.UsageRecord) { b.requests++; if (!u.ok) b.errors++; b.inputTokens += u.inputTokens; b.outputTokens += u.outputTokens; }
function summarize(q: T.UsageQuery): T.UsageSummary {
  const rows = USAGE.filter((u) => (!q.since || u.createdAt >= q.since) && (!q.until || u.createdAt <= q.until) && (!q.source || u.source === q.source) && (!q.provider || u.model.startsWith(q.provider + "/")));
  const total = bucket("total"); const day = new Map<string, T.UsageBucket>(); const mod = new Map<string, T.UsageBucket>(); const prov = new Map<string, T.UsageBucket>();
  for (const u of rows) {
    addTo(total, u);
    const dk = new Date(u.createdAt).toISOString().slice(0, 10);
    for (const [map, key] of [[day, dk], [mod, u.model], [prov, u.model.split("/")[0]]] as [Map<string, T.UsageBucket>, string][]) {
      if (!map.has(key)) map.set(key, bucket(key));
      addTo(map.get(key)!, u);
    }
  }
  const sorted = (mp: Map<string, T.UsageBucket>) => [...mp.values()].sort((a, b) => b.requests - a.requests);
  return { total, byDay: [...day.values()].sort((a, b) => a.key.localeCompare(b.key)), byModel: sorted(mod), byProvider: sorted(prov), estimatedSavingsUsd: 0 };
}

// ------------------------------------------------------------------ MCP
let MCP: T.McpServerStatus[] = [
  mkMcpStatus({ name: "filesystem", transport: { type: "stdio", command: "npx", args: ["-y", "@modelcontextprotocol/server-filesystem", "C:/Projects"], env: {} }, enabled: true, autoApprove: ["read_file", "list_directory"], timeoutSecs: 60, catalogId: "filesystem" }),
  mkMcpStatus({ name: "playwright", transport: { type: "stdio", command: "npx", args: ["@playwright/mcp@latest"], env: {} }, enabled: true, autoApprove: [], timeoutSecs: 120, catalogId: "playwright" }),
  mkMcpStatus({ name: "memory", transport: { type: "stdio", command: "npx", args: ["-y", "@modelcontextprotocol/server-memory"], env: {} }, enabled: false, autoApprove: [], catalogId: "memory" }, "disabled"),
  mkMcpStatus({ name: "internal-docs", transport: { type: "streamable_http", url: "http://localhost:4000/mcp", headers: {} }, enabled: true, autoApprove: [] }, "error"),
];

// ------------------------------------------------------------------ media
const mm = (model: string, kind: T.MediaKind, displayName: string, o: Partial<T.MediaModelInfo> = {}): T.MediaModelInfo => ({ model, kind, displayName, description: null, free: true, needsKey: false, local: false, voices: [], sizes: [], priceHint: null, ...o });
const SZ = ["512x512", "768x768", "1024x1024", "1024x1536", "1536x1024"];
const MEDIA_MODELS: T.MediaModelInfo[] = [
  mm("pollinations/flux", "image", "FLUX (Pollinations)", { sizes: SZ, description: "Anahtarsız, ücretsiz" }),
  mm("cloudflare/flux-1-schnell", "image", "FLUX.1 schnell (Cloudflare)", { sizes: SZ }),
  mm("gemini/imagen-4-fast", "image", "Imagen 4 Fast", { sizes: SZ }),
  mm("huggingface/stable-diffusion-3.5", "image", "Stable Diffusion 3.5", { sizes: SZ, needsKey: true }),
  mm("openai/gpt-image-1", "image", "GPT Image 1", { sizes: SZ, needsKey: true, free: false, priceHint: "ücretli" }),
  mm("local/comfyui", "image", "ComfyUI (yerel)", { sizes: SZ, local: true }),
  mm("pollinations/video", "video", "Pollinations Video", { sizes: ["720p"], description: "Kısa klip, ücretsiz" }),
  mm("huggingface/ltx-video", "video", "LTX-Video", { sizes: ["720p"], needsKey: true }),
  mm("gemini/veo-3-fast", "video", "Veo 3 Fast", { sizes: ["720p", "1080p"], needsKey: true, free: false, priceHint: "kota bazlı" }),
  mm("kokoro/local", "speech", "Kokoro TTS (yerel)", { local: true, voices: ["af_heart", "af_bella", "am_adam", "bf_emma", "bm_george"] }),
  mm("edge/tts", "speech", "Edge TTS", { voices: ["tr-TR-AhmetNeural", "tr-TR-EmelNeural", "en-US-AriaNeural", "en-GB-RyanNeural"] }),
  mm("gemini/tts", "speech", "Gemini TTS", { voices: ["Kore", "Puck", "Charon", "Aoede"] }),
  mm("elevenlabs/multilingual-v2", "speech", "ElevenLabs v2", { needsKey: true, free: false, voices: ["Rachel", "Asım", "Adam"], priceHint: "ücretsiz kota + ücretli" }),
  mm("groq/whisper-large-v3-turbo", "transcription", "Whisper Large v3 Turbo (Groq)", { description: "Çok hızlı transkripsiyon" }),
  mm("local/whisper-cpp", "transcription", "whisper.cpp (yerel)", { local: true }),
  mm("gemini/gemini-2.5-flash-audio", "transcription", "Gemini Flash (ses)"),
  mm("huggingface/musicgen", "music", "MusicGen", { needsKey: true }),
  mm("local/stable-audio", "music", "Stable Audio Open (yerel)", { local: true }),
];
const JOBS: T.MediaJob[] = [];
const ph = (label: string, color = "#8b7bff") => "data:image/svg+xml;utf8," + encodeURIComponent(`<svg xmlns='http://www.w3.org/2000/svg' width='512' height='512'><defs><linearGradient id='g' x1='0' y1='0' x2='1' y2='1'><stop offset='0' stop-color='${color}'/><stop offset='1' stop-color='#0d0d10'/></linearGradient></defs><rect width='512' height='512' fill='url(#g)'/><text x='256' y='270' fill='white' fill-opacity='.8' font-family='sans-serif' font-size='22' text-anchor='middle'>${label}</text></svg>`);
const COLORS = ["#8b7bff", "#22d3ee", "#34d399", "#f472b6", "#fbbf24"];

async function runJob(job: T.MediaJob, req: T.MediaRequest, idx: number) {
  const emitJob = () => emit({ type: "status", topic: "media_job", payload: clone(job) });
  await sleep(300 + idx * 250);
  if (job.status === "cancelled") return;
  job.status = "running"; job.progress = 0; emitJob();
  for (let p = 10; p <= 100; p += 15 + Math.floor(Math.random() * 10)) {
    await sleep(350 + Math.random() * 300);
    if ((job.status as T.MediaJobStatus) === "cancelled") { emitJob(); return; }
    job.progress = Math.min(p, 95) / 100; emitJob();
  }
  job.status = "succeeded"; job.progress = 1; job.finishedAt = now();
  const n = req.count ?? 1;
  if (job.kind === "image") job.assets = Array.from({ length: n }, (_, i) => ({ path: ph(`${job.model.split("/")[1]} #${i + 1}`, COLORS[(idx + i) % COLORS.length]), mime: "image/svg+xml", width: 512, height: 512 }));
  else if (job.kind === "transcription") job.assets = [{ path: "transcript.txt", mime: "text/plain", text: "Bu bir örnek transkripsiyon çıktısıdır. Toplantı gündemi üç maddeden oluşuyordu: bütçe, takvim ve sorumluluklar." }];
  else job.assets = [{ path: `output-${job.id}.${job.kind === "video" ? "mp4" : "mp3"}`, mime: job.kind === "video" ? "video/mp4" : "audio/mpeg", durationSecs: req.durationSecs ?? 8 }];
  emitJob();
}

// ------------------------------------------------------------------ gateway / channels / automations
let GW_CFG: T.GatewayConfig = { enabled: true, host: "127.0.0.1", port: 11500, apiKeys: ["pm-sk-9f3a2c71d0e84b6a"], mcpServer: true };
let GW_SERVED = 128;
const gwStatus = (): T.GatewayStatus => ({ running: GW_CFG.enabled, url: GW_CFG.enabled ? `http://${GW_CFG.host}:${GW_CFG.port}` : null, requestsServed: GW_SERVED, error: null });
let CHANNELS: T.ChannelStatus[] = [
  { config: { id: "ch_tg", kind: "telegram", name: "Telegram botum", enabled: true, agentProfileId: null, target: { type: "auto", tags: ["free"] }, allowFrom: ["@ornek_kullanici"], requireMention: false, settings: {} }, connected: true, messagesHandled: 42, pendingPairings: [["482913", "Mehmet K."]] },
  { config: { id: "ch_dc", kind: "discord", name: "Ekip Discord", enabled: false, agentProfileId: null, target: null, allowFrom: [], requireMention: true, settings: {} }, connected: false, messagesHandled: 0, pendingPairings: [] },
];
let AUTOS: T.Automation[] = [
  { id: "au_1", name: "Sabah özeti", enabled: true, schedule: { type: "cron", expr: "0 9 * * 1-5" }, prompt: "Dünkü commitleri ve açık PR'ları özetle.", target: { type: "auto", tags: ["free"] }, cwd: "C:/Projects/app", delivery: { type: "notification" }, activeHours: null, allowSilent: true, lastRunAt: now() - 20 * 3_600_000, nextRunAt: now() + 3 * 3_600_000, lastResult: "3 PR açık, 12 commit." },
  { id: "au_2", name: "Heartbeat kontrolü", enabled: true, schedule: { type: "every", minutes: 30 }, prompt: "Görev listesinde yapılacak bir şey var mı? Yoksa NO_REPLY yaz.", agentProfileId: null, target: { type: "preset", slug: "fast-free" }, delivery: { type: "session", sessionId: null }, activeHours: "09:00-18:00", allowSilent: true, lastRunAt: now() - 1_800_000, nextRunAt: now() + 600_000, lastResult: "NO_REPLY" },
  { id: "au_3", name: "Deploy webhook", enabled: false, schedule: { type: "webhook" }, prompt: "Gelen payload'u analiz et ve özetle.", target: { type: "auto", tags: [] }, delivery: { type: "channel", channelId: "ch_tg", to: null }, activeHours: null, allowSilent: false, lastRunAt: null, nextRunAt: null, lastResult: null },
];

// ------------------------------------------------------------------ local runtimes / CLIs
const RUNTIMES: T.LocalRuntime[] = [
  { id: "ollama", name: "Ollama", baseUrl: "http://127.0.0.1:11434", running: true, installed: true, models: ["qwen3:8b", "llama3.2:3b", "gemma3:12b"], installUrl: "https://ollama.com/download" },
  { id: "lmstudio", name: "LM Studio", baseUrl: "http://127.0.0.1:1234", running: false, installed: true, models: [], installUrl: "https://lmstudio.ai" },
  { id: "llamacpp", name: "llama.cpp", baseUrl: "http://127.0.0.1:8080", running: false, installed: false, models: [], installUrl: "https://github.com/ggml-org/llama.cpp/releases" },
  { id: "vllm", name: "vLLM", baseUrl: "http://127.0.0.1:8000", running: false, installed: false, models: [], installUrl: "https://docs.vllm.ai/en/latest/getting_started/installation.html" },
  { id: "jan", name: "Jan", baseUrl: "http://127.0.0.1:1337", running: false, installed: false, models: [], installUrl: "https://jan.ai/download" },
];

// ------------------------------------------------------------------ handlers
const substitute = (tr: T.McpTransport, params: Record<string, string>): T.McpTransport => {
  const sub = (s: string) => s.replace(/\{(\w+)\}/g, (_, k) => params[k] ?? "");
  if (tr.type === "stdio") {
    const env: Record<string, string> = { ...tr.env };
    for (const [k, v] of Object.entries(params)) if (/^[A-Z0-9_]+$/.test(k)) env[k] = v;
    return { ...tr, args: tr.args.map(sub), env };
  }
  return tr;
};

export const handlers: Record<string, Handler> = {
  list_models: () => clone(MODELS.filter((x) => { const p = findProv(x.provider); return !p || p.enabled; })),
  refresh_models: async () => { await sleep(700); recount(); return clone(MODELS); },
  model_stats: () => clone(STATS),
  list_providers: () => { recount(); return clone(PROVIDERS); },
  set_provider_enabled: ({ providerId, enabled }) => { const p = findProv(providerId); if (p) { p.enabled = enabled; if (enabled && p.health === "unknown") p.health = p.keys.length || p.config.auth !== "api_key" ? "ok" : "no_key"; } },
  add_provider_key: ({ providerId, label, key }) => {
    const p = findProv(providerId); if (!p) throw new Error("unknown provider");
    if (p.keys.some((k) => k.label === label)) throw new Error("Bu etiket zaten var");
    const info: T.KeyInfo = { providerId, label, masked: `${String(key).slice(0, 4)}…${String(key).slice(-4)}`, priority: p.keys.length, enabled: true };
    p.keys.push(info); p.enabled = true; p.health = "ok"; return clone(info);
  },
  remove_provider_key: ({ providerId, label }) => { const p = findProv(providerId); if (p) { p.keys = p.keys.filter((k) => k.label !== label).map((k, i) => ({ ...k, priority: i })); if (!p.keys.length && p.config.auth === "api_key") p.health = "no_key"; } },
  set_key_priority: ({ providerId, label, priority }) => {
    const p = findProv(providerId); if (!p) return;
    const k = p.keys.find((x) => x.label === label); if (!k) return;
    p.keys = p.keys.filter((x) => x !== k); p.keys.splice(Math.max(0, Math.min(priority, p.keys.length)), 0, k); p.keys.forEach((x, i) => (x.priority = i));
  },
  test_provider: async ({ providerId }) => {
    await sleep(900); const p = findProv(providerId); if (!p) throw new Error("unknown provider");
    if (p.config.auth === "api_key" && !p.keys.length) { p.health = "no_key"; p.lastError = "API anahtarı yok"; }
    else if (p.health === "not_installed") p.lastError = "Kurulu değil";
    else { p.health = "ok"; p.lastError = null; }
    return clone(p);
  },
  save_custom_provider: ({ config }) => {
    const ex = findProv(config.id);
    if (ex) ex.config = config;
    else PROVIDERS.push({ config: { ...config, builtin: false }, enabled: true, health: "unknown", keys: [], modelCount: config.defaultModels.length, requestsToday: 0, tokensToday: 0 });
    for (const dm of config.defaultModels as T.ModelInfo[]) if (!MODELS.some((x) => x.provider === config.id && x.id === dm.id)) MODELS.push({ ...dm, provider: config.id });
  },
  delete_custom_provider: ({ providerId }) => { PROVIDERS = PROVIDERS.filter((p) => p.config.id !== providerId || p.config.builtin); MODELS = MODELS.filter((x) => !!findProv(x.provider)); },
  list_presets: () => clone(PRESETS),
  save_preset: ({ preset }) => {
    const i = PRESETS.findIndex((p) => p.slug === preset.slug);
    const saved: T.Preset = { ...preset, version: i >= 0 ? PRESETS[i].version + 1 : 1, updatedAt: now() };
    if (i >= 0) PRESETS[i] = saved; else PRESETS.push(saved);
    return clone(saved);
  },
  delete_preset: ({ slug }) => { PRESETS = PRESETS.filter((p) => p.slug !== slug); },
  detect_local_runtimes: () => clone(RUNTIMES),
  pull_local_model: ({ runtimeId, model }) => {
    (async () => {
      const steps = ["pulling manifest", "pulling layers", "verifying sha256"];
      for (let p = 0; p <= 100; p += 8) {
        await sleep(220);
        emit({ type: "status", topic: "pull", payload: { runtimeId, model, status: p < 20 ? steps[0] : p < 90 ? steps[1] : steps[2], progress: p / 100, done: false } });
      }
      const rt = RUNTIMES.find((r) => r.id === runtimeId);
      if (rt && !rt.models.includes(model)) { rt.models.push(model); MODELS.push(m("ollama", model, model, 32768, { pricing: { type: "local" }, free: true, tags: ["local"] })); }
      emit({ type: "status", topic: "pull", payload: { runtimeId, model, status: "success", progress: 1, done: true } });
    })();
  },
  detect_cli_bridges: () => [
    { id: "claude", command: "claude", installed: true, loggedIn: true, version: "2.1.4" },
    { id: "codex", command: "codex", installed: true, loggedIn: false, version: "0.58.0" },
    { id: "gemini", command: "gemini", installed: false, loggedIn: null, version: null },
  ],
  usage_summary: ({ query }) => summarize(query ?? {}),
  recent_usage: ({ limit }) => clone(USAGE.slice(0, limit ?? 100)),

  list_mcp_servers: () => clone(MCP),
  save_mcp_server: async ({ config }) => {
    await sleep(300);
    const st = mkMcpStatus(config, config.enabled ? "running" : "disabled");
    const i = MCP.findIndex((s) => s.config.name === config.name);
    if (i >= 0) MCP[i] = st; else MCP.push(st);
    return clone(st);
  },
  delete_mcp_server: ({ name }) => { MCP = MCP.filter((s) => s.config.name !== name); },
  set_mcp_server_enabled: ({ name, enabled }) => {
    const s = MCP.find((x) => x.config.name === name); if (!s) return;
    Object.assign(s, mkMcpStatus({ ...s.config, enabled }, enabled ? "starting" : "disabled"));
    emit({ type: "status", topic: "mcp", payload: clone(s) });
    if (enabled) setTimeout(() => { Object.assign(s, mkMcpStatus(s.config, name === "internal-docs" ? "error" : "running")); emit({ type: "status", topic: "mcp", payload: clone(s) }); }, 1200);
  },
  restart_mcp_server: async ({ name }) => {
    const s = MCP.find((x) => x.config.name === name); if (!s) throw new Error("not found");
    Object.assign(s, mkMcpStatus(s.config, "starting")); emit({ type: "status", topic: "mcp", payload: clone(s) });
    await sleep(900);
    Object.assign(s, mkMcpStatus(s.config, s.config.name === "internal-docs" ? "error" : "running")); emit({ type: "status", topic: "mcp", payload: clone(s) });
    return clone(s);
  },
  mcp_catalog: () => clone(MCP_CATALOG),
  install_mcp_from_catalog: async ({ catalogId, params }) => {
    const e = MCP_CATALOG.find((c) => c.id === catalogId); if (!e) throw new Error("catalog entry not found");
    await sleep(500);
    let name = e.id; let n = 2; while (MCP.some((s) => s.config.name === name)) name = `${e.id}-${n++}`;
    const st = mkMcpStatus({ name, transport: substitute(e.transport, params ?? {}), enabled: true, autoApprove: [], timeoutSecs: 60, catalogId: e.id });
    MCP.push(st); return clone(st);
  },
  import_mcp_json: ({ json }) => {
    let obj: any; try { obj = JSON.parse(json); } catch { throw new Error("Geçersiz JSON"); }
    const servers = obj.mcpServers ?? obj.servers ?? obj; const out: T.McpServerStatus[] = [];
    for (const [name, v] of Object.entries<any>(servers)) {
      if (!v || typeof v !== "object") continue;
      const transport: T.McpTransport = v.command ? { type: "stdio", command: v.command, args: v.args ?? [], env: v.env ?? {} } : { type: v.type === "sse" ? "sse" : "streamable_http", url: v.url ?? v.serverUrl ?? "", headers: v.headers ?? {} };
      const st = mkMcpStatus({ name, transport, enabled: !v.disabled, autoApprove: v.autoApprove ?? [], timeoutSecs: v.timeout ?? null });
      const i = MCP.findIndex((s) => s.config.name === name); if (i >= 0) MCP[i] = st; else MCP.push(st);
      out.push(st);
    }
    if (!out.length) throw new Error("JSON içinde sunucu bulunamadı");
    return clone(out);
  },

  list_media_models: () => clone(MEDIA_MODELS),
  generate_media: ({ request }) => {
    const req = request as T.MediaRequest; const batchId = id("batch"); const kind: T.MediaKind = req.kind ?? "image";
    const jobs = req.models.map((model): T.MediaJob => ({ id: id("job"), batchId, kind, model, prompt: req.prompt, status: "queued", progress: 0, assets: [], createdAt: now(), costUsd: null }));
    JOBS.unshift(...jobs);
    jobs.forEach((j, i) => { runJob(j, req, i); });
    return clone(jobs);
  },
  list_media_jobs: ({ limit }) => clone(JOBS.slice(0, limit ?? 200)),
  cancel_media_job: ({ jobId }) => { const j = JOBS.find((x) => x.id === jobId); if (j && (j.status === "queued" || j.status === "running")) { j.status = "cancelled"; j.finishedAt = now(); } },

  gateway_status: () => gwStatus(),
  get_gateway_config: () => clone(GW_CFG),
  save_gateway_config: ({ config }) => { GW_CFG = clone(config); return gwStatus(); },
  list_channels: () => clone(CHANNELS),
  save_channel: ({ config, secret }) => {
    const i = CHANNELS.findIndex((c) => c.config.id === config.id);
    const st: T.ChannelStatus = { config, connected: config.enabled && (i >= 0 || !!secret || config.kind === "webhook"), messagesHandled: i >= 0 ? CHANNELS[i].messagesHandled : 0, pendingPairings: i >= 0 ? CHANNELS[i].pendingPairings : [] };
    if (i >= 0) CHANNELS[i] = st; else CHANNELS.push(st);
    return clone(st);
  },
  delete_channel: ({ id: cid }) => { CHANNELS = CHANNELS.filter((c) => c.config.id !== cid); },
  approve_pairing: ({ channelId, code }) => {
    const c = CHANNELS.find((x) => x.config.id === channelId); if (!c) return;
    const p = c.pendingPairings.find(([cd]) => cd === code); c.pendingPairings = c.pendingPairings.filter(([cd]) => cd !== code);
    if (p) c.config.allowFrom.push(p[1]);
  },
  list_automations: () => clone(AUTOS),
  save_automation: ({ automation }) => {
    const a: T.Automation = { ...automation, id: automation.id || id("au") };
    if (a.enabled && a.schedule.type === "every") a.nextRunAt = now() + a.schedule.minutes * 60_000;
    else if (a.enabled && a.schedule.type === "cron") a.nextRunAt = now() + 3_600_000;
    else if (a.schedule.type === "at") a.nextRunAt = a.schedule.atMs;
    const i = AUTOS.findIndex((x) => x.id === a.id); if (i >= 0) AUTOS[i] = a; else AUTOS.push(a);
    return clone(a);
  },
  delete_automation: ({ id: aid }) => { AUTOS = AUTOS.filter((a) => a.id !== aid); },
  run_automation_now: ({ id: aid }) => {
    const a = AUTOS.find((x) => x.id === aid); if (a) { a.lastRunAt = now(); a.lastResult = "Elle çalıştırıldı — tamam."; }
    GW_SERVED++; return id("run");
  },
};

// ------------------------------------------------------------------ fallbacks (mock-core handlers take priority when they exist)
let SETTINGS: T.AppSettings = {
  theme: "dark", language: "tr", defaultTarget: { type: "auto", tags: ["free"] }, defaultPlanTarget: null,
  routing: { sort: "free_first", order: [], only: [], ignore: [], allowFallbacks: true, requireCapabilities: true, freeOnly: false },
  autoApprove: { readProject: true, readAll: false, editProject: false, editAll: false, executeSafe: true, executeAll: false, browser: false, network: false, mcp: false, mcpToolAllowlist: [], notify: true, yolo: false },
  checkpointsEnabled: true,
  aliases: [{ handle: "claude", target: { type: "model", model: "claude-cli/claude-sonnet-4-5", fallbacks: [] } }, { handle: "free", target: { type: "auto", tags: ["free"] } }, { handle: "local", target: { type: "model", model: "ollama/qwen3:8b", fallbacks: [] } }],
  globalInstructions: "", mediaOutputDir: null, sendWithEnter: true,
};
let AGENTS: T.AgentProfile[] = [
  { id: "agent_coder", handle: "coder", name: "Coder", description: "Kod yazar ve düzenler.", target: { type: "preset", slug: "deep-coder" }, systemPrompt: "You are a careful senior engineer.", tools: [], mcpServers: [], color: "#8b7bff", icon: null, builtin: true },
  { id: "agent_researcher", handle: "researcher", name: "Researcher", description: "Web'de araştırır, kaynak verir.", target: { type: "auto", tags: ["free"] }, systemPrompt: "Research thoroughly and cite sources.", tools: ["web_fetch", "web_search"], mcpServers: [], color: "#22d3ee", icon: null, builtin: true },
];
Object.assign(handlers, {
  get_settings: () => clone(SETTINGS),
  update_settings: ({ settings }: { settings: T.AppSettings }) => { SETTINGS = clone(settings); return clone(SETTINGS); },
  app_info: () => ({ version: "0.1.0", dataDir: "C:\\Users\\you\\AppData\\Roaming\\Polymind", platform: "windows" }),
  list_agents: () => clone(AGENTS),
  save_agent: ({ agent }: { agent: T.AgentProfile }) => { const i = AGENTS.findIndex((a) => a.id === agent.id); if (i >= 0) AGENTS[i] = agent; else AGENTS.push(agent); return clone(agent); },
  delete_agent: ({ id: aid }: { id: string }) => { AGENTS = AGENTS.filter((a) => a.id !== aid || a.builtin); },
  create_session: ({ args }: { args: T.CreateSessionArgs }) => ({ id: id("s"), title: args.title ?? "Chat", kind: args.kind ?? "chat", target: args.target ?? { type: "auto", tags: [] }, compareModels: args.compareModels ?? [], mode: "act", routing: SETTINGS.routing, createdAt: now(), updatedAt: now(), archived: false, pinned: false, costUsd: 0, totalTokens: 0 }),
});
