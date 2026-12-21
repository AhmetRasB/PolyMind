# Media catalog audit (2026-12-21)

Scope: `catalog/media.json`, `crates/pm-media`. Method: official docs / public model-listing endpoints / live curl probes
(no provider API keys were available, so authenticated calls are NOT live-tested; only the keyless Pollinations path is).
Status: V = verified against current docs, C = changed, R = removed (dead/retired), N = new, U = could not verify fully.

## Live results (keyless)
- `image.pollinations.ai/prompt/{prompt}?model=sana` (no key): 200 image/jpeg, valid JPEG, 768x768. Anonymous limit is
  1 image / 45 s per network (HTTP 402 `FREE_LIMIT` + `Retry-After`); the adapter maps it to a retryable rate limit and waits.
- `gen.pollinations.ai/image|audio|v1/audio/*` without a key: **401** (only previously cached URLs still answer 200). The old
  "keyless FLUX" claim in the catalog was wrong; all gen.pollinations.ai models now need a free key.
- No legitimate keyless TTS/STT exists (Pollinations legacy text host rejects `openai-audio`; Edge TTS deliberately not used).
- AI Horde anonymous key works (202) but queues were ~1000 s long; no adapter added.

## Per provider
| Provider | Entry / area | Status | Source |
|---|---|---|---|
| pollinations | `sana` (keyless, legacy host) | N, live-tested | https://image.pollinations.ai (402 body documents the limit) |
| pollinations | flux, z-image-turbo, flux-klein, kontext, flux.2-flex, mai-image-2.7-flash, tts-1, tts-1-hd, mai-voice-2.1, whisper-1 | C: now need a free key (were claimed keyless) | https://gen.pollinations.ai/image/models , /audio/models , https://github.com/pollinations/pollinations/blob/main/APIDOCS.md |
| pollinations | `openmoss/moss-image`, `mai-transcribe-2.5` | N | same model lists |
| huggingface | FLUX.1-schnell, SDXL, mms-tts-eng | R: not served by any provider reachable with the adapter | https://huggingface.co/docs/inference-providers/pricing , Hub `inferenceProviderMapping` |
| huggingface | whisper-large-v3(-turbo) | C: free=false (free users get $0 credits) | same |
| huggingface | SD3-medium-diffusers (image), Kokoro-82M (TTS via router /v1/audio/speech) | N, U (not live-tested, no token) | https://huggingface.co/docs/inference-providers |
| cloudflare | flux-1-schnell, whisper-large-v3-turbo, whisper | V | https://developers.cloudflare.com/workers-ai/models/ |
| cloudflare | SDXL base/lightning, melotts | R (model pages gone; melotts redirects to "unavailable") | https://developers.cloudflare.com/workers-ai/models/melotts/ |
| cloudflare | `@cf/deepgram/aura-1` TTS (binary mp3 out, `speaker`) | N, schema verified from docs, U live | https://developers.cloudflare.com/workers-ai/models/aura-1/ |
| groq | whisper-large-v3(-turbo), orpheus-v1-english | V (free tier limits: 10 RPM / 100 RPD) | https://console.groq.com/docs/speech-to-text , /docs/text-to-speech/orpheus |
| groq | orpheus-arabic-saudi | N | same |
| gemini | gemini-3.8-flash-tts, -flash-lite-tts | V, free | https://aistudio.google.com/docs/speech-generation , /docs/pricing |
| gemini | gemini-3.1-flash-tts-preview | N, free | pricing page |
| gemini | gemini-2.5-flash-image | C: free=false (free tier "not available") | https://aistudio.google.com/docs/pricing |
| gemini | gemini-3.1-flash-image, gemini-3-pro-image | V (paid) | https://aistudio.google.com/docs/image-generation |
| gemini | gemini-nano-banana-3, gemini-3.1-flash-lite-image | N (paid) | same |
| gemini | gemini-omni-1.2-flash | V (paid) | https://aistudio.google.com/docs/omni |
| gemini | lyria-4, lyria-3-clip-preview (music, interactions endpoint) | N (paid), U live | https://aistudio.google.com/docs/music-generation |
| gemini | `gemini-transcribe-1` (free STT) | not added: request schema for inline audio not verified | https://aistudio.google.com/docs/transcribe |
| openai | gpt-image-1, gpt-image-1-mini | R (shut down 2026-10-23 / 2026-12-01) | https://developers.openai.com/api/docs/deprecations |
| openai | sora-2, sora-2-pro, Videos API | R (shut down 2026-09-24); video path removed | same |
| openai | gpt-image-2.6-flare, gpt-image-2.5-flare, gpt-transcribe | N | same, https://developers.openai.com/api/docs/guides/image-generation |
| openai | gpt-4o-mini-tts, tts-1, gpt-4o-mini-transcribe, whisper-1 | C: kept, flagged with shutdown dates (2027-01-06 / 2027-02-26) | deprecations page |
| xai | grok-imagine-image | V | https://docs.grok.com/docs/models |
| xai | grok-imagine-image-2.0, grok-imagine-video-1.5(-lite) | N; video adapter added (`/videos/generations`, poll `/videos/{request_id}`, status `done`), U live | https://docs.grok.com/docs/guides/video-generation |
| elevenlabs | eleven_multilingual_v2, eleven_flash_v2_5, eleven_v3 | V (language_code no longer sent to multilingual_v2) | https://elevenlabs.io/docs/overview/models |
| elevenlabs | eleven_v4 | N | same |
| elevenlabs | scribe_v1 | R -> scribe_v3, scribe_v2 | https://elevenlabs.io/docs/api-reference/speech-to-text/convert |
| elevenlabs | music_v1 | R (removal 2027-01-31) -> music_v2_5; API needs paid plan; length clamp now 3-600 s | https://elevenlabs.io/docs/api-reference/music/compose |
| elevenlabs | voice name -> id table (Rachel, Adam...) | U: ids unverified without a key; docs advise listing voices at runtime | https://elevenlabs.io/docs/api-reference/voices/search |
| openrouter | seedream-4.5, voxtral-mini-tts-2603, kokoro-82m, whisper-large-v3, veo-3.1 | V (paid) | https://openrouter.ai/docs/guides/overview/multimodal/image-generation.md , /tts.md , /stt.md , /api_reference/videos.md |
| openrouter | `fish-audio/s3-pro:free`, `fish-audio/s2.1-pro-free:free` (free TTS) | N, free | https://openrouter.ai/api/v1/audio/speech/models |
| openrouter | flux.2-klein-4b, whisper-large-v3-turbo, veo-3.1-fast, veo-3.1-lite | N | https://openrouter.ai/api/v1/images/models , /videos/models |
| openrouter | video duration/aspect now snapped to Veo's 4/6/8 s and 16:9/9:16 | C (bug fix) | /api/v1/videos/models |
| together | FLUX.1-schnell-Free (and all image/video) | R (serverless image/video removed) | https://docs.together.ai/docs/serverless/models.md , /deprecations.md |
| together | Kokoro-82M TTS, whisper-large-v3 STT; base URL api.together.ai; voice required | N / C | https://docs.together.ai/docs/inference/text-to-speech/overview.md |
| fal | flux/schnell, flux/dev, flux-pro/v1.1 | V (no negative_prompt sent to flux) | https://fal.ai/docs/documentation/model-apis/inference/queue.md , openapi per endpoint |
| fal | kling v2.1 master, wan 2.2, hailuo-02, ltx-video, veo3 | R/C -> kling v3 standard, wan v2.7, hailuo-2.3, ltx-2.3 fast, veo3.1 (+fast) | `https://fal.ai/api/openapi/queue/openapi.json?endpoint_id=<id>` (all 200) |
| fal | flux-2/klein/4b | N | same |
| fal | per-model duration/aspect enums, i2v endpoint derivation | C (bug fix: veo needs "8s", i2v endpoint for veo/ltx) | per-endpoint openapi |
| replicate | black-forest-labs/flux-schnell, flux-dev, google/lyria-2 | V (lyria: no duration field now) | https://replicate.com/<model> |
| replicate | google/veo-3-fast | R (404) -> google/veo-3.1-fast | https://replicate.com/google/veo-3.1-fast |
| replicate | minimax/music-01 | R (needs `lyrics`) -> stability-ai/stable-audio-2.5 | https://replicate.com/stability-ai/stable-audio-2.5 |
| replicate | minimax/video-01 | C (only prompt/first_frame_image) | https://replicate.com/minimax/video-01 |
| stability | core, ultra, sd3.5 | R: v2beta image endpoints return HTTP 410 `endpoint_sunset` (live probe); adapter deleted | https://docs.stability.ai/llms.txt |
| runway | gen4_turbo | V (header 2024-11-06, tasks polling) | https://docs.dev.runwayml.com/api/ |
| runway | gen4.5 | N | same |
| local | whisper.cpp, Kokoro-FastAPI, ComfyUI | unchanged (not network-verifiable) | - |

## Still no free options for
Video (no free API anywhere), music (none), keyless TTS/STT (none legitimate). Best free keyed: STT Groq Whisper / Cloudflare;
TTS Gemini flash TTS, Cloudflare Aura, OpenRouter Fish Audio free; image Pollinations (free key), Cloudflare FLUX schnell.

## Known gaps / risks
- No provider key was available: all keyed adapters are verified against docs/schemas only, not by live call.
- Gemini `gemini-transcribe-1` (free STT) not implemented; Gemini image `image_size` (2K/4K) and Omni `resolution` not sent.
- ElevenLabs voice names map to legacy premade ids; resolving via `GET /v2/voices` at runtime would be safer.
- OpenRouter `heygen-voice-1-turbo:free` (pcm only) and `fish-audio/transcribe-2-pro:free` (not in STT endpoint list) not added.
