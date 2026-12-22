# Meetings plan (anarlog study + Polymind design)

Status: analysis and plan, 2026-12-21; built since then (2026-12-22): `crates/pm-audio-capture` (microphone through cpal,
system / app audio through a CoreAudio process tap on macOS 14.2+, WASAPI loopback on Windows, a PulseAudio/PipeWire monitor
on Linux, 16 kHz chunks, crash-safe WAV), `crates/pm-calendar` (iCalendar feeds with recurrence and time zones, meeting
links), the server side in `crates/pm-ui-server/src/methods/feat_meetings*` and `feat_calendar.rs` (meeting records, live
recording with chunked transcription by the user's own models, local whisper.cpp server first, call-app detection, AI
summary, export, the five upstream `transcripts.*` methods) and the Meetings page in `apps/ui/ui/src/polymind/meetings`.
Not built from this plan: echo cancellation, diarization beyond the You / Others channel split, and a bundled in-process
whisper. No anarlog code was copied. The text below is the original study and plan.
Earlier probe: `crates/pm-meet-probe` (device listing, no recording).
Reference checkout: `_vendor/anarlog` (shallow clone, read-only, MIT root licence). Nothing from it is copied yet.

## 0. TL;DR

- anarlog is a native Rust (GPUI) app, ~110 crates. The reusable core for us is small: **WASAPI/CoreAudio capture + AEC + VAD + whisper-rs streaming + pyannote/wespeaker diarization + the enhance prompt templates + Typst PDF export**. All MIT, but **none are published on crates.io**; they are path crates with internal renames, so "reuse" means vendoring (copy + keep LICENSE + notice), not `cargo add`.
- The vendored OpenClaw `/meetings` page is a **read-only transcript archive**, not a recorder. It calls exactly five gateway methods: `transcripts.list`, `transcripts.get`, `transcripts.export` (markdown | jsonl only), `transcripts.summarize`, `transcripts.status`. There is no start/stop button and no live event channel (live view = polling). We must (a) implement those five in `pm-ui-server`, (b) add our own `polymind.meetings.*` methods and a small Polymind-owned record bar in the UI for start/stop/devices/templates. `docs/OPENCLAW_PROTOCOL.md` does not mention transcripts at all today; section 3.3 below is the missing spec.
- Estimate: **~9-11 weeks one engineer** for Windows + macOS with live transcript, notes, export, search. A Windows-only MVP (mic + loopback, whisper.cpp, enhance, archive page) is ~3 weeks.

## 1. What anarlog does, crate by crate

Workspace: `crates/*` (MIT) + `apps/{desktop,cli,api,web,mobile,watch}`. `apps/desktop` is GPUI and excluded from the root workspace. `enterprise/` is a **commercial** licence and must never be touched (see 2.3). Edition 2024, Rust 1.8x+.

### 1.1 Audio capture
| Crate | What it does | Key deps |
|---|---|---|
| `audio-device` (2.6k LoC) | Device enumeration, default in/out, "headphone only output" detection, device change monitoring. Windows backend = `windows` crate MMDevice/IPropertyStore; macOS = cidre CoreAudio; Linux = pulse. | `windows 0.62`, `cidre 0.15` |
| `audio-actual` (9.4k) | The real capture engine. `MicInput` = **cpal 0.17** (filters virtual/monitor devices, ranks preferred > default > others, host lock because cpal init is racy). `SpeakerInput`: **Windows = WASAPI loopback** via `wasapi 0.23` (event-driven shared mode, follows default-endpoint changes with 2-poll confirmation, picks a render endpoint that has a foreign active audio session); **macOS = CoreAudio process tap** (`TapDesc::with_mono_global_tap_excluding_processes` + private aggregate device, needs macOS 14.2+/15 per `macos_15_0` feature); Linux = PipeWire/Pulse monitor. Lock-free `ringbuf` between RT thread and async reader (`rt_ring.rs`, `async_ring.rs`), recovery loop for device loss (`capture/recovery.rs`). `native_meeting/` (macOS only) wraps the Swift `tools/meeting-capture` helper (per-app call audio, Accessibility-based meeting detection). | `cpal`, `wasapi`, `cidre`, `ringbuf`, `dasp` |
| `audio-interface`, `audio` | Traits (`AsyncSource`, `AudioProvider`, `CaptureStream`, `CaptureConfig`). Tiny. | - |
| `audio-utils`, `resampler`, `audio-sync`, `audio-chunking` | PCM conversion, rubato resampling to 16 kHz, mic/speaker timeline sync, speech chunker (VAD segments with "redemption time"), vorbis/mp3/wav writers. `mp3` uses `mp3lame-encoder` (LGPL lame - see risks). | `rubato`, `hound`, `vorbis_rs`, `mp3lame-encoder` |
| `aec` | Echo cancellation of mic against speaker reference using bundled ONNX models (`model_{128,256,512}_{1,2}.onnx`, block-based, `realfft`). Only needed when the user has speakers, not headphones (anarlog skips it when `headphone_only_output()` is true and emits `mic_isolated`). | `ort 2.0.0-rc.10` |
| `tcc` (macOS) | Swift bridge: audio-capture / screen-capture permission status, request, reset. | `swift-rs` |
| `device-monitor`, `detect` | Output device change events; detect running meeting apps (Zoom/Teams/Meet) for the "start recording?" notification. | - |

### 1.2 VAD, STT, diarization
- **VAD**: `vad` = `earshot` (tiny, default) or Silero v6.2 ONNX (`vad/data/models/silero_v6.2.onnx`). `vad-masking` zeroes non-speech frames per channel before STT (streaming and offline variants). Hallucination control for Whisper.
- **Local STT**: `whisper-local` wraps **`whisper-rs`** (git dep from codeberg rev `129b982`, features cuda/metal/coreml/vulkan/openblas). `transcribe-whisper-local` exposes it as a websocket/HTTP server speaking the `owhisper` protocol. Streaming is **VAD-chunk based**: speech segments are cut by `audio-chunking::SpeechChunker`, each chunk is transcribed and emitted as a final segment (no word-level partials). Models: ggml q8_0 `tiny / tiny.en / base / base.en / small / small.en / large-v3-turbo` (43 MB to 874 MB), downloaded from their own mirror `models.anarlog.so/v0/ggerganov/whisper.cpp/...` with size + CRC32 check (`whisper-local-model`, `model-downloader`). Whisper language list includes `tr`. Other local engines: Apple SpeechAnalyzer (macOS 26), "soniqo" (macOS MLX), Argmax (`am`).
- **Cloud STT (BYOK)**: `owhisper-client` has ~40 adapters (deepgram, assemblyai, soniox, elevenlabs, openai, groq, gladia, speechmatics, azure, google, aws, mistral, fireworks, cohere, gemini, openrouter, ...). `owhisper-interface` = protocol (`Word2{text,speaker,confidence,start_ms,end_ms}`, `ListenInputChunk::{Audio,DualAudio{mic,speaker},End}`). Dual-channel (mic = "me", speaker = "them") is the primary speaker separation; the provider receives two channels.
- **Diarization**: `pyannote-local` = pyannote **segmentation-3.0 ONNX** (bundled, `src/data/segmentation.onnx`) + **embedding ONNX** (`embedding/src/onnx/embedding.onnx`, version tag `wespeaker-onnx-1`) + agglomerative clustering (`clustering.rs`), run **offline** after the call on the recorded audio (`listener2-core/src/batch/diarize.rs`, progress from 95%). `voiceprint` stores per-person embeddings so known speakers are recognised across meetings (tables `voiceprint_exemplars`, `voiceprint_candidates`). `pyannote-cloud` is the hosted alternative. `onnx` crate = `ort` wrapper with CoreML/DirectML/CUDA flags.
- `transcript`, `transcription-core`, `listener-core` (18k LoC, `ractor` actor system): session supervisor -> source pipeline (mic+speaker frames, VAD mask, backpressure, replay buffer of 5 s for provider reconnect) -> listener (STT adapter stream) -> recorder (chunked disk writer, retention). Emits typed events (`SessionLifecycleEvent`, `SessionProgressEvent`, `SessionErrorEvent`, `SessionDataEvent::{AudioAmplitude, MicMuted, MicIsolated, MicDropouts, TranscriptDelta, TranscriptSegmentDelta}`). `live_transcript/*` normalises provider words into segments. `listener2-core` = batch re-transcription (upload/progressive/diarize/consolidate/bleed removal).

### 1.3 Notes, templates, LLM
- `template-app` (askama/jinja, compiled): `enhance.{system,user,format}`, `title.*`, `transcript-patch.*` (LLM fixes ASR words by returning an RFC-6902 patch limited to `/words/N/text`), `daily-summary`, `chat`, `event-contact`, `activity-capture`, `tool.search-sessions`, `_macros`. Enhance prompt = "expert at creating structured meeting summaries in {language}", inputs: session context (title/time), participants, **pre-meeting notes vs meeting notes** (the user's own typed notes steer the summary, H3 headers = must keep, bold/italic/underline marks), transcript lines `[mm:ss] Speaker: text`, optional **Output Template** (title + ordered sections each with a description; "use every section in order with its exact title"). Output: markdown, h1 only, >=3 bullets per section, final `# Next Steps` with owners/deadlines when stated. Language is a parameter (so Turkish is a prompt parameter, not a code path).
- Templates: SQLite `templates` table (`id,title,description,pinned,category,targets_json,sections_json,icon`), 18 built-ins seeded in `20260524000000_default_templates.sql` (Board Meeting, Daily Standup, 1:1, Sales Discovery, Incident Postmortem, Sprint Retro, Technical Design Review, ...). User templates editable.
- BYOK LLM: desktop `meeting/config.rs` has `ProviderKind::{Stt,Llm}` + `Connection{provider,model,base_url,api_key}`; OpenAI-compatible base URL covers LM Studio/Ollama (`lmstudio` crate), `openrouter`, `litellm`; secrets via OS keychain (`keyring 4`). Local LLM: `local-model` lists Llama-3.2-3B, gemma-3-4b Q4_K_M GGUFs (their mirror) run through a Swift/llama bridge on macOS.

### 1.4 Storage, calendar, export, sync
- **SQLite** (`db-app`, `db-core`, `db-migrate`, STRICT tables, append-only migrations, downgrade-safe rule). Core tables: `sessions(id,title,kind,status,started_at,ended_at,language,event_id,external_event_id,source_apps_json,folder_path,metadata_json,deleted_at)`, `session_documents(kind note|summary,template_id,body_format prosemirror_json,body,generation_metadata_json)`, `transcripts(session_id,provider,model,language,started_at_ms,words_json,speaker_hints_json,audio_attachment_id,memo)`, `session_participants`, `humans`, `organizations`, `action_items(text,assignee_human_id,status todo,due_at,source_type/source_id)`, `session_attachments` (audio), `tags`, `folders`, `chat_*`, `daily_notes`, FTS-ish `search_index_queue` + triggers (`search-core`). Notes are TipTap/ProseMirror JSON (`tiptap` crate converts to markdown). Words are stored as one JSON blob per transcript.
- Calendar: `calendar-interface` trait + `apple-calendar` (EventKit, macOS), `google-calendar`, `outlook-calendar` (OAuth via `nango`/hosted API). Sessions link to `event_id`; meeting title/time/participants feed the enhance prompt.
- Export: `export-core` = markdown -> **Typst** (`typst 0.14`, `typst-pdf`, bundled Pretendard fonts) -> PDF. No docx.
- Cloud (not needed): CloudSync, E2EE replica, Supabase, Stripe, hosted API, mobile/watch.

### 1.5 Permissions anarlog declares (macOS `Info.plist`)
`NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription` (for the process tap), screen-capture permission for the Swift per-app helper, Accessibility for meeting detection. Windows needs no OS permission for WASAPI loopback; mic goes through Settings > Privacy > Microphone ("let desktop apps access microphone").

## 2. Reuse vs port

### 2.1 Licensing facts
- Root `LICENSE` = MIT (Fastrepl). `LICENSING.md`: everything outside `enterprise/` is MIT unless a nearer licence says otherwise. Nearer licences exist only for vendored third-party dirs (`crates/cloudsync/vendor`, `tiptap/vendor/mdast_util_to_markdown`, icon sets). Per-crate `Cargo.toml` carry **no** `license` field, so the root file is the source.
- **Never touch `enterprise/**`** (commercial, needs a written agreement) or `LICENSE.enterprise`.
- Bundled model files carry no provenance record in-repo (`LICENSING.md` demands provenance but `aec/data/models`, `embedding.onnx` have none). Upstream guesses that **must be verified before shipping**: Silero VAD = MIT; pyannote segmentation-3.0 = MIT; whisper ggml = MIT (OpenAI); AEC `model_*.onnx` look like DTLN-aec (MIT) but unconfirmed; `embedding.onnx` tagged wespeaker (code Apache-2.0, some weights CC-BY-4.0 / unclear). Do not vendor the binary models; download them at first use from upstream (HF) with checksum, and record provenance in `THIRD_PARTY_NOTICES.md`.
- `crates/transcription-core/src/browser_meeting` is ported from GPL-3.0 "Char" code under a Fastrepl authorisation that applies to anarlog's MIT only. **Do not reuse it** (we have no such authorisation).
- `mp3lame-encoder` wraps LAME (LGPL). Use WAV/FLAC or Opus/vorbis for recordings, skip mp3.
- Third-party deps are standard permissive: cpal (Apache-2.0), wasapi (MIT), cidre (MIT), whisper-rs (Unlicense), ort (MIT/Apache-2.0), rubato (MIT), ractor (MIT), typst (Apache-2.0), ringbuf (MIT/Apache). Run `cargo deny` on the final tree anyway.

### 2.2 Reuse matrix
| Piece | Verdict | How |
|---|---|---|
| WASAPI loopback + mic capture (`audio-actual`: `speaker/windows.rs`, `mic.rs`, `rt_ring.rs`, `async_ring.rs`, `capture/*`) | **Vendor** | Copy into `crates/pm-audio-capture` with attribution header + `THIRD_PARTY_NOTICES` entry. Drop `native_meeting/`, linux, `anlg-audio-sync` if unneeded. Rewrite edition-2024 bits as needed. Highest value, hardest to get right (device loss, format negotiation, endpoint follow). |
| macOS process tap (`speaker/macos.rs`) | **Vendor** | Same crate, `cfg(target_os="macos")`, `cidre`. Cannot be tested on this Windows machine; needs a Mac CI runner. |
| `audio-device` | Skip initially | `cpal` + `wasapi` already enumerate devices (proved by the probe). Take only `headphone_only_output` logic later. |
| `resampler`/`audio-utils` PCM helpers | Port | We only need f32 -> 16 kHz mono i16/f32; `rubato` directly (~100 LoC). |
| `vad` + `vad-masking` | Vendor `earshot` path; Silero optional | `earshot` is a pure-Rust dependency (cargo dep, no vendoring). |
| `audio-chunking` SpeechChunker | Port | Small; reimplement over earshot. |
| `aec` | Defer (phase 2) | Needs model provenance. For v1: recommend headphones, or record mic and loopback as separate tracks and let the **dual-channel** labelling ("You" vs "Others") absorb bleed; apply simple bleed gating (`listener2-core/batch/bleed.rs` idea). |
| `whisper-local` (whisper-rs streaming) | **Use whisper-rs as a dependency** (do not vendor anarlog's wrapper) | Same engine anarlog uses; reimplement the ~300-line chunk->segment stream in `pm-meet`. Optionally keep **pm-media's existing whisper.cpp HTTP server path** as the zero-build fallback (already works: `POST 127.0.0.1:8080/inference`). |
| Model catalogue (`whisper-local-model`) | Port the table, change URL to `huggingface.co/ggerganov/whisper.cpp` | Sizes/CRCs are reusable. |
| `owhisper-client` adapters | **Port selectively** | Polymind already has cloud STT in `pm-media` (OpenAI-compatible, ElevenLabs, Gemini, HF, Cloudflare...). Add Deepgram + AssemblyAI + Soniox streaming adapters only if real-time cloud is wanted (v2); chunked REST via pm-media is enough for v1. |
| `pyannote-local` + `embedding` + `voiceprint` | **Port as optional "speaker labels" step** (phase 3) | Depends on `ort` (heavy, ~10 MB DLL) and unverified model licences; run post-meeting only. Alternative with zero new deps: label by channel (mic = You, loopback = Others) and let the LLM infer names from transcript text. |
| `template-app` prompts (enhance/title/transcript-patch/daily-summary) | **Port the text** into `pm-meet/prompts/*.md` rendered by `minijinja` or plain `format!` | MIT; keep the copyright notice in the prompt dir. Tune for Turkish. |
| 18 default templates SQL | **Port as JSON** (`catalog/meeting-templates.json`), translate titles to TR | Content, MIT. |
| `db-app` schema | **Port a subset**, not the crate | Use `pm-store`'s rusqlite; our own migrations (see 3.4). |
| `export-core` (Typst PDF) | Do not use | `pm-artifacts` already has docx/pdf/markdown; Typst pulls ~150 crates. |
| Calendar crates | Defer; Google/Outlook via existing MCP/accounts; Apple later | Not on the critical path. `.ics` import is a cheap v1 substitute (pm-artifacts already has `ics.rs`). |
| `listener-core` actor runtime (ractor, sentry) | **Do not vendor**; port the *design* (events, replay buffer, backpressure, degraded states) | Our tokio tasks + `EventSink` are simpler. |
| `apps/desktop` GPUI UI | Ignore | We use the OpenClaw UI. |

### 2.3 What we do NOT want
Cloud sync/E2EE, Supabase, billing, hosted STT proxy, browser-meeting bridge (GPL provenance), enterprise workers, mobile/watch, Swift per-app capture helper (v3 at best).

## 3. Polymind meetings design

### 3.1 New crates
- `pm-meet` (core, no UI): `MeetingEngine` (session state machine `Idle -> Starting -> Recording -> Finalizing -> Done|Failed`), capture orchestration, VAD chunking, STT router, transcript store, notes pipeline, action items, search indexing, export. Depends on `pm-types`, `pm-store`, `pm-media`, `pm-providers`/`pm-router`, `pm-knowledge`, `pm-artifacts`.
- `pm-audio-capture` (platform): vendored from anarlog (2.2). Trait `AudioSource { fn start(cfg) -> Stream<Frame{ch: Mic|Loopback, f32, ts}> }`. Windows impl = cpal mic + WASAPI loopback; macOS impl = cpal mic + CoreAudio tap; others = mic only.
- `pm-meet-probe` (this change): examples only, can be deleted when `pm-audio-capture` lands.
- `pm-ui-server/src/methods/meetings.rs`: gateway adapter (3.3).

### 3.2 Pipeline
```
mic (cpal) ----\                                         /-> STT local (whisper-rs / whisper.cpp server)
                +-> 16 kHz mono f32 per channel -> VAD ->+--> STT cloud BYOK (pm-media transcription)
loopback (WASAPI/tap) -/   (earshot, chunk 2-30 s)        \-> (v2) streaming WS adapters
                                |
                                +-> raw audio to disk (WAV chunks; Opus later), retention policy
chunk transcripts -> utterances {channel, start_ms, end_ms, text, speaker}  -> SQLite (+ live poll)
stop -> finalize: stitch, dedupe overlap, optional diarization/ASR-fix patch
     -> enhance(notes + transcript + template + language) -> summary md + decisions + action items (JSON)
     -> title -> index in pm-knowledge -> tasks / .ics follow-ups -> export (docx/pdf/md/jsonl)
```
- **Channels**: mic = "You", loopback = "Others" (cheap diarization that works everywhere). Per-channel VAD means silence from either side costs nothing. When mic and loopback both carry a voice (speakers on), prefer the louder-VAD channel for that window; AEC in phase 2.
- **Live transcript**: segment-final every VAD chunk (1-3 s latency with whisper small on CPU, <1 s with GPU/turbo). Whisper size is chosen from `pm-local` hardware detection (RAM/GPU): <8 GB RAM -> base; 8-16 -> small (q8); GPU/16+ -> large-v3-turbo. The user can override.
- **Turkish**: Whisper multilingual models support `tr` (WER noticeably worse on tiny/base; recommend `small` minimum, `large-v3-turbo` ideal). Language modes: fixed `tr`, fixed `en`, or auto-detect per chunk (Whisper `detect_language`), plus a per-meeting "mixed TR/EN" prompt hint (initial prompt with glossary: company terms, names). Cloud STT BYOK options with solid Turkish: ElevenLabs Scribe, Deepgram nova-3, OpenAI gpt-4o-transcribe, Gemini. Free path: local whisper, or Groq/HF whisper endpoints already in the catalog if keyed. Enhancement prompts take `language` (so notes come out in Turkish regardless of mixed speech) and keep technical terms in English like anarlog's rule.
- **Notes enhancement with any Polymind model**: call through `pm-router` with the existing free-first model chain (Pollinations keyless default, free OpenRouter/Cerebras/Groq/Gemini free tiers, local Ollama/LM Studio). Long meetings: map-reduce (chunk transcript by ~6-8k tokens -> partial summaries -> final merge) so small free models work; context limit read from the catalog. Optional council pass (`pm-council`) for "review the summary" later, ties into M11 debate.
- **Templates**: JSON catalogue (18 ported + TR names) + user templates in `meeting_templates` table; auto-pick suggestion by calendar title/participants count (LLM-free heuristic first).
- **Action items -> tasks**: enhance step returns a structured block (`{text, assignee?, due?}` list) alongside markdown (second LLM call with JSON schema, or one call with tagged sections). Stored in `meeting_action_items`; "Create tasks" creates **disabled** scheduled-task proposals / chat task cards as the roadmap's "task proposals created disabled until the user enables them" rule says; follow-up `.ics` via `pm-artifacts::ics`; mail drafts via `eml`. Nothing is sent automatically.
- **Search**: after finalize, `ingest_text` the transcript + summary into a `meetings` collection in `pm-knowledge` (chunked with timestamps, metadata `{meeting_id, date, participants}`), so chat gets cited `[K#]` hits and the meetings page query box maps to `transcripts.get(query)` (FTS over utterances in our own table; knowledge store for semantic).
- **Export**: markdown + jsonl (what the UI asks for) always; docx/pdf via `pm-artifacts` from the summary + optional transcript appendix, exposed through `polymind.meetings.export` (new formats) because the vendored `transcripts.export` schema only allows `markdown|jsonl` (see 3.3 for the one-line UI change if we want docx/pdf in its menu).
- **Privacy**: all audio stays on disk locally unless the user picked a cloud STT/LLM; per-meeting indicator of "where did audio/text go"; consent reminder text (legal notice, Turkey KVKK and two-party-consent jurisdictions) shown at first record; retention setting (delete audio after N days, keep text).

### 3.3 Mapping onto the OpenClaw meetings page

What the vendored UI actually does (`apps/ui/ui/src/pages/meetings/*`, `pages/config/meeting-capture.tsx`, `packages/gateway-protocol/src/schema/transcripts.ts`):

| Method | Scope | Params | Result |
|---|---|---|---|
| `transcripts.list` | operator.read | `{limit<=200, cursor?, query?, providerId?, accountId?, agentId?, startedAfter?, startedBefore?}` (date-time) | `{sessions: Summary[], nextCursor: string\|null}` |
| `transcripts.get` | read | `{selector, includeUtterances?, limit<=100, cursor?, query?}` | `{session: Summary, summary?: {generatedAt, overview, decisions[], actionItems[], risks[], participants[], source?: "model"\|"heuristic", model?, markdown, utteranceCount}, utterances?: Utterance[], nextCursor}` |
| `transcripts.summarize` | **write** (timeout 120 s) | `{selector}` | same as `get` result (UI auto-calls it when a finished session has utterances but no `summary`) |
| `transcripts.export` | read | `{selector, format: "markdown"\|"jsonl"}` | `{selector, filename, mimeType, encoding:"base64", data, sizeBytes<=4 MiB}` |
| `transcripts.status` | read | `{}` | `{enabled, providers[{providerId,name,availability,sourceKinds[],canStart,canStop,canImport,autoStart{...}}], configuredSources[], active[Summary], latestTranscript, omitted{...}}` (used by Settings > Communications) |

- `Summary` = `{selector (opaque string, we use "pm:<meetingId>"), sessionId, title?, providerId, providerName?, source{providerId, kind: live-audio|live-caption|posthoc-transcript|recording-stt, meetingUrl?...}, startedAt, stoppedAt?, active, utteranceCount, participants[], hasSummary, summarySource?, overview<=280, agentId|null, updatedAt, lastUtteranceAt|null, activeSubscription}`.
- `Utterance` = `{sequence, id?, startedAt?, endedAt?, speakerId?, speakerLabel?, text, final?}`.
- Live view: the page polls (`refreshLive`) while `session.active`; there is **no push event**. So a growing `utteranceCount` + `lastUtteranceAt` + incremental `get` with `cursor` is sufficient. Strings in UI i18n (`en-meetings.ts`): "Live capture", "Waiting for speech...", "Summary updates about every 5 minutes as new speech is captured" -> **our live summary must refresh about every 5 min** (cheap rolling summary of the last window while recording, `summarySource:"model"`).
- Errors: access denied is detected by `isArchiveAccessDeniedError`; oversize pages use `INVALID_REQUEST` with `details.type = "transcript_result_too_large"` (UI retries with `limit=50`). Page size caps: 100 utterances, 1 MiB result.
- Provider mapping: one provider `polymind-local` (`name: "Polymind local capture"`, `sourceKinds:["live-audio","recording-stt"]`, `canStart:true`, `canStop:true`, `canImport:true`) so Settings shows it and sessions render. Imported audio files (drag a recording) = `kind:"recording-stt"` through the same pipeline via pm-media transcription.
- **Gaps in the vendored UI that need Polymind additions (all small, in our own files, not edits to upstream pages):**
  1. Start/stop/pause, device pickers (mic, loopback endpoint), language, STT engine, template picker, consent. Add `polymind.meetings.*` methods and a floating "Record" bar/section in the Polymind-owned UI area (same pattern as the other `polymind.*` pages).
  2. Export docx/pdf: add `polymind.meetings.export` (format `docx|pdf|md|jsonl|txt`) and a menu entry; or extend the `TranscriptsExportParams` union locally.
  3. Edit speaker names, edit notes, action-items->tasks buttons: Polymind methods.
- Proposed `polymind.meetings.*`: `capabilities` (platform, loopback available, models installed, permissions), `devices.list`, `start{title?,micDeviceId?,loopback?,language,sttEngine,template?,calendarEventId?}`, `pause`, `resume`, `stop`, `notes.save{meetingId, markdown}` (user's typed notes, steer enhance like anarlog's memo), `enhance{meetingId, templateId?, modelId?, language?}` (regenerate), `speakers.rename`, `actionItems.list|toTasks`, `templates.list|save|delete`, `models.list|download|cancel` (whisper ggml with progress via existing `EventSink`), `export`, `import{path}`, `delete{meetingId, withAudio}`, `search{query}` (knowledge-backed). Respect the repo rule that unavailable services answer `UNAVAILABLE` and are reported in capabilities (pattern in `polymind_studio.rs`).
- Gateway scopes: reads need `operator.read`, summarize/start/stop `operator.write` (matches `["transcripts.summarize","transcripts.*","operator.write"]` table in the protocol package). Add the five `transcripts.*` rows to `docs/OPENCLAW_PROTOCOL.md` when implementing.

### 3.4 Storage (own migrations in `pm-store`)
`meetings(id, title, status, started_at, ended_at, language, template_id, calendar_event_id, stt_engine, stt_model, llm_model, audio_dir, source_json, deleted_at)`, `meeting_utterances(meeting_id, seq, channel, start_ms, end_ms, speaker_id, text, final, confidence)` (+ FTS5 virtual table), `meeting_speakers(meeting_id, speaker_id, label, human_id?)`, `meeting_notes(meeting_id, kind user|summary, markdown, generation_meta_json, updated_at)`, `meeting_action_items(...)`, `meeting_templates(...)`. Rows instead of anarlog's one JSON words blob so paging (`cursor`) and FTS are cheap; word-level JSON optional column for later diarization alignment. Audio at `<data>/meetings/<id>/chunk-NNNN.wav` (16 kHz mono per channel) + `meeting.json` manifest for crash recovery (anarlog's recorder also recovers from crashes).

## 4. Windows and macOS specifics

### Windows (target 10 1809+/11)
- Mic: cpal (WASAPI shared). User may need Settings > Privacy & security > Microphone > "Let desktop apps access your microphone". Detect `E_ACCESSDENIED` -> show deep link `ms-settings:privacy-microphone`. WebView2/Tauri does not need to request it.
- System audio: **WASAPI loopback on the default render endpoint** (`wasapi` crate `AudioClient::initialize_client(&format, &Direction::Capture, EventsShared)` on a *render* device; the crate sets `AUDCLNT_STREAMFLAGS_LOOPBACK` when direction is Capture on a Render device). No permission prompt, no driver. Pitfalls solved in anarlog's code and worth copying: negotiate the mix format (often 48 kHz float stereo; downmix to mono), follow default-endpoint changes (headset plug/unplug, Bluetooth profile switch) with confirmation polls, MTA init per thread, **loopback delivers no packets when nothing is playing** (must handle silence/timeouts and optionally render silence, anarlog's `play_silence`), Bluetooth HFP headsets gate the mic (`mic_dropouts`).
- Optional later: per-process loopback (`ActivateAudioInterfaceAsync` with `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, Win10 2004+) to capture only Teams/Zoom and exclude own app audio. anarlog does not do this on Windows.
- Packaging: nothing special; bundle whisper models outside the installer (download on demand into `%APPDATA%`). GPU: whisper-rs `vulkan` feature for AMD/Intel/NVIDIA (CUDA only if user has toolkit; ship CPU + Vulkan builds).

### macOS (target 14.2+; 15 for the full tap API set used by cidre `macos_15_0`)
- Info.plist (Tauri `bundle.macOS.infoPlist`): `NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription` (CoreAudio process tap = "System Audio Recording Only" permission, separate from Screen Recording), and entitlement `com.apple.security.device.audio-input` for the hardened runtime. Screen Recording only if we later add the per-app helper.
- Permission flow: check with `tcc`-style Swift calls (`audio_capture_permission_status`) because there is no public API to *query* the tap permission except attempting to create the tap; anarlog uses a private/TCC-based check via swift-rs. Plan: attempt tap -> on failure show guidance to System Settings > Privacy & Security > Screen & System Audio Recording > "System Audio Recording Only".
- Process tap needs an aggregate device; the tap device name must be filtered out of input lists (anarlog `is_tap_device`).
- Dev builds are signed ad hoc -> TCC grants are lost on every rebuild; use a stable bundle id + signing identity for QA. macOS code cannot be built or tested on this machine; plan a macOS runner.
- Optionally Apple SpeechAnalyzer (macOS 26) as zero-download STT; CoreML whisper feature for ANE.

### Both
Single capture format 16 kHz mono f32 per channel internally; keep original-rate WAV for the recording; handle laptop sleep/resume and device removal by restarting the stream and marking a gap in the transcript.

## 5. Effort and milestones (one engineer; parallel work ok)

| Ms | Scope | Done when | Est. |
|---|---|---|---|
| MT0 | Probe + design (this doc); decide STT engine default; model provenance audit | devices listed on Win (done), plan approved | 0.5 w |
| MT1 | `pm-audio-capture` Windows: mic + loopback to WAV, level meters, device switching, recovery. Dev example `record_wav` | 30-min call recorded without drift/dropouts, both channels | 1.5 w |
| MT2 | `pm-meet` engine + SQLite schema + whisper.cpp-server/whisper-rs chunk STT + live utterances + model downloader | live transcript from real Teams call, TR and EN | 2 w |
| MT3 | Gateway: `transcripts.*` x5 + `polymind.meetings.*` + UI record bar; archive page works with real data; live polling | `/meetings` shows live + finished sessions in the Tauri app | 1.5 w |
| MT4 | Notes: enhance (templates ported, TR), title, rolling 5-min summary, map-reduce for long meetings, free-model routing, action items JSON, tasks/ics/eml | summary + next steps from a free model on a 1 h transcript | 1.5 w |
| MT5 | pm-knowledge indexing + search, export docx/pdf/md/jsonl, import audio file (recording-stt), retention/delete, consent UX | search finds old meeting; docx opens | 1 w |
| MT6 | macOS: process tap capture, permissions UI, CoreML/metal whisper, CI runner | recorded Zoom call on a Mac | 1.5-2 w |
| MT7 | Cloud STT BYOK streaming (Deepgram/AssemblyAI/Soniox), calendar (Google/Outlook/ics), diarization (pyannote+voiceprints), AEC | optional, ranked by demand | 2-3 w |

Total MT0-MT6 about 9.5-10 w; Windows-only MVP (MT0-MT4 with Windows capture) about 7 w to a usable daily driver, the "tiny" demo (MT1+MT2 CLI) about 3 w.

## 6. Key risks

1. **Vendoring cost**: anarlog crates are not on crates.io, are edition 2024, and are cross-wired (`audio-actual` pulls 7 internal crates). Expect a 1-2 day untangling and ongoing drift; pin the commit (`_vendor/anarlog` HEAD) in the notice file.
2. **Model licence provenance** (AEC, wespeaker embedding) is undocumented upstream; do not ship them until verified from the original model cards. Whisper/Silero/pyannote-segmentation are fine.
3. **Whisper quality for Turkish** on small/CPU: hallucinations on silence/music (mitigate with VAD masking, `no_speech` threshold, previous-text prompt off), degraded accuracy for code-switched TR/EN. The product promise should say "small or larger".
4. **Loopback edge cases on Windows** (no packets when silent, Bluetooth profile switches, exclusive-mode apps, echo with speakers). Mitigation = anarlog's recovery logic + headphone detection + dual-channel labels.
5. **macOS cannot be validated here**; tap permission UX and signing are known pain points. Treat macOS as MT6, not a promise for the first release.
6. **Vendored UI contract**: the page was designed for OpenClaw's own providers; any mismatch in `transcripts.*` payloads is rejected by the UI schema (closed objects, `additionalProperties` false). Implement exactly the schema above and test with the UI's `meetings-page.test-support.tsx` fixtures.
7. **Legal/consent**: recording others is regulated (KVKK, two-party-consent US states). Needs a first-run notice and a visible "recording" indicator; this is product risk more than code risk.
8. **Free LLM context limits** make long-meeting summaries fail without map-reduce; budget for it from the start.
9. **whisper-rs build** needs a C++ toolchain/cmake (and Vulkan SDK for GPU); on the user's machine confirm before committing to in-process whisper vs the whisper.cpp server sidecar (already supported by pm-media).
10. Scope creep: anarlog has chat, daily notes, CRM, calendars, sync. Keep the first release to record -> transcript -> notes -> export -> search.

## 7. Probe

`crates/pm-meet-probe/examples/list_devices.rs` (cpal 0.17 for mic/outputs, wasapi 0.23 for loopback-capable render endpoints with active-session counts), the same crates and calls anarlog uses. Run: `cargo run -p pm-meet-probe --example list_devices`. It opens no audio stream and records nothing. It is a workspace member (only change outside docs; Cargo.lock gets cpal/wasapi entries).

Result on the dev machine (2026-12-21, Windows 11): cpal host = Wasapi; 2 mic inputs (default "Mikrofon Dizisi"), 4 render endpoints (default JBL TOUR ONE M2 headset, Realtek speakers, 2 HDMI monitors) all enumerated with active-session counts. This confirms loopback has several candidate endpoints and that the "follow the endpoint with a foreign active session" logic from anarlog matters here (headset, speakers and monitors all show sessions). Note the Bluetooth headset is both an input and an output, i.e. the HFP mic-gating risk (section 6) applies to this very machine.
