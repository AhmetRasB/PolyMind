# Provider catalog audit (M5) - checked 2026-12-21

Output (2026-12-21): merged into `catalog/providers.json` (47 providers, 120 default models); the `providers.next.json` draft was deleted after the merge.
Legend: ✔ verified, ✎ changed, ? unverifiable (kept best guess, flagged in `freeTier.notes`/description), ✖ removed, ＋ added.
Method: live curl of keyless endpoints (OpenRouter, NVIDIA, SambaNova, OVH, Chutes, HF router, Novita, LLM7, Vercel, Pollinations) plus official docs via fetch. Facts from docs were read through a summarising fetcher, so numeric limits are second-hand. Dates below are all 2026-12-21.

Big picture: the 2025 model lineup is almost entirely gone (gpt-6.x, claude 5.x, gemini 3.x, glm-5.x, kimi-k3, deepseek-v4.x ...). Every `defaultModels` list was replaced from live lists or docs.

| id | status | key facts and sources |
|---|---|---|
| nvidia | ✎ | /v1/models public, 33 ids (curl integrate.api.nvidia.com/v1/models). Old llama-3.x/deepseek-r1 ids gone; replaced with nemotron-3.x, kimi-k3.1-pro, glm-5.3-flash, qwen4 etc. Free (Developer Program), ~40 rpm user-reported only (forums.developer.nvidia.com/t/nvidia-nim-faq/300317). Tool/vision flags ?. |
| groq | ✎ | docs console.groq.com/docs/models + /rate-limits. Models now gpt-oss-120b/20b, llama-3.3-70b-versatile, llama-3.1-8b-instant, qwen3.8-27b, minimax-m2.7, muse-spark-open. llama-4/kimi-k2/qwen3-32b gone. Limits 10 rpm/100 rpd/8K tpm/200K tpd for gpt-oss/qwen (table labelled Developer-base; exact free limits need login) ?. Base URL confirmed by OpenAI-style 401. |
| cerebras | ✎ | inference-docs.cerebras.ai/support/rate-limits, /models/overview. Free tier is now $5 credit / 30 days needing a verified payment method, so tier free to paid. Only gpt-oss-120b, qwen-3.8-27b, inkling-2-small. /models needs key (403). |
| sambanova | ✎ | docs.sambanova.ai/docs/en/models/rate-limits; public /v1/models = 4 models. Free tier only gpt-oss-120b + gemma-4-31B-it, 20 rpm/20 rpd/200K tpd. |
| gemini | ✎ | docs moved to aistudio.google.com/docs (ai.google.dev 301). Free models gemini-3.8-flash, 3.6-flash, 3.5-flash-lite, 3.1-flash-lite, 3-flash-preview, helium; 2.5-* deprecated; Pro/gemini-4 paid. Numeric limits only in dashboard ?. Key page URL from memory ?. |
| openrouter | ✎ | openrouter.ai/docs/api-reference/limits; public /api/v1/models (480 models, 14 :free). Limits 20 rpm; 50 rpd (<10 credits) or 1000 rpd. Old :free ids (llama-3.3, qwen3-coder, deepseek-r1...) all gone. |
| mistral | ✎ ? | docs.mistral.ai/deployment/laplateforme/tier: Free mode = no API usage (HTTP 402) per official doc; third parties disagree. tier free to paid, ids need a live key to confirm ?. "Experiment" plan name gone. |
| github | ✖ | GitHub Models fully retired 2026-07-30 (docs.github.com/en/github-models). models.github.ai now returns plain "OK". Removed. |
| cloudflare | ✎ ? | developers.cloudflare.com/workers-ai/platform/pricing + /limits + /configuration/open-ai-compatibility. 10,000 neurons/day, 300 rpm text. No /models on compat path (405). Only gpt-oss ids confirmed; other @cf ids inferred; free-eligibility per model ?. |
| huggingface | ✎ | huggingface.co/docs/inference-providers/pricing: free accounts get $0 credits, tier free to paid. Public /v1/models 110 models. |
| sambanova/together | together ✎ | api.together.ai/v1 (docs.together.ai quickstart); >= $15 purchase before key; -Free models gone; no free tier. List needs key. |
| cohere | ✎ | docs.cohere.com/docs/rate-limits, /models. Trial 20 rpm, 1000 calls/month. Models command-a-plus-05-2026 etc. Host api.cohere.com (cohere.ai also works). Commercial-use clause ?. |
| chutes | ✎ | public /v1/models (25, all priced); pricing page: prepaid balance. tier free to paid. |
| pollinations | ✎ | text.pollinations.ai/models: single anonymous model openai-fast ("GPT-6 Luna"); keyless POST worked. New gateway gen.pollinations.ai/v1 needs sk_ key (enter.pollinations.ai). rpm unknown ?. |
| openai | ✎ | developers.openai.com/api/docs/models: gpt-6.3-astra, gpt-6.2-sol, gpt-6.1-terra, gpt-6-luna (1.05M ctx). Docs moved from platform.openai.com. /chat/completions still served? ?. |
| anthropic | ✎ | platform.claude.com/docs/en/about-claude/models/overview: claude-fable-5-2, opus-5-5, sonnet-5-5, haiku-5-5 (1M ctx). console.anthropic.com renamed platform.claude.com. Bearer auth primary, x-api-key legacy, anthropic-version header required (example 2026-10-21): provider code must be checked. |
| deepseek | ✎ | api-docs.deepseek.com/quick_start/pricing: deepseek-flash, deepseek-v4-pro (1M ctx). deepseek-chat/reasoner not listed. |
| xai | ✎ | docs.x.ai redirects to docs.grok.com; grok-4.7/4.3/4.20-*. api.x.ai still 401s (alive). Free credits ?. |
| moonshot | ✎ | platform.moonshot.ai redirects to platform.kimi.ai. kimi-k3.1-pro, -highspeed, kimi-k3; k2.x deprecated. |
| qwen | ✎ | alibabacloud.com/help/en/model-studio/model-pricing: qwen4-max, qwen3.7-plus, qwen3.8-flash; 1M free tokens/model, 90 days. Context for plus = 256K. |
| zhipu | ✎ | docs.z.ai/guides/overview/pricing: Free = GLM-4.7-Flash, GLM-4.5-Flash, GLM-4.6V-Flash; GLM-5.4 flagship. glm-4.5-air/4.5v/4.6 not on pricing page. Host unreachable from here ?. |
| minimax | ✎ | platform.minimax.io/docs/guides/pricing-paygo: MiniMax-M4, M3.1-Flash, M3 (M2 gone). |
| perplexity | ✎ ? | docs.perplexity.ai/docs/orchestrator/models: chat path moved to /orchestrator/v1/chat/completions; sonar* ids not on current docs. |
| fireworks | ✎ ? | docs.fireworks.ai rate-limits: no-payment accounts 10 rpm. Old model ids unverifiable (list needs key). |
| azure | ✎ | learn.microsoft.com v1 lifecycle: base unchanged, `api-key` header; docs URL moved to ai-foundry. |
| vercel | ✎ | public /v1/models (549). Free monthly credit amount ?. Old claude-sonnet-4.5/gpt-5/grok-4 ids replaced. |
| ollama | ✔ ✎ | docs.ollama.com/api/openai-compatibility; docsUrl changed to docs.ollama.com. |
| lmstudio | ✔ ✎ | lmstudio.ai/docs/developer; native /api/v1/models gives vision/tool capabilities. |
| llamacpp | ✎ | llama.cpp README: default port 9931 (was 8080). |
| vllm | ? | port 8000 from memory; docs URL updated. |
| jan | ✎ | docs.jan.ai/desktop/api-server: 127.0.0.1:1337; /v1/models unconfirmed ?. |
| claude-cli | ✎ | code.claude.com/docs/en/headless + /legal-and-compliance: aliases default/opus/sonnet/haiku/fable. Third-party apps must not handle subscription credentials; spawn user's own `claude`. |
| codex-cli | ✎ | learn.chatgpt.com/docs (developers.openai.com/codex redirects): `codex exec --json`; models gpt-6.x. |
| gemini-cli | ✎ | README: no free tier / Google AI plans since 2026-06-18; replaced by Antigravity CLI. |
| ＋ ovh | ＋ | public /v1/models (33). Anonymous 2 rpm/IP/model; keys need payment method. docs.ovhcloud.com. |
| ＋ llm7 | ＋ | api.llm7.io/v1 anonymous POST returned 200; docs say token required; limits ?. |
| ＋ scaleway | ＋ ? | api.scaleway.ai/v1 (401 keyless); 1M free tokens ?; docs blocked. |
| ＋ nebius | ＋ ? | Token Factory (renamed from AI Studio), api.tokenfactory.nebius.com/v1; ~$1 trial ?. |
| ＋ novita | ＋ | public /v3/openai/models (47); no free models; credit amount ?. |
| ＋ hyperbolic | ＋ | api.hyperbolic.ai/inference/v1; >= $5 required. |
| ＋ ollama-cloud, localai, docker-model-runner, lemonade | ＋ | docs.ollama.com/cloud (ollama.com Bearer key), localai.io, docs.docker.com/ai/model-runner (12434, /engines/v1), lemonade-server.ai (13305). |
| ＋ antigravity-cli, grok-cli, qwen-code, copilot-cli | ＋ | agy / grok / qwen / copilot; headless flags in each description. cursor-agent merged into Grok Build (`agent`/`grok`), so no separate entry. |
| kluster | ✖ (never in catalog) | Inference EOL 2025-07-17; hosts do not resolve. Not added. |

## Summary of changes
- Removed: github (retired). Not added: kluster (dead).
- Tier changes: cerebras, mistral, huggingface, chutes, together free to paid; zhipu paid to free.
- Added 15: ovh, llm7, scaleway, nebius, novita, hyperbolic, ollama-cloud, localai, docker-model-runner, lemonade, antigravity-cli, grok-cli, qwen-code, copilot-cli, (plus llm7 keyless).
- URL/host moves: console.anthropic.com to platform.claude.com; docs.claude.com to platform.claude.com/docs; platform.moonshot.ai to platform.kimi.ai; ai.google.dev to aistudio.google.com/docs; docs.x.ai to docs.grok.com; developers.openai.com for OpenAI and Codex (learn.chatgpt.com); api.together.xyz to api.together.ai; api.hyperbolic.xyz to api.hyperbolic.ai; cohere.ai to cohere.com; Perplexity chat path /orchestrator/v1.
- Not in catalog (no data): Mistral Vibe, Kiro CLI, Amp, opencode, Droid (headless flags partly UNVERIFIED), KoboldCpp (port 5001), text-generation-webui.

## Code-impact notes for engineers
- Anthropic provider should send `Authorization: Bearer` (x-api-key still accepted) plus `anthropic-version`.
- Cloudflare compat path has no `/models`; rely on defaultModels. Perplexity chat path differs from the usual `/v1/chat/completions` (base ends at /orchestrator/v1).
- OVH, LLM7, Pollinations work anonymously; auth `none` for the last two means users cannot paste an optional key (LLM7 sets apiKeyEnv only).
- Azure needs `api-key` header rather than Bearer.
- Public model-list endpoints with rich metadata: OpenRouter, HF router, Chutes, Novita, LLM7, OVH, SambaNova, Vercel, LM Studio (/api/v1/models), llama.cpp.
- Provider ids and model ids with `:` or `@` (`gemma4:31b`, `@cf/...`) rely on ModelRef splitting at the first `/` only.

## Unverified, worth a human look
Groq real free limits; Mistral free API; Gemini numeric limits; Scaleway/Nebius/Fireworks/Novita/xAI/Vercel free credit sizes; Cloudflare free-eligible model list; OpenAI chat-completions still served; Perplexity Sonar ids and auth; Z.ai/Hyperbolic list formats; per-model tool/vision flags for NVIDIA, Cerebras, SambaNova, OVH (flags there are best guesses).

---

# Free-API sweep (2026-12-21, second pass) - breadth for the multi-model debate mode

Catalog now 50 providers / 149 default models (83 free-priced, excluding CLI bridges). Facts from official docs/public endpoints; limits second-hand where noted.

| id | status | key facts and sources |
|---|---|---|
| openrouter | ✎ | Live public /api/v1/models (480): 13 free chat entries in defaults (12 `:free` + `openrouter/free` router), with context/tools/vision/reasoning flags from `supported_parameters`. Skipped `~` alias ids and Lyria music models. Attribution headers now `HTTP-Referer: https://github.com/AhmetRasB/PolyMind`, `X-Title: Polymind`; provider routing object `{"allow_fallbacks":true}` sent on every request; reasoning sent as `reasoning:{effort}`. Limits 20 rpm / 50 rpd (1000 rpd after >=10 credits). |
| cerebras | ✎ | inference-docs.cerebras.ai/support/rate-limits: $5 trial credit, 30 days, verified payment method; moved to tier `free` on the owner's decision (2026-12-21) because it is a goal provider; the description states plainly that it is a trial needing a payment method, and it stays inactive until the user adds a key. Per-model trial limits in notes. |
| requesty | ＋ | docs.requesty.ai: base `https://router.requesty.ai/v1` (EU `router.eu.requesty.ai/v1`), Bearer key, public /v1/models (831). 4 free-priced models (gemma-4-31b-it, nemotron-3-ultra, 3.5-lightning, 3-nano-omni) work with zero balance and no card; daily request cap unpublished (429). |
| kilo | ＋ | kilo.ai/docs/gateway: `https://ai-gateway.kilo.ai/api/v1`; keyless POST to `kilo-auto/free` returned a completion (verified). Anonymous ~200 req/h/IP per Kilo docs (second-hand). 9 free models in defaults, rotating set; free providers may log prompts. Auth `none` + optional KILO_API_KEY. |
| opencode | ＋ | opencode.ai/docs/zen: base `https://opencode.ai/inference/openai/v1`, public /models (11 free-priced: big-pickle, mimo-v2.6-flash-free, deepseek-v4.1-flash-free, iceman, nemotron x2, hy4-flash, subq-savant, muse-ember, flint, jev). Limited-time promos; keyless calls hit FreeUsageLimitError; training/retention differs per model. Tool flags assumed (?). |
| mistral | ✔ (unchanged) | docs.mistral.ai tier page re-read: free mode excludes API usage (402). Stays `paid`. |
| huggingface | ✔ (unchanged) | huggingface.co/docs/inference-providers/pricing: free users $0 monthly credits (PRO $2). Stays `paid`. |
| venice | ✖ not added | docs.venice.ai/overview/pricing: "no unmetered API tier", no free models. |
| siliconflow | ✖ not added ? | Official docs do not list free models/base URL; aggregators conflict (international site reportedly only a $1 credit). Needs a human look. |
| zenmux, llmgateway, glama | ✖ not added ? | Public model lists reachable, but no official free tier confirmed (glama/zenmux/llmgateway docs silent); OpenRouter-style free-priced entries seen only in Glama (`ling-3.1-flash`) unverified. |
| pollinations | ✎ note | Anonymous legacy endpoint text.pollinations.ai/openai still works (openai-fast); the new gen.pollinations.ai/v1 now demands a key (enter.pollinations.ai/keys). Catalog base unchanged. |
| deepinfra, featherless, aimlapi, targon, nebius, scaleway, hyperbolic, together, fireworks, novita, inference.net | ✖ no free tier found | deepinfra/featherless/aimlapi public lists have no zero-priced models; targon models endpoint returns 410 (dead). Nebius/Scaleway/Hyperbolic/Fireworks remain paid or trial-credit (already catalogued). |
| puter | ✖ not added | User-pays JS SDK, no OpenAI-compatible server endpoint for third-party apps. |
| gpt4free-style proxies, shared keys | ✖ excluded by policy | Unofficial or ToS-violating. |

Not re-checked in depth this pass (kept as audited above): Groq, NVIDIA NIM, Gemini (AI Studio rate-limit page lists numeric free limits only for Live/Transcribe/Decision models; text-model free limits are dashboard-only), Cloudflare, SambaNova, Cohere trial, Z.ai (free: glm-4.7-flash, glm-4.5-flash, glm-4.6v-flash), DashScope, Tencent Hunyuan, Baidu Qianfan.

## Adapter change
`pm-providers`: `extra_headers` entries whose key starts with `body.` are no longer sent as HTTP headers; their value (JSON) is merged into the request body of openai-compatible calls, never overriding core fields (`http::EXTRA_BODY_PREFIX`, test `extra_body_options_merge_into_request`). Used for OpenRouter `body.provider`. Users can edit it in a custom provider (e.g. add `"sort":"throughput"`, `"data_collection":"deny"` - the latter excludes most free endpoints). `pm-router` test updated: keyless providers list now includes `kilo`.
