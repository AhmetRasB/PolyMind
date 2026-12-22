> Date: 2026-12-22. Copied verbatim from the research session scratchpad so roadmap links stay valid; the text below the line is unchanged.
> How it was produced: one AI research agent read each provider's own site through a summarising fetcher and sent a few direct requests from this machine (rows marked LIVE); community lists were used as leads only.
> How far to trust it: Medium for rows marked LIVE, lower for the rest: numeric limits are second-hand and free tiers change weekly. Every provider must be probed with a real key before it enters the catalog (see ROADMAP stage S3).

---

# Free APIs Polymind does not have yet (checked 2026-12-22)

Scope: providers, media services and MCP servers with an official free tier or free models that are missing from
`catalog/providers.json` (50 entries), `catalog/media.json` (87) and `catalog/mcp.json` (53).

How this was checked
- Every row was read on the provider's own site or public endpoint on 2026-12-22. Docs pages were read through a
  summarising fetcher, so numeric limits are second-hand unless marked LIVE (a direct request from this machine).
- Community lists (mnfst/awesome-free-llm-apis, freeinference.dev, llms.free, free-ai-agent-stack) were used as leads only.
- Limits are written as limits. Where a provider expresses its free tier as account credit, the row says
  "one-time allowance" or "monthly allowance" and gives the provider's own usage equivalent when it states one.
- Excluded by policy: reverse-engineered proxies, shared keys, unauthorised resellers, Edge-TTS style endpoints,
  Pollinations `community/*` models (third-party relays of unknown origin).
- "Turkey" column is omitted: none of the pages read states Turkey availability either way. Region limits that
  are stated (mainland China verification, Singapore-only quotas, gmail-only sign-up) are in the terms column.
- Difficulty: Easy = catalog JSON only, existing adapter. Medium = small adapter change. Hard = new adapter.

Already rejected in `docs/catalog-audit/providers.md` (2026-12-21) and not repeated here: GitHub Models (retired),
Mistral free API, Hugging Face, Together, Chutes, Venice, DeepInfra, Featherless, AIMLAPI, Targon, Kluster, Puter,
ZenMux/LLMGateway/Glama, Stability image API.

---

## Recommended to add first (top 20)

| # | What | Why first | Difficulty |
|---|---|---|---|
| 1 | Gemini provider: add `gemini-4-hydrogen`, Gemma 4, `gemini-embedding-2` | Free on the AI Studio pricing page, provider already exists | Easy |
| 2 | OVHcloud keyless embeddings (`bge-m3`, `Qwen3-Embedding-8B`) | LIVE: `POST /v1/embeddings` answered 200 with no key; works with the existing OpenAI embedder | Easy |
| 3 | Pollinations keyed gateway `https://gen.pollinations.ai/v1` as a chat provider | LIVE list: 148 text models not marked paid-only with a free key; catalog only has the 1-model legacy host | Easy |
| 4 | Cloudflare Workers AI: more free models (image, TTS, STT, embeddings, reranker, chat) | Same daily allowance and adapter as the 4 entries already there | Easy |
| 5 | Jina AI: Reader, Search, embeddings, reranker + hosted MCP | Reader works with no key (20 RPM); a free key covers the rest; MCP answered LIVE | Easy to Medium |
| 6 | Voyage AI embeddings and rerankers | Largest free embedding allowance found (200M tokens per current model) | Easy (embed), Medium (rerank) |
| 7 | Cohere embed, rerank, transcribe, parse on the trial key users already have | Provider is in the catalog for chat only | Easy (embed), Medium (rest) |
| 8 | No-key documentation MCP servers: AWS Knowledge, Cloudflare Docs, OpenAI Docs, Google Developer Knowledge, GitMCP | All answered an MCP `initialize` LIVE without credentials | Easy |
| 9 | Firecrawl hosted MCP (keyless sessions) and cloud free plan | Catalog only has the self-hosted variant; keyless search/scrape/parse within daily limits | Easy |
| 10 | Vertex AI express mode | Gemini models for 90 days with a gmail account and no billing set-up | Medium |
| 11 | NVIDIA NIM embeddings, rerankers and image models on the existing key | 12 embedding + 7 rerank + 6 image models documented; key already supported | Easy (embed), Hard (image, rerank) |
| 12 | Deepgram speech-to-text and text-to-speech | Non-expiring starting allowance, no card (about 43,000 min of Nova-3) | Hard (new adapter) |
| 13 | LlamaParse (LlamaCloud) document parsing | Recurring monthly allowance (about 10,000 pages in fast mode) | Hard |
| 14 | Docling MCP (local document parsing) | MIT, runs locally, no key; fills the OCR/layout gap next to MarkItDown | Easy |
| 15 | Exa and Serper as built-in `web_search` backends | Exa: monthly allowance, no card. Serper: 2,500 queries, no card | Medium |
| 16 | Qdrant: MCP server in local mode + Qdrant Cloud free cluster | Local path needs no account; cloud free tier is permanent (1 GB RAM) | Easy (MCP) |
| 17 | Riza and Vercel Sandbox code execution | Both have recurring free quotas (Riza 100,000 requests/month; Vercel 5 CPU-hours/month) | Hard |
| 18 | Azure Speech free tier (F0) | Recurring monthly: 5 h speech-to-text, 0.5M neural TTS characters | Hard |
| 19 | AI Horde (image and text, anonymous key) | Only community-run free image API with an official anonymous key; queues are long | Hard (async polling) |
| 20 | OCR.space and MinerU OCR APIs | OCR.space 25,000 requests/month; MinerU 1,000 priority pages/day plus a keyless small-file endpoint | Hard |

---

## 1. Chat / LLM inference

| Candidate | Sign-up / key page | Docs | API style | What is free (as stated) | Terms that matter | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| Gemini 4 Hydrogen (`gemini-4-hydrogen`) | https://aistudio.google.com/apikey | https://aistudio.google.com/docs/models | Gemini (existing kind) | Input, output, caching free on the free tier | Free-tier content may be used to improve Google products | Easy | https://aistudio.google.com/docs/pricing (2026-12-22) |
| Gemma 4 on AI Studio | same | https://aistudio.google.com/docs/pricing | Gemini | Input, output, caching free; no Search grounding. Third-party figure: 30 RPM / 14,400 RPD (not on the official page) | Same data-use note | Easy; exact model ids not confirmed (docs/gemma returned 404) | https://aistudio.google.com/docs/pricing (2026-12-22) |
| Vertex AI express mode | https://console.cloud.google.com/vertex-ai/studio (Express Mode sign-up) | https://docs.cloud.google.com/vertex-ai/generative-ai/docs/start/express-mode/overview | Gemini API on the Vertex global endpoint, `x-goog-api-key` header | Up to 90 days, no billing info. Gemini 2.5 models 10 RPM; Gemini 3 models dynamic RPM | `@gmail.com` accounts only, new users only; access stops after 90 days unless billing is enabled; no Live API | Medium | same docs URL (2026-12-22) |
| Pollinations keyed gateway | https://enter.pollinations.ai | https://github.com/pollinations/pollinations/blob/main/APIDOCS.md | OpenAI-compatible `https://gen.pollinations.ai/v1` (also Anthropic-compatible) | LIVE: `/text/models` lists 312 models, 148 with `paid_only:false` (examples: `openai/gpt-6-luna`, `z-ai/glm-5.3`, `moonshotai/kimi-k3`, `nvidia/nemotron-3-ultra`). Size of the free daily grant per tier is NOT confirmed on an official page | `sk_` keys are secret (fine for a desktop app that stores the user's own key); `pk_` keys do not authenticate. Skip `community/*` ids | Easy | https://gen.pollinations.ai/text/models (LIVE 2026-12-22) |
| Nous Portal | https://portal.nousresearch.com | https://portal.nousresearch.com/api-docs | Not stated on the page (third-party lists say OpenAI-compatible) | Free plan = "free models only"; one free model shown (Upstage Solar Mini 4.5), "standard" rate limits | Base URL not confirmed | Easy once base URL is confirmed | https://portal.nousresearch.com (2026-12-22) |
| CLoD (LoD Technologies Inc.) | https://app.clod.io | https://clod.io | OpenAI-compatible `https://api.clod.io/v1`; MCP at `https://api.clod.io/mcp` | Site says "Free tier included" with a free-model list; numbers only from a community list (50 RPD, 200K TPD, 8K in / 2K out per request) | Aggregator that also hosts models; states no training on data (marketing copy, terms page not read) | Easy; low confidence on limits | https://clod.io (2026-12-22) |
| Dahl Inference | https://inference.dahl.global | same | OpenAI-compatible `https://inference.dahl.global/v1` | "First 100 million tokens free"; MiniMax M2.7, DeepSeek Flash, GLM 5.3 Flash | Operator not named on the page; decentralised GPU network. Read terms before adding | Easy; low confidence | https://inference.dahl.global (2026-12-22) |
| Alibaba Model Studio "Free quota only" switch (provider `qwen` exists) | https://modelstudio.console.alibabacloud.com | https://www.alibabacloud.com/help/en/model-studio/new-free-quota | OpenAI-compatible (existing) | About 1M tokens per model, 90 days, real-time inference only | Singapore region only. The "Free Quota Only" switch is off by default; with it off, usage continues as billed. Worth a hint in the provider note | Easy (note text only) | docs URL (2026-12-22) |
| Kiro CLI (AWS) as a CLI bridge | https://kiro.dev | https://kiro.dev/pricing/ | CLI login, like the other bridges | Free plan: 50 credits/month; Claude Sonnet 4.5, Haiku 4.5 and open-weight models | Page does not say whether headless CLI use is included on Free | Medium; headless flags unverified | https://kiro.dev/pricing/ (2026-12-22) |

Checked and NOT recommended
- Inception (Mercury): free tier exists, but the docs state the API is winding down and ends 2026-12-28. https://docs.inceptionlabs.ai/get-started/get-started
- Ollama Cloud: pricing page lists no free cloud usage (pay per token, 3 concurrent requests). Catalog tier `paid` is right. https://ollama.com/pricing
- Moonshot/Kimi: minimum recharge required before the API works. https://platform.kimi.ai/docs/pricing/limits
- Upstage: no free tier on the getting-started page. AI21: free terms not on the rate-limit page. Sarvam: small one-time sign-up allowance only.
- Vaaya: site describes a pay-per-call agent wallet, no free tier on the page (a community list claims one).
- Piston public API: no longer freely available since 2026-02-15 (see section 9).

Leads that could not be verified on an official page (do not add without a human check)
AMD Token Lab (`https://api.tokenlab.amd.com/v1`, AMD AI Developer Program, one-time 30-day allowance per key),
InferX, Aion Labs, AxForge, Runcrate, Inpherio, Synap, Speka, AIHubMix, ModelScope (2,000 RPD, needs Alibaba Cloud
binding and real-name verification), SiliconFlow (free models need real-name verification; international site unclear),
Baidu Qianfan free ERNIE Speed/Lite, Tencent Hunyuan new-user package, SCNet, OpenCSG, Gonka Broker.

---

## 2. Embeddings and rerankers

| Candidate | Key page | Docs | API style | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| OVHcloud AI Endpoints embeddings (provider `ovh` exists) | none needed | https://docs.ovhcloud.com/en/guides/public-cloud/ai-machine-learning/ai-endpoints-getting-started | OpenAI-compatible `/v1/embeddings` | LIVE: keyless request for `bge-m3` returned 200 with a vector. Also listed: `Qwen3-Embedding-8B`, `bge-multilingual-gemma2`. Anonymous rate about 2 requests/min per model per IP (from the catalog's own note) | EU-hosted | Easy | https://oai.endpoints.kepler.ai.cloud.ovh.net/v1/models (LIVE 2026-12-22) |
| Gemini embeddings (`gemini-embedding-2`, `gemini-embedding-001`) | https://aistudio.google.com/apikey | https://aistudio.google.com/docs/pricing | Gemini `embedContent`; Google also documents an OpenAI-compatible path | Free of charge on the free tier (text; embedding-2 also image, audio, video). No batch | Free-tier content may be used to improve products | Easy via the OpenAI-compatible path | pricing page (2026-12-22) |
| Voyage AI | https://dashboard.voyageai.com | https://docs.voyageai.com/docs/pricing | `POST https://api.voyageai.com/v1/embeddings` with `model` + `input` (OpenAI-like request; response shape not confirmed) | 200M tokens each for `voyage-4-large`, `voyage-4`, `voyage-4-lite`, `voyage-context-4`, `voyage-code-4`, `rerank-3`, `rerank-3-lite`; multimodal 200M tokens + 150B pixels; 50M for finance/law | Rate limits without a payment method are lower than Tier 1 and not published (a community list says 3 RPM) | Easy (embed), Medium (rerank) | https://docs.voyageai.com/docs/pricing (2026-12-22) |
| Jina AI embeddings / reranker | https://jina.ai/?sui=apikey | https://jina.ai/api-dashboard/rate-limit | Embeddings are OpenAI-compatible at `https://api.jina.ai/v1` | Each new key: 10M tokens across all Jina APIs. Free key: 100 RPM and 100,000 TPM | Commercial-use limits not stated on the rate-limit page | Easy (embed), Medium (rerank) | rate-limit page (2026-12-22) |
| Cohere embed + rerank (provider `cohere` exists) | https://dashboard.cohere.com/api-keys | https://docs.cohere.com/docs/rate-limits | Embed via compatibility API; rerank is `POST /v2/rerank` | Trial key: embed 2,000 inputs/min (images 5/min), rerank 10 requests/min, 1,000 calls/month overall. Models `embed-v5.0-pro`, `embed-v5.0-fast`, `rerank-v5.0-pro`, `rerank-v5.0-fast` | Trial keys are for evaluation (catalog already notes non-commercial) | Easy (embed), Medium (rerank) | https://docs.cohere.com/docs/models (2026-12-22) |
| NVIDIA NIM retrieval models (provider `nvidia` exists) | https://build.nvidia.com/settings/api-keys | https://docs.api.nvidia.com/nim/reference/retrieval-apis | Embeddings on the OpenAI-style `/v1/embeddings` (needs `input_type`); rerank on a separate NVIDIA endpoint | 12 embedding models (e.g. `nvidia/nemotron-3.5-embed-8b`, `baai/bge-m3`) and 7 rerankers (e.g. `nvidia/nemotron-3.5-rerank-8b`) | Evaluation use; limits not published | Easy (embed), Hard (rerank) | retrieval-apis page (2026-12-22) |
| Cloudflare Workers AI (provider exists) | existing token | https://developers.cloudflare.com/workers-ai/models/ | Workers AI REST | `bge-m3`, `bge-small/base/large-en-v1.5`, `qwen3-embedding-0.6b`, `plamo-embedding-1b`, reranker `bge-reranker-base`; shared 10,000 Neurons/day | Requests fail when the daily allowance is used up | Easy to Medium | models page (2026-12-22) |
| Pinecone Inference | https://app.pinecone.io | https://www.pinecone.io/pricing/ | Pinecone REST | Starter: 5M embedding tokens/month (10M through 2026-12-31), 500 rerank requests/month (`bge-reranker-v2-m3` only) | Over-limit usage is blocked until the next period | Hard | pricing page (2026-12-22) |
| Mixedbread | https://www.mixedbread.com | https://www.mixedbread.com/pricing | REST | One-time starting allowance, no card; 3 stores, 100 queries/min | Not a recurring tier | Hard; low priority | pricing page (2026-12-22) |

---

## 3. Image generation

| Candidate | Key page | Docs | API style | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| Cloudflare Workers AI: `flux-2-klein-4b`, `flux-2-klein-9b`, `flux-2-dev`, `lucid-origin`, `phoenix-1.0` | existing token | https://developers.cloudflare.com/workers-ai/models/ | Existing Cloudflare media adapter | Shared 10,000 Neurons/day | Which image models are excluded from the free allowance is not marked on the list page: check each model page | Easy | models page (2026-12-22) |
| Pollinations (keyed): `microsoft/mai-image-2.7`, `microsoft/mai-image-2.6`, `mai-image-2.6-flash`, `black-forest-labs/flux.1.1-pro` | https://enter.pollinations.ai | APIDOCS.md | Existing Pollinations adapter | LIVE: listed with `paid_only:false`; 14 of 135 image models are not paid-only, catalog has 7 of them | Free grant size unconfirmed | Easy | https://gen.pollinations.ai/image/models (LIVE 2026-12-22) |
| NVIDIA NIM visual models: `flux.1-schnell`, `flux.2-klein-4b`, `flux-3-image-klein`, `stable-diffusion-3-medium`, `stable-diffusion-xl` | existing NVIDIA key | https://docs.api.nvidia.com/nim/reference/visual-models-apis | NVIDIA-specific JSON per model (not OpenAI images) | Evaluation access with the developer key; page does not state which are open to trial keys | Evaluation use | Hard | visual-models page (2026-12-22) |
| OVHcloud `stable-diffusion-xl-base-v10` | none / OVH token | OVH docs | Separate OVH endpoint per model | Listed in the public model list; keyless image call NOT tested | EU-hosted | Medium; needs a live probe | https://oai.endpoints.kepler.ai.cloud.ovh.net/v1/models (LIVE list 2026-12-22) |
| AI Horde (Haidra, non-profit) | https://aihorde.net/register (optional) | https://aihorde.net/api/ and https://github.com/Haidra-Org/AI-Horde | Own async REST (submit, poll); also an OpenAI-compatible chat endpoint | Anonymous key `0000000000` is official; lowest queue priority. LIVE status: 1,961 queued image requests for 16 image workers | Kudos cannot be bought or sold; volunteers run the workers, so prompts reach third-party machines; anonymous use may be restricted under load | Hard (queue polling, long waits) | https://aihorde.net/api/v2/status/performance (LIVE 2026-12-22) |
| Vertex AI express mode image models (`gemini-3.1-flash-image`, `gemini-3-pro-image`, `gemini-2.5-flash-image`) | see section 1 | express-mode docs | Gemini | Listed as supported in express mode (dynamic or 10 RPM limits) for the 90-day period | gmail-only, 90 days | Medium | express-mode overview (2026-12-22) |

Not free: Gemini image models on AI Studio (free tier "not available"), Z.ai CogView-4 and GLM-Image, Leonardo API (no free API tier stated).

## 4. Video and music

No official free video or music generation API was found.
- Pollinations: LIVE `/video/models` lists 39 models, all `paid_only:true`.
- Gemini: Lyria 4, 3.5 and 3 are "not available" on the free tier; `lyria-realtime-exp` was shut down 2026-12-15; Omni video is paid.
- Z.ai international: CogVideoX-3 is priced; the free `cogvideox-flash` is reported only for the mainland China platform (bigmodel.cn page could not be read).
- ElevenLabs Music needs a paid plan (already in the catalog as paid).
- Vertex AI express mode does not list Veo.
- NVIDIA lists `stabilityai/stable-video-diffusion` (image-to-video) in its hosted catalog; trial access not confirmed. This is the only lead worth a live test with an NVIDIA key.

---

## 5. Text-to-speech

| Candidate | Key page | Docs / pricing | API style | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| Cloudflare `aura-2-en`, `aura-2-es` | existing token | https://developers.cloudflare.com/workers-ai/models/ | Existing adapter (`aura-1` is in the catalog) | Shared daily Neurons | - | Easy | models page (2026-12-22) |
| Pollinations (keyed) `zyphra/zonos3-mini`, `microsoft/mai-voice-2.1-flash` | https://enter.pollinations.ai | APIDOCS.md | Existing adapter | LIVE: `paid_only:false` | Free grant size unconfirmed | Easy | https://gen.pollinations.ai/audio/models (LIVE 2026-12-22) |
| Azure Speech F0 | https://portal.azure.com | https://azure.microsoft.com/en-us/pricing/details/speech/ | Azure REST (SSML) | 0.5M neural characters per month, recurring | Azure account required; HD voices not in the free tier | Hard | pricing page (2026-12-22) |
| Google Cloud Text-to-Speech | https://console.cloud.google.com | https://cloud.google.com/text-to-speech/pricing | Google REST | Monthly: 4M characters Standard/WaveNet, 1M Neural2, 1M Chirp 3 HD, 1M Studio | Billing must be enabled; usage above the allowance is charged automatically | Hard | pricing page (2026-12-22) |
| Deepgram Aura / Flux TTS | https://console.deepgram.com | https://deepgram.com/pricing | Simple REST | One-time starting allowance that does not expire, no card | - | Hard (shares adapter with Deepgram STT) | pricing page (2026-12-22) |
| Speechmatics TTS | https://portal.speechmatics.com | https://www.speechmatics.com/pricing | REST | First 1M characters free | - | Hard | pricing page (2026-12-22) |
| Cartesia | https://play.cartesia.ai | https://cartesia.ai/pricing | REST / WebSocket | 20,000 credits/month (about 27 min of speech), 2 concurrent | Commercial use needs a paid plan | Hard | pricing page (2026-12-22) |
| Inworld TTS | https://platform.inworld.ai | https://inworld.ai/pricing | REST | Up to 70 minutes of TTS; 5 concurrent requests | Commercial licence included | Hard | pricing page (2026-12-22) |
| OVHcloud `nvr-tts-en-us`, `-de-de`, `-es-es`, `-it-it` | none / OVH token | OVH docs | Riva-style endpoint per voice | Listed publicly; keyless audio call NOT tested | EU-hosted | Medium; needs a live probe | OVH `/v1/models` (LIVE list 2026-12-22) |

Not free through the API: Fish Audio (API is pay-as-you-go; the free plan covers the web app), Smallest.ai (details not on the pricing page), Hume (page unclear).

## 6. Speech-to-text

| Candidate | Key page | Docs / pricing | API style | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| Cloudflare `nova-3`, `flux` (Deepgram on Workers AI) | existing token | https://developers.cloudflare.com/workers-ai/models/ | Existing adapter | Shared daily Neurons | - | Easy | models page (2026-12-22) |
| Pollinations (keyed) `openai/gpt-transcribe`, `microsoft/mai-transcribe-2` | https://enter.pollinations.ai | APIDOCS.md | Existing adapter | LIVE: `paid_only:false` | Free grant size unconfirmed | Easy | https://gen.pollinations.ai/audio/models (LIVE 2026-12-22) |
| Cohere Transcribe (`cohere-transcribe-2.0`, `-2.0-nano`) | existing Cohere key | https://docs.cohere.com/docs/rate-limits | Cohere audio transcriptions endpoint | Trial key: 20 requests/min, 1,000 requests/month | Evaluation use | Medium | rate-limits + models pages (2026-12-22) |
| OVHcloud `whisper-large-v3`, `whisper-large-v3-turbo` | none / OVH token | OVH docs | OpenAI-compatible audio transcriptions (per OVH docs) | Listed publicly; keyless audio call NOT tested | EU-hosted | Easy if the keyless call works: probe first | OVH `/v1/models` (LIVE list 2026-12-22) |
| Deepgram Nova-3 / Flux | https://console.deepgram.com | https://deepgram.com/pricing | REST + streaming | One-time, non-expiring starting allowance, no card (about 43,000 minutes of Nova-3) | - | Hard | pricing page (2026-12-22) |
| AssemblyAI | https://www.assemblyai.com/dashboard | https://www.assemblyai.com/pricing | REST (upload, poll) + streaming | One-time starting allowance, no card; covers STT, streaming, speech understanding, TTS; 5 new streams/min | Expiry not stated | Hard | pricing page (2026-12-22) |
| Gladia | https://app.gladia.io | https://www.gladia.io/pricing | REST | One-time allowance valid one year (about 294 h async on Solaria-3); 5 concurrent jobs | Model training is opt-in by default on the plan: users should switch it off under Settings > Data retention | Hard | pricing page (2026-12-22) |
| Speechmatics | https://portal.speechmatics.com | https://www.speechmatics.com/pricing | REST + realtime | One-time allowance valid 12 months, no card; 2 concurrent realtime sessions on free | Training opt-in is off by default | Hard | pricing page (2026-12-22) |
| Azure Speech F0 | https://portal.azure.com | https://azure.microsoft.com/en-us/pricing/details/speech/ | Azure REST / SDK | 5 audio hours/month real-time, recurring; batch not supported | Azure account | Hard | pricing page (2026-12-22) |
| Gemini Live / Transcribe Live (`gemini-live-1`, `gemini-4-live`, `gemini-transcribe-live-1`) | AI Studio key | https://aistudio.google.com/docs/models | Gemini Live (WebSocket) | Input and output free on the free tier | Free-tier content may be used to improve products | Hard (realtime) | pricing + models pages (2026-12-22) |

---

## 7. OCR and document parsing

| Candidate | Key page | Docs / pricing | API style | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| Docling (IBM, local) + Docling MCP | none | https://github.com/docling-project/docling-mcp | MCP stdio: `uvx --from docling-mcp docling-mcp-server --transport stdio` with `DOCLING_MCP_CONVERSION_MODE=local` | Unlimited, local | MIT (models carry their own licences); default mode is remote, so local mode must be set explicitly | Easy | repo README (2026-12-22) |
| LlamaParse / LlamaCloud | https://cloud.llamaindex.ai | https://www.llamaindex.ai/pricing | REST (upload, poll) | 10,000 credits every month (about 10,000 pages fast, 3,333 cost-effective, 1,000 agentic); 5 concurrent parse jobs | New jobs pause when the month's credits are used | Hard | pricing page (2026-12-22) |
| OCR.space | https://ocr.space/ocrapi/freekey | https://ocr.space/ocrapi | Simple REST (multipart) | 25,000 requests/month, 500/day per IP; 1 MB file, 3 PDF pages; Engine 3: 1,000/month | Commercial-use terms not stated on the page | Medium | https://ocr.space/ocrapi (2026-12-22) |
| MinerU API (OpenDataLab) | https://mineru.net/apiManage | https://mineru.net/apiManage/docs | REST. Precise API `https://mineru.net/api/v4` (token); Agent API `https://mineru.net/api/v1/agent` (no token, IP rate limit) | Precise: 1,000 pages/day at top priority, 200 MB / 200 pages per file. Agent: 10 MB / 20 pages per file | Hosted in China; pricing page not stated. Open-source MinerU can run locally instead | Hard | docs page (2026-12-22); agent endpoint reachable LIVE |
| Cohere Parse (`parse-v5.1`) | existing Cohere key | https://docs.cohere.com/docs/models | Cohere parse endpoint | Trial key: 500 requests/min, inside the 1,000 calls/month cap | Evaluation use; `parse-v5.0` deprecated 2027-02-15 | Medium | models + rate-limits pages (2026-12-22) |
| Azure Document Intelligence F0 | https://portal.azure.com | https://learn.microsoft.com/en-us/azure/ai-services/document-intelligence/service-limits | Azure REST | Free tier analyses only the first 2 pages per request; 4 MB max file; 1 request/s. Monthly page allowance not shown on the pages read | Azure account | Hard; weak fit (2-page cap) | service-limits page (2026-12-22) |
| Datalab (Marker / Surya) | https://www.datalab.to | https://www.datalab.to/pricing | REST | One-time, non-expiring allowance (about 7,500 fast-mode pages with a work email); 25 requests/min | Marker and Surya can also run locally | Hard | pricing page (2026-12-22) |
| Unstructured | https://unstructured.io | https://unstructured.io/pricing | REST | One-time allowance on the Personal plan, no card | Not recurring | Hard | pricing page (2026-12-22) |
| LandingAI Agentic Document Extraction | https://landing.ai | https://landing.ai/pricing | REST | 1,000 starting credits (about 665 pages on DPT-3 Pro), no card | One-time or monthly not stated | Hard | pricing page (2026-12-22) |
| Jina Reader for PDFs and pages (`r.jina.ai`) | none / Jina key | https://jina.ai/api-dashboard/rate-limit | `GET https://r.jina.ai/<url>` | 20 RPM without a key, 500 RPM with a free key | - | Easy | rate-limit page (2026-12-22) |
| Gemini URL context and File Search tools | AI Studio key | https://aistudio.google.com/docs/pricing | Gemini tools | Both free of charge on the free tier | Data-use note as above | Medium | pricing page (2026-12-22) |

Not free: Mistral OCR (`mistral-ocr-latest`): Mistral's free mode excludes API usage.

---

## 8. Web search and scraping APIs

Built in today (`crates/pm-tools/src/web.rs`): DuckDuckGo HTML, SearXNG, Brave, Tavily.

| Candidate | Key page | Docs / pricing | API style | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| Jina Search `s.jina.ai` + Reader `r.jina.ai` | https://jina.ai/?sui=apikey | https://jina.ai/api-dashboard/rate-limit | GET, returns Markdown/JSON | Reader: 20 RPM keyless, 500 RPM with key. Search: needs a key, 100 RPM. 10M tokens per new key | - | Medium | rate-limit page (2026-12-22) |
| Exa | https://dashboard.exa.ai | https://exa.ai/pricing | REST `POST /search` | Starter plan: allowance that resets on the 1st of each month (up to about 2,500 lite searches), no payment method | Hosted MCP is already in the catalog and works without a key | Medium | pricing page (2026-12-22) |
| Serper (Google results) | https://serper.dev | https://serper.dev | REST | 2,500 queries, no card | One-time; expiry not stated | Medium | https://serper.dev (2026-12-22) |
| Firecrawl cloud | https://www.firecrawl.dev/app/api-keys | https://www.firecrawl.dev/pricing | REST scrape / crawl / search | 1,000 credits every month, no card; 10 requests/min scrape and search, 2 concurrent | Credits do not roll over | Medium | pricing page (2026-12-22) |
| Linkup | https://app.linkup.so | https://www.linkup.so/pricing | REST | Monthly top-up for accounts registered with a professional email (about 4,000 standard searches) | Professional email required | Medium | pricing page (2026-12-22) |
| SerpApi | https://serpapi.com | https://serpapi.com/pricing | REST | 250 searches/month, 50/hour | - | Medium | pricing page (2026-12-22) |
| LangSearch | https://langsearch.com | https://docs.langsearch.com/ | REST `https://api.langsearch.com/v1/web-search` | Described as a free web search API with a resetting account allowance; numbers not on the docs page | Key required | Medium; limits unverified | docs page (2026-12-22) |
| Gemini Grounding with Google Search / Maps | AI Studio key | https://aistudio.google.com/docs/pricing | Gemini tool | 500 requests/day each (Search shared between Flash and Flash-Lite), listed for the 2.5 Flash-Lite and Live models; not available on the free tier for 3.x Flash text models | Data-use note | Medium | pricing page (2026-12-22) |
| Ollama web search / fetch | https://ollama.com/settings/keys | https://docs.ollama.com/capabilities/web-search | `POST https://ollama.com/api/web_search`, `/api/web_fetch` | Docs do not say whether a free account includes it or what the limits are | - | Medium; free status unverified | docs page (2026-12-22) |
| Bright Data (via MCP) | https://brightdata.com | https://brightdata.com/ai/mcp-server | Hosted MCP `https://mcp.brightdata.com/mcp` | 5,000 credits/month (search 1 credit, page-to-Markdown 1 credit) | When free credits run out, usage is charged from the prepaid balance: not a hard stop | Easy as MCP, with a clear warning | product page (2026-12-22) |
| Apify | https://console.apify.com | https://apify.com/pricing | REST + MCP `https://mcp.apify.com` | Monthly platform allowance, no card; services pause when used up. Docs/discovery MCP tools work with no account | - | Easy as MCP | pricing + MCP docs (2026-12-22) |
| Browserbase | https://www.browserbase.com | https://www.browserbase.com/pricing | REST / CDP | 1 browser hour, 1,000 search calls, 1,000 fetch calls, 15-min sessions | Card required | Low priority | pricing page (2026-12-22) |

Changed or not free: Brave Search API now needs a card and gives a monthly allowance instead of a free plan (catalog text already reflects this). Parallel, Perplexity Search and You.com: no free tier found on the pages read. Tavily (already built in): 1,000 credits/month, no card (https://www.tavily.com/pricing).

---

## 9. Code execution sandboxes

| Candidate | Key page | Docs / pricing | API style | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|---|
| Gemini code execution tool | AI Studio key | https://aistudio.google.com/docs/pricing | Gemini tool flag | Free of charge on the free tier (Python, runs at Google) | Data-use note | Medium | pricing page (2026-12-22) |
| Riza | https://dashboard.riza.io | https://riza.io/pricing | REST `execute` (Python, JS, others) | Hobby plan, "free forever": 100,000 requests/month, 30 s per run, 128 MiB, HTTP-only network | - | Hard (new tool adapter) | pricing page (2026-12-22) |
| Vercel Sandbox | https://vercel.com | https://vercel.com/docs/sandbox/pricing | SDK / REST | Hobby: 5 active-CPU hours, 420 GB-hours memory, 5,000 creations per month; 45-min sessions; 10 concurrent. Creation pauses at the limit, nothing is charged | Hobby plan is for personal, non-commercial use | Hard | docs page, last updated 2026-12-16 (read 2026-12-22) |
| Modal | https://modal.com | https://modal.com/pricing | Python SDK | Starter: monthly compute allowance; usage beyond it is billed | Card requirement not stated | Hard | pricing page (2026-12-22) |
| E2B | https://e2b.dev | https://e2b.dev/pricing | SDK / REST | Hobby: one-time allowance, 1-hour sessions, 10 concurrent | Some accounts are asked for a one-time card payment. The E2B MCP server repo was archived 2026-04-16 | Hard | pricing page + https://github.com/e2b-dev/mcp-server (2026-12-22) |
| Daytona | https://app.daytona.io | https://www.daytona.io/pricing | SDK / REST | One-time compute allowance, no card | Expiry not stated | Hard | pricing page (2026-12-22) |
| Cloudflare Containers MCP | Cloudflare account | https://developers.cloudflare.com/agents/model-context-protocol/mcp-servers-for-cloudflare/ | Hosted MCP `https://containers.mcp.cloudflare.com/mcp` | Sandbox development environment; auth and limits not stated on the page | - | Easy as MCP once auth is confirmed | docs page (2026-12-22) |

Removed from consideration: Piston public API (`emkc.org`) is "no longer freely available to the public (as of Feb 15, 2026)"; keys only for selected educational projects. Self-hosting is still possible (MIT). https://github.com/engineer-man/piston

---

## 10. Vector stores

| Candidate | Sign-up | Pricing | What is free | Terms | Difficulty | Verified |
|---|---|---|---|---|---|---|
| Qdrant Cloud | https://cloud.qdrant.io | https://qdrant.tech/pricing/ | Free forever: one node, 0.5 vCPU, 1 GB RAM, 4 GB disk; free inference tokens on selected hosted models | No SLA; inactivity policy not stated | Medium (REST) / Easy via MCP | pricing page (2026-12-22) |
| Zilliz Cloud (Milvus) | https://cloud.zilliz.com | https://zilliz.com/pricing | 5 GB storage, 2.5M vCUs/month, up to 5 collections | - | Medium | pricing page (2026-12-22) |
| Pinecone Starter | https://app.pinecone.io | https://www.pinecone.io/pricing/ | 2 GB storage, 1M read units and 2M write units/month, 5 indexes, hosted embeddings and rerank | AWS us-east-1 only; over-limit usage is blocked, not billed | Medium | pricing page (2026-12-22) |
| Weaviate Cloud Free | https://console.weaviate.cloud | https://weaviate.io/pricing | Always free: 1 database, 100,000 objects, 1 GB memory, 10 GB disk; free embeddings up to 2,000 requests/day | No card | Medium | pricing page (2026-12-22) |
| Upstash Vector | https://console.upstash.com | https://upstash.com/pricing/vector | 10,000 requests/day, 200M vectors x dimensions, 1 GB, up to 10 free indexes | Adding a card switches the index to pay-as-you-go | Medium | pricing page (2026-12-22) |
| Cloudflare Vectorize | Cloudflare account | https://developers.cloudflare.com/vectorize/platform/pricing/ | Workers Free: 30M queried dimensions/month, 5M stored dimensions, 100 indexes | Reached through a Worker or the REST API | Medium | pricing page (2026-12-22) |
| Neon Postgres + pgvector | https://console.neon.tech | https://neon.com/pricing | Up to 100 projects, 1 GB per project, 100 CU-hours per project per month, pgvector included, no card | Compute suspends after 5 minutes idle | Easy through the existing Postgres MCP entry | pricing page (2026-12-22) |

Do not add: Chroma Cloud is shutting down (writes disabled 2026-12-07, reads disabled 2026-12-22). Open-source ChromaDB (Apache-2.0) is unaffected. https://www.trychroma.com/pricing

---

## 11. MCP servers (official or first-party)

Not in `catalog/mcp.json` today. "LIVE" = an MCP `initialize` POST from this machine returned HTTP 200 without credentials on 2026-12-22.

| Server | Transport / launch | Auth | What it gives | Licence / owner | Difficulty | Verified |
|---|---|---|---|---|---|---|
| AWS Knowledge | streamable HTTP `https://knowledge-mcp.global.api.aws` | None (rate limited) | AWS docs search/read, region availability, agent skills | AWS | Easy | https://awslabs.github.io/mcp/servers/aws-knowledge-mcp-server + LIVE |
| Cloudflare Documentation | streamable HTTP `https://docs.mcp.cloudflare.com/mcp` | None observed | Cloudflare reference docs | Cloudflare | Easy | https://developers.cloudflare.com/agents/model-context-protocol/mcp-servers-for-cloudflare/ + LIVE |
| OpenAI developer docs | streamable HTTP `https://developers.openai.com/mcp` | None | Read-only docs search and page content | OpenAI | Easy | https://developers.openai.com/learn/docs-mcp + LIVE |
| Google Developer Knowledge | streamable HTTP `https://developerknowledge.googleapis.com/mcp` | None for search/get (shared per-IP limits); API key in `X-Goog-Api-Key` for own quota and `answer_query` | Google developer docs | Google | Easy | https://developers.google.com/knowledge/mcp + LIVE |
| Jina AI | streamable HTTP `https://mcp.jina.ai/v1` | Optional Bearer key. No key: `read_url`, `capture_screenshot_url` (lower limits), `primer`, `guess_datetime_url`. Key needed: web/arXiv/SSRN/image search, rerank, `extract_pdf` | 14 tools | Apache-2.0, Jina AI | Easy | https://github.com/jina-ai/MCP + LIVE |
| Firecrawl (hosted) | streamable HTTP `https://mcp.firecrawl.dev/v2/mcp` (Bearer key) or `/v2/mcp-oauth` | Keyless sessions allowed: Search, Scrape, Parse within daily limits | Web search and scraping | Firecrawl | Easy (keep the self-hosted entry too) | https://docs.firecrawl.dev/mcp-server + LIVE |
| GitMCP | streamable HTTP `https://gitmcp.io/{owner}/{repo}` or `https://gitmcp.io/docs` | None; public repos only | Docs and code context for any public GitHub repo | Open source (github.com/idosal/git-mcp); operator and licence not stated on the site | Easy; overlaps with DeepWiki | https://gitmcp.io + LIVE |
| Docling | stdio `uvx --from docling-mcp docling-mcp-server --transport stdio` | None in local mode | PDF/Office to structured documents, export to Markdown | MIT, Docling project | Easy (pin Python like MarkItDown) | https://github.com/docling-project/docling-mcp |
| Qdrant | stdio `uvx mcp-server-qdrant` with `QDRANT_LOCAL_PATH` and `COLLECTION_NAME` | None in local mode | Semantic memory store/find with local FastEmbed | Apache-2.0, Qdrant | Easy | https://github.com/qdrant/mcp-server-qdrant |
| Semgrep | `semgrep mcp` from the official binary (the standalone repo was archived 2025-10-28); hosted `https://mcp.semgrep.ai/mcp` returned 401 LIVE | No token for local scanning | Static analysis | Semgrep | Medium (binary install) | https://github.com/semgrep/mcp |
| Apify | streamable HTTP `https://mcp.apify.com` or stdio `npx -y @apify/actors-mcp-server` | OAuth or Bearer token; docs/discovery tools work with no account via `?tools=search-actors,fetch-actor-details,search-apify-docs,fetch-apify-docs` | Thousands of scrapers | Apify | Easy | https://docs.apify.com/platform/integrations/mcp |
| Sentry | streamable HTTP `https://mcp.sentry.dev/mcp`, or `sentry mcp` via the Sentry CLI | OAuth (remote) or CLI login | Issues, traces | Sentry | Needs OAuth support in the client | https://mcp.sentry.dev/ |
| Vercel | streamable HTTP `https://mcp.vercel.com` | OAuth; only approved clients or clients that publish a Client ID Metadata Document | Docs search, projects, deployments | Vercel; available on all plans | Needs OAuth + CIMD | https://vercel.com/docs/agent-resources/vercel-mcp |
| Bright Data | streamable HTTP `https://mcp.brightdata.com/mcp` | Account token | Search, scrape as Markdown | Bright Data | Easy, but see the billing caveat in section 8 | https://brightdata.com/ai/mcp-server |
| Cloudflare Browser Run / Containers | `https://browser.mcp.cloudflare.com/mcp`, `https://containers.mcp.cloudflare.com/mcp` | Auth not stated | Page fetch to Markdown, screenshots; sandbox | Cloudflare | Check auth first | Cloudflare MCP docs page |

Do not add: E2B MCP server (deprecated, repo archived 2026-04-16).

---

## 12. Catalog entries that look outdated

| # | File / entry | Problem | Evidence | Confidence |
|---|---|---|---|---|
| 1 | `media.json` `openai/gpt-4o-mini-tts` | Shuts down 2027-01-06; replacement `gpt-realtime-2.1-mini` needs the Realtime API, not `/v1/audio/speech`. It is the only OpenAI speech entry | https://developers.openai.com/api/docs/deprecations (2026-12-22) | High (already flagged in the repo audit) |
| 2 | `media.json` `openai/gpt-4o-mini-transcribe` | Shuts down 2027-02-26; replacement `gpt-transcribe` (already in the catalog) | same | High |
| 3 | `media.json` `openai/whisper-1` | Shuts down 2027-02-26; `/v1/audio/translations` ends the same day | same | High |
| 4 | `providers.json` groq `llama-3.3-70b-versatile` | Groq's deprecations page lists shutdown 2026-08-16 (announced 2026-06-17, replacement `openai/gpt-oss-120b`); the models page still shows it as Production; the rate-limit table no longer lists it | https://console.groq.com/docs/deprecations vs https://console.groq.com/docs/models (2026-12-22) | Medium: official pages disagree, needs a call with a real key |
| 5 | `providers.json` groq `llama-3.1-8b-instant` | Same: shutdown 2026-08-16, replacement `openai/gpt-oss-20b` | same | Medium |
| 6 | `providers.json` llm7 `fast` | Not present in the live `/v1/models` list (92 ids); may be a router alias | https://api.llm7.io/v1/models (LIVE 2026-12-22) | Medium |
| 7 | `providers.json` cerebras `tier: "free"` | Cerebras states the Free Trial "is not a permanent free tier": verified payment method required, allowance expires after 30 days, access stops afterwards. `freeTier` rpm 5 / tpd 1M matches only `gpt-oss-120b` (`inkling-2-small` is 15 RPM, `qwen-3.8-27b` 300 RPM with no daily cap) | https://inference-docs.cerebras.ai/support/rate-limits (2026-12-22) | High on the facts; the tier label is a recorded owner decision |
| 8 | `providers.json` zhipu `glm-4.5-flash` | A community list reports a retirement announcement; Z.ai's pricing and model pages still list it as free | https://docs.z.ai/guides/overview/pricing (official, still listed) vs https://github.com/mnfst/awesome-free-llm-apis | Low |

Related gaps that are not "outdated" but worth fixing in the same pass
- `gemini` provider lacks the free `gemini-4-hydrogen` (https://aistudio.google.com/docs/models).
- `groq` `freeTier` numbers (10 RPM / 100 RPD) come from a table Groq labels as Developer-plan base limits; the free-plan tab was not readable and third-party lists disagree (30 RPM / 1,000 RPD).
- `pollinations` chat entry uses the legacy host `text.pollinations.ai/openai`; the official docs now describe only `gen.pollinations.ai/v1` (key required).
- `firecrawl` MCP entry is self-hosted only although a hosted keyless endpoint exists.
- All catalog model ids for NVIDIA, Cerebras, SambaNova, OpenRouter, Hugging Face, Chutes, OVH, Novita, Vercel, Requesty, Kilo and OpenCode were found in the live public model lists on 2026-12-22 (no other mismatches).
