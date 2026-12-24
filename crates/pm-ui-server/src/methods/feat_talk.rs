//! Polymind "talk" screens: voice conversation (speech to text, the chat session answers, text to speech).
//!
//! Real parts: transcription and speech go through the user's usable media models (`pm_media::MediaHub::run_once`,
//! no Studio job is created, the temporary audio files are removed right away); the settings are stored in the
//! app key-value store; the streaming dictation protocol of the composer microphone (`talk.session.*`) buffers the
//! audio the browser sends and transcribes it when the session closes (batch, no live partial text).
//!
//! Not supported, said honestly: wake word (`voicewake.get` answers `supported:false`), realtime duplex voice
//! providers (the catalog lists none), playback speed on the server side (the page applies it in the browser).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use pm_types::*;
use serde_json::{json, Map, Value};

use crate::ctx::UiCtx;
use crate::wire::{p_bool, p_str, RpcError, RpcResult};

/// Methods this module answers on top of the ones the core list already advertises (`talk.catalog`, `talk.config`).
pub const METHODS: &[&str] = &[
    "polymind.talk.state",
    "polymind.talk.settings.set",
    "polymind.talk.transcribe",
    "talk.speak",
    "tts.speak",
    "talk.session.create",
    "talk.session.resume",
    "talk.session.appendAudio",
    "talk.session.close",
    "talk.dictation.recovery",
    "voicewake.get",
];

const KV_SETTINGS: &str = "polymind/talk/settings";
const MODEL_CACHE_TTL: Duration = Duration::from_secs(20);
const MAX_SPEECH_CHARS: usize = 4000;
/// What still fits in one WebSocket frame once base64-encoded: a bigger one closes the connection instead of getting
/// an answer.
const MAX_UPLOAD_BYTES: usize = super::feat_meetings::MAX_UPLOAD_BYTES;
const DICTATION_RATE_HZ: u32 = 8000;
const DICTATION_MAX_BYTES: usize = DICTATION_RATE_HZ as usize * 60 * 10; // ten minutes of g711 audio
const DICTATION_TTL: Duration = Duration::from_secs(20 * 60);
/// Open dictations of one window, and of all windows together (each may hold [`DICTATION_MAX_BYTES`]).
const DICTATION_MAX_OPEN: usize = 8;
const DICTATION_MAX_TOTAL: usize = 64;
/// With all places taken, a session that got no audio for this long gives its place to a new one (an open microphone
/// sends audio all the time, so such a session was left behind by a closed window). A window that lost its connection
/// has the same time to come back for its session (`talk.session.resume`).
const DICTATION_IDLE: Duration = Duration::from_secs(60);
const WAKE_REASON: &str = "Wake word needs a microphone that is always listening, which a browser tab cannot do safely. It is not supported in Polymind yet.";

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    let answer: RpcResult = match method {
        "voicewake.get" => Ok(json!({ "triggers": [], "enabled": false, "supported": false, "reason": WAKE_REASON })),
        "talk.catalog" => catalog(ctx).await,
        "talk.config" => config(ctx).await,
        "polymind.talk.state" => state(ctx, p).await,
        "polymind.talk.settings.set" => settings_set(ctx, p).await,
        "polymind.talk.transcribe" => transcribe_upload(ctx, p).await,
        "talk.speak" | "tts.speak" => speak(ctx, p).await,
        "talk.session.create" => session_create(ctx, p),
        "talk.session.resume" => session_resume(ctx, p),
        "talk.session.appendAudio" => session_append(p),
        "talk.session.close" => session_close(ctx, p).await,
        "talk.dictation.recovery" => Ok(json!({ "status": "unavailable" })),
        _ => return None,
    };
    Some(answer.map_err(|e| in_reader_language(ctx, e)))
}

/// The errors of this file are written in English (events carry both languages, see `talk_error_frame`); the answer
/// to a request is in the language of the window that asked. The code is the same in both.
fn in_reader_language(ctx: &UiCtx, mut e: RpcError) -> RpcError {
    if crate::translate::prefers_turkish(ctx) {
        if let Some(t) = talk_error_tr(&e.message) {
            e.message = t;
        }
    }
    e
}

// ================================================================== settings

#[derive(Debug, Clone, PartialEq)]
struct Settings {
    /// `auto` or a two letter language code.
    language: String,
    voice: String,
    speed: f64,
    /// `provider/model`, empty = automatic.
    stt_model: String,
    /// `provider/model`, empty = automatic, `browser` = the browser's own voice.
    tts_model: String,
    auto_speak: bool,
    /// `continuous` (listen again after each answer) or `push` (one turn per press).
    mode: String,
    silence_ms: u64,
    /// Session the conversation is written to; empty = the main session.
    session_key: String,
    /// Delivery style for Gemini voices ("cheerful", "calm and slow"); empty = none.
    style: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { language: "auto".into(), voice: String::new(), speed: 1.0, stt_model: String::new(), tts_model: String::new(), auto_speak: true, mode: "continuous".into(), silence_ms: 1000, session_key: String::new(), style: String::new() }
    }
}

impl Settings {
    fn from_value(v: &Value) -> Self {
        let d = Self::default();
        let s = |k: &str, def: &str| v.get(k).and_then(Value::as_str).map(str::trim).unwrap_or(def).to_string();
        let mut out = Self {
            language: s("language", &d.language),
            voice: s("voice", ""),
            speed: v.get("speed").and_then(Value::as_f64).unwrap_or(d.speed),
            stt_model: s("sttModel", ""),
            tts_model: s("ttsModel", ""),
            auto_speak: v.get("autoSpeak").and_then(Value::as_bool).unwrap_or(d.auto_speak),
            mode: s("mode", &d.mode),
            silence_ms: v.get("silenceMs").and_then(Value::as_u64).unwrap_or(d.silence_ms),
            session_key: s("sessionKey", ""),
            style: s("speechStyle", ""),
        };
        out.clamp();
        out
    }

    fn clamp(&mut self) {
        if self.language != "auto" && !(self.language.len() == 2 && self.language.chars().all(|c| c.is_ascii_lowercase())) {
            self.language = "auto".into();
        }
        self.speed = if self.speed.is_finite() { self.speed.clamp(0.5, 2.0) } else { 1.0 };
        self.speed = (self.speed * 20.0).round() / 20.0;
        if self.mode != "push" {
            self.mode = "continuous".into();
        }
        self.silence_ms = self.silence_ms.clamp(400, 4000);
        // By characters: `String::truncate` panics inside a multi-byte letter.
        self.voice = self.voice.chars().take(120).collect();
        self.session_key = self.session_key.chars().take(200).collect();
        self.stt_model = self.stt_model.chars().take(200).collect();
        self.tts_model = self.tts_model.chars().take(200).collect();
        self.style = self.style.chars().filter(|c| !matches!(c, '[' | ']' | '\n' | '\r')).take(200).collect();
    }

    fn to_value(&self) -> Value {
        json!({
            "language": self.language, "voice": self.voice, "speed": self.speed, "sttModel": self.stt_model,
            "ttsModel": self.tts_model, "autoSpeak": self.auto_speak, "mode": self.mode, "silenceMs": self.silence_ms,
            "sessionKey": self.session_key, "speechStyle": self.style,
        })
    }

    fn language_code(&self) -> Option<String> {
        (self.language != "auto").then(|| self.language.clone())
    }
}

async fn load_settings(ctx: &UiCtx) -> Settings {
    match ctx.deps.store.kv_get(KV_SETTINGS).await {
        Ok(Some(v)) => Settings::from_value(&v),
        _ => Settings::default(),
    }
}

/// Held while the settings are read, changed and saved: two windows changing different settings at once would
/// otherwise lose one of the changes.
static SETTINGS_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn settings_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let _write = SETTINGS_WRITE.lock().await;
    let patch = p.get("settings").unwrap_or(p);
    let mut cur = load_settings(ctx).await.to_value();
    if let (Some(obj), Some(upd)) = (cur.as_object_mut(), patch.as_object()) {
        for k in ["language", "voice", "speed", "sttModel", "ttsModel", "autoSpeak", "mode", "silenceMs", "sessionKey", "speechStyle"] {
            if let Some(v) = upd.get(k) {
                obj.insert(k.to_string(), v.clone());
            }
        }
    }
    let next = Settings::from_value(&cur);
    // Only models that can be used right now may be chosen.
    if !next.stt_model.is_empty() {
        let m = usable_model(ctx, MediaKind::Transcription, &next.stt_model).await?;
        if m.is_none() {
            return Err(RpcError::invalid(format!("{} cannot be used for transcription right now (add its key in Accounts & models, or pick another model)", next.stt_model)).with_detail_code("MODEL_NOT_USABLE"));
        }
    }
    if !next.tts_model.is_empty() && next.tts_model != "browser" {
        let m = usable_model(ctx, MediaKind::Speech, &next.tts_model).await?;
        if m.is_none() {
            return Err(RpcError::invalid(format!("{} cannot be used for speech right now (add its key in Accounts & models, or pick another model)", next.tts_model)).with_detail_code("MODEL_NOT_USABLE"));
        }
    }
    ctx.deps.store.kv_set(KV_SETTINGS, &next.to_value()).await.map_err(|e| RpcError::new("INTERNAL", e.to_string()))?;
    // the Talk page and the composer of other windows read the settings again
    ctx.emit_event("talk.event", json!({ "type": "settings", "ts": crate::wire::now() }));
    Ok(json!({ "settings": next.to_value() }))
}

// ================================================================== models

fn media(ctx: &UiCtx) -> Result<Arc<pm_media::MediaHub>, RpcError> {
    ctx.deps.extras.media.clone().ok_or_else(|| RpcError::unavailable("voice needs the media service, which is not configured here").with_detail_code("MEDIA_UNAVAILABLE"))
}

#[allow(clippy::type_complexity)] // a single cache slot: (filled at, models)
static MODEL_CACHE: OnceLock<Mutex<Option<(Instant, Vec<MediaModelInfo>)>>> = OnceLock::new();

/// All speech and transcription models (cached for a few seconds: listing probes local servers).
async fn voice_models(ctx: &UiCtx, fresh: bool) -> Result<Vec<MediaModelInfo>, RpcError> {
    let cache = MODEL_CACHE.get_or_init(|| Mutex::new(None));
    if !fresh {
        if let Some((at, list)) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if at.elapsed() < MODEL_CACHE_TTL {
                return Ok(list.clone());
            }
        }
    }
    let list: Vec<MediaModelInfo> = media(ctx)?.list_models().await.into_iter().filter(|m| matches!(m.kind, MediaKind::Speech | MediaKind::Transcription)).collect();
    *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), list.clone()));
    Ok(list)
}

fn provider_rank(kind: MediaKind, provider: &str) -> u8 {
    match (kind, provider) {
        (_, "local") => 0,
        (MediaKind::Transcription, "groq") => 1,
        (MediaKind::Speech, "pollinations") => 1,
        (_, "cloudflare") => 2,
        (_, "gemini") => 3,
        (_, "huggingface") => 4,
        (_, "elevenlabs") => 5,
        (_, "edge") => 9,
        _ => 6,
    }
}

/// Two letter language the ranking should favour: the one chosen in the settings, else the page language.
fn rank_language(settings: &Settings, p: &Value) -> Option<String> {
    settings.language_code().or_else(|| {
        p_str(p, "uiLanguage").map(pm_media::lang::base_code).filter(|l| l.len() == 2 && l.chars().all(|c| c.is_ascii_lowercase()))
    })
}

/// Turkish letters that other Latin languages in the list do not use.
/// Turkish text without a language setting: letters only Turkish has (ğ ı İ ş), helped by ç ö ü (German and others
/// have some of those) and common short Turkish words, so "Bugün çok güzel, değil mi?" is read with a Turkish voice.
fn looks_turkish(text: &str) -> bool {
    const WORDS: [&str; 16] = ["ve", "bir", "bu", "için", "değil", "evet", "hayır", "merhaba", "teşekkürler", "çok", "ne", "mi", "mı", "ama", "şimdi", "nasıl"];
    let only = text.chars().filter(|c| matches!(c, 'ğ' | 'Ğ' | 'ı' | 'İ' | 'ş' | 'Ş')).count();
    let shared = text.chars().filter(|c| matches!(c, 'ç' | 'Ç' | 'ö' | 'Ö' | 'ü' | 'Ü')).count();
    let lower = text.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| WORDS.contains(w)).count();
    only >= 2 || (only >= 1 && (shared >= 1 || words >= 1)) || (shared >= 1 && words >= 2) || words >= 3
}

/// `(rank, model)` of the usable models of one kind, best first. Rank `None` = the model is known not to support
/// the language (English only voices for Turkish text): it stays listed but is never chosen automatically.
/// Without a language: by the catalog's `free` flag, then by provider preference. With one: by language fit first.
fn ranked(list: &[MediaModelInfo], kind: MediaKind, lang: Option<&str>) -> Vec<(Option<u8>, MediaModelInfo)> {
    let mut v: Vec<(Option<u8>, MediaModelInfo)> = list
        .iter()
        .filter(|m| m.kind == kind && !m.needs_key)
        .map(|m| (lang.map_or(Some(0), |l| pm_media::lang::rank(kind, &m.model.to_string(), l)), m.clone()))
        .collect();
    v.sort_by_key(|(r, m)| (r.unwrap_or(u8::MAX), !m.free, provider_rank(kind, &m.model.provider)));
    v
}

/// Usable models of one kind, best first (those unfit for `lang` last).
fn usable_sorted(list: &[MediaModelInfo], kind: MediaKind, lang: Option<&str>) -> Vec<MediaModelInfo> {
    ranked(list, kind, lang).into_iter().map(|(_, m)| m).collect()
}

/// The model automatic mode picks, with its rank.
fn auto_pick(list: &[MediaModelInfo], kind: MediaKind, lang: Option<&str>) -> Option<(u8, MediaModelInfo)> {
    ranked(list, kind, lang).into_iter().find_map(|(r, m)| r.map(|r| (r, m)))
}

async fn usable_model(ctx: &UiCtx, kind: MediaKind, id: &str) -> Result<Option<MediaModelInfo>, RpcError> {
    let list = voice_models(ctx, true).await?;
    Ok(list.into_iter().find(|m| m.kind == kind && !m.needs_key && m.model.to_string() == id))
}

/// The models to try, in order: the chosen one (if set and usable), else the best fitting ones when automatic.
async fn candidates(ctx: &UiCtx, kind: MediaKind, chosen: &str, lang: Option<&str>) -> Result<Vec<MediaModelInfo>, RpcError> {
    let list = voice_models(ctx, false).await?;
    if !chosen.is_empty() && chosen != "browser" {
        return Ok(usable_sorted(&list, kind, lang).into_iter().filter(|m| m.model.to_string() == chosen).collect());
    }
    Ok(ranked(&list, kind, lang).into_iter().filter_map(|(r, m)| r.map(|_| m)).take(3).collect())
}

fn model_json(m: &MediaModelInfo, lang: Option<&str>) -> Value {
    let id = m.model.to_string();
    let supports = |l: &str| pm_media::lang::supports(&id, l);
    let unfit = lang.is_some_and(|l| supports(l) == pm_media::lang::Support::No);
    json!({
        "id": id, "provider": m.model.provider, "model": m.model.model, "displayName": m.display_name,
        "free": m.free, "local": m.local, "voices": m.voices, "description": m.description,
        "languages": pm_media::lang::languages(&id),
        "turkish": supports("tr") == pm_media::lang::Support::Yes,
        "turkishReason": pm_media::lang::turkish_reason(m.kind, &id),
        "unfitForLanguage": unfit,
    })
}

fn locked_json(list: &[MediaModelInfo], kind: MediaKind) -> Vec<Value> {
    let mut seen: Vec<String> = vec![];
    for m in list.iter().filter(|m| m.kind == kind && m.needs_key) {
        if !seen.contains(&m.model.provider) {
            seen.push(m.model.provider.clone());
        }
    }
    seen.into_iter()
        .map(|p| {
            let turkish = list.iter().any(|m| m.kind == kind && m.needs_key && m.model.provider == p && pm_media::lang::turkish_reason(kind, &m.model.to_string()).is_some());
            json!({ "provider": p, "label": provider_label(&p), "signupUrl": pm_media::util::key_info(&p).map(|k| k.url), "turkishRecommended": turkish })
        })
        .collect()
}

fn provider_label(provider: &str) -> String {
    match pm_media::util::key_info(provider) {
        Some(k) => k.name.to_string(),
        None => match provider {
            "pollinations" => "Pollinations".into(),
            "local" => "Local".into(),
            "edge" => "Edge TTS".into(),
            other => other.to_string(),
        },
    }
}

async fn state(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let settings = load_settings(ctx).await;
    let list = match voice_models(ctx, p_bool(p, "refresh").unwrap_or(false)).await {
        Ok(l) => l,
        Err(e) => {
            return Ok(json!({ "available": false, "reason": e.message, "settings": settings.to_value(), "stt": { "models": [] }, "tts": { "models": [] }, "wake": wake_json() }));
        }
    };
    let lang = rank_language(&settings, p);
    let lang = lang.as_deref();
    let stt = usable_sorted(&list, MediaKind::Transcription, lang);
    let tts = usable_sorted(&list, MediaKind::Speech, lang);
    let stt_auto = auto_pick(&list, MediaKind::Transcription, lang);
    let tts_auto = auto_pick(&list, MediaKind::Speech, lang);
    let auto_stt = stt_auto.as_ref().map(|(_, m)| m.model.to_string());
    let auto_tts = tts_auto.as_ref().map(|(_, m)| m.model.to_string());
    let auto_reason = |a: &Option<(u8, MediaModelInfo)>| -> Option<&'static str> {
        let (_, m) = a.as_ref()?;
        (lang == Some("tr")).then(|| pm_media::lang::turkish_reason(m.kind, &m.model.to_string())).flatten()
    };
    let stt_active = if settings.stt_model.is_empty() { auto_stt.clone() } else { stt.iter().any(|m| m.model.to_string() == settings.stt_model).then(|| settings.stt_model.clone()) };
    let tts_active = match settings.tts_model.as_str() {
        "" => auto_tts.clone(),
        "browser" => Some("browser".into()),
        chosen => tts.iter().any(|m| m.model.to_string() == chosen).then(|| chosen.to_string()),
    };
    Ok(json!({
        "available": true,
        "settings": settings.to_value(),
        "language": lang,
        "stt": { "models": stt.iter().map(|m| model_json(m, lang)).collect::<Vec<_>>(), "auto": auto_stt, "autoReason": auto_reason(&stt_auto), "active": stt_active, "locked": locked_json(&list, MediaKind::Transcription) },
        "tts": { "models": tts.iter().map(|m| model_json(m, lang)).collect::<Vec<_>>(), "auto": auto_tts, "autoReason": auto_reason(&tts_auto), "autoTier": tts_auto.as_ref().map(|(r, _)| *r), "active": tts_active, "locked": locked_json(&list, MediaKind::Speech) },
        "local": local_json().await,
        "wake": wake_json(),
    }))
}

static HARDWARE: OnceLock<pm_local::HardwareInfo> = OnceLock::new();

/// Local speech servers: is whisper.cpp answering, and (if not) the model that fits this machine plus the exact
/// install commands. The commands are only shown; Polymind never runs them.
async fn local_json() -> Value {
    let url = format!("http://127.0.0.1:{}", pm_local::whisper::PORT);
    // the demo asks nothing on this machine (as in polymind_local.rs)
    let demo = std::env::var(super::polymind_local::FAKE_ENV).is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let running = !demo && pm_media::providers::local::whisper_running(&url).await;
    if HARDWARE.get().is_none() {
        let _ = HARDWARE.set(pm_local::detect_hardware(None).await);
    }
    let hw = HARDWARE.get().expect("hardware detected");
    let pick = pm_local::whisper::pick(hw);
    let has_brew = pm_local::proc::find_in_path("brew").is_some();
    json!({
        "whisper": {
            "running": running, "url": url, "os": hw.os, "ramMb": hw.ram.total_mb,
            "pick": pick, "guide": pm_local::whisper::guide(&hw.os, has_brew, &pick.model),
            "licence": "whisper.cpp and the Whisper weights are MIT licensed",
        },
        "tts": {
            "note": "No local Turkish voice server is offered: Kokoro has no Turkish, and the Turkish Piper voice is non-commercial (CC BY-NC-SA) while the current Piper engine is GPL-3. Use Gemini TTS or your system's Turkish voice.",
        },
    })
}

fn wake_json() -> Value {
    json!({ "enabled": false, "supported": false, "reason": WAKE_REASON })
}

// ================================================================== catalog / config

fn provider_group(list: &[MediaModelInfo], kind: MediaKind) -> Vec<Value> {
    let mut order: Vec<String> = vec![];
    for m in list.iter().filter(|m| m.kind == kind) {
        if !order.contains(&m.model.provider) {
            order.push(m.model.provider.clone());
        }
    }
    let mut out: Vec<(bool, Value)> = vec![];
    for prov in order {
        let models: Vec<&MediaModelInfo> = list.iter().filter(|m| m.kind == kind && m.model.provider == prov).collect();
        let configured = models.iter().any(|m| !m.needs_key);
        let mut voices: Vec<String> = vec![];
        let mut by_model = Map::new();
        for m in &models {
            if !m.voices.is_empty() {
                by_model.insert(m.model.model.clone(), json!(m.voices));
                for v in &m.voices {
                    if !voices.contains(v) {
                        voices.push(v.clone());
                    }
                }
            }
        }
        let mut entry = Map::new();
        entry.insert("id".into(), json!(prov));
        entry.insert("label".into(), json!(provider_label(&prov)));
        entry.insert("configured".into(), json!(configured));
        if models.iter().all(|m| m.local) {
            entry.insert("local".into(), json!(true));
        }
        if !configured && pm_media::util::key_info(&prov).is_some() {
            entry.insert("apiKeyRequired".into(), json!(true));
            entry.insert("authRoute".into(), json!("api-key"));
        }
        entry.insert("models".into(), json!(models.iter().map(|m| m.model.model.clone()).collect::<Vec<_>>()));
        if !voices.is_empty() {
            entry.insert("voices".into(), json!(voices));
            entry.insert("voicesByModel".into(), Value::Object(by_model));
        }
        if let Some(first) = models.iter().find(|m| !m.needs_key).or(models.first()) {
            entry.insert("defaultModel".into(), json!(first.model.model));
        }
        out.push((configured, Value::Object(entry)));
    }
    out.sort_by_key(|(c, _)| !*c);
    out.into_iter().map(|(_, v)| v).collect()
}

async fn catalog(ctx: &Arc<UiCtx>) -> RpcResult {
    let list = voice_models(ctx, false).await.unwrap_or_default();
    let settings = load_settings(ctx).await;
    let stt = provider_group(&list, MediaKind::Transcription);
    let tts = provider_group(&list, MediaKind::Speech);
    let lang = settings.language_code();
    let stt_active = auto_pick(&list, MediaKind::Transcription, lang.as_deref()).map(|(_, m)| m.model.provider);
    let tts_active = auto_pick(&list, MediaKind::Speech, lang.as_deref()).map(|(_, m)| m.model.provider);
    let mut speech = Map::new();
    speech.insert("ready".into(), json!(tts_active.is_some()));
    if let Some(a) = tts_active {
        speech.insert("activeProvider".into(), json!(a));
    }
    speech.insert("providers".into(), json!(tts));
    let mut transcription = Map::new();
    transcription.insert("ready".into(), json!(stt_active.is_some()));
    if let Some(a) = stt_active {
        transcription.insert("activeProvider".into(), json!(a));
    }
    transcription.insert("providers".into(), json!(stt));
    Ok(json!({
        "modes": ["stt-tts", "transcription"],
        "transports": ["gateway-relay"],
        "brains": ["agent-consult", "none"],
        "speech": Value::Object(speech),
        "transcription": Value::Object(transcription),
        "realtime": { "ready": false, "providers": [] },
    }))
}

async fn config(ctx: &Arc<UiCtx>) -> RpcResult {
    let settings = load_settings(ctx).await;
    let list = voice_models(ctx, false).await.unwrap_or_default();
    let lang = settings.language_code();
    let stt = usable_sorted(&list, MediaKind::Transcription, lang.as_deref());
    let tts = usable_sorted(&list, MediaKind::Speech, lang.as_deref());
    let browser_voice = settings.tts_model == "browser";
    let tts_provider = match settings.tts_model.as_str() {
        "" => tts.first().map(|m| m.model.provider.clone()),
        "browser" => None,
        chosen => chosen.split_once('/').map(|(p, _)| p.to_string()),
    };
    let mut talk = Map::new();
    talk.insert("silenceTimeoutMs".into(), json!(settings.silence_ms));
    talk.insert("interruptOnSpeech".into(), json!(true));
    if let Some(code) = settings.language_code() {
        talk.insert("speechLocale".into(), json!(code));
    }
    if let Some(p) = &tts_provider {
        talk.insert("provider".into(), json!(p));
        talk.insert("resolved".into(), json!({ "provider": p, "config": {} }));
    }
    // The composer's voice conversation needs a transcription model and a server side speech model.
    if !stt.is_empty() && tts_provider.is_some() && !browser_voice {
        talk.insert("realtime".into(), json!({ "mode": "stt-tts", "transport": "gateway-relay", "brain": "agent-consult" }));
    }
    Ok(json!({ "config": {
        "talk": Value::Object(talk),
        "session": { "mainKey": "main" },
        "clientHints": { "realtime": { "gatewayRelaySupported": false } },
    } }))
}

// ================================================================== speech

/// Text to say out loud: no code blocks, no markdown marks, no link targets.
fn clean_for_speech(text: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut l = t.trim_start_matches(['#', '>']).trim_start();
        for bullet in ["- ", "* ", "+ "] {
            if let Some(rest) = l.strip_prefix(bullet) {
                l = rest;
                break;
            }
        }
        // [label](target) -> label
        let mut s = String::with_capacity(l.len());
        let chars: Vec<char> = l.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '[' {
                if let Some(close) = chars[i..].iter().position(|c| *c == ']') {
                    let after = i + close + 1;
                    if chars.get(after) == Some(&'(') {
                        if let Some(end) = chars[after..].iter().position(|c| *c == ')') {
                            s.extend(&chars[i + 1..i + close]);
                            i = after + end + 1;
                            continue;
                        }
                    }
                }
            }
            // Markdown markers go; the same sign inside a word or a number stays ("snake_case", "2*3", "~5").
            let inside = |k: usize| k > 0 && chars.get(k + 1).is_some_and(|n| n.is_alphanumeric()) && chars[k - 1].is_alphanumeric();
            let marker = chars[i] == '`' || (matches!(chars[i], '*' | '_' | '~') && !inside(i) && !(chars[i] == '~' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())));
            if !marker {
                s.push(chars[i]);
            }
            i += 1;
        }
        let s = s.trim();
        if !s.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(s);
        }
    }
    out
}

async fn speak(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let raw = p.get("text").and_then(Value::as_str).unwrap_or("");
    // without the characters nobody can hear (control characters, text direction marks)
    let cleaned = super::feat_meetings::clean_line(&clean_for_speech(raw));
    // Longer text is cut at MAX_SPEECH_CHARS; the answer says so (`truncated`, `totalChars`) so the page can tell.
    let total_chars = cleaned.chars().count();
    let truncated = total_chars > MAX_SPEECH_CHARS;
    let text: String = cleaned.chars().take(MAX_SPEECH_CHARS).collect();
    if text.trim().is_empty() {
        return Err(RpcError::invalid("there is nothing to say once code and formatting are removed").with_detail_code("NOTHING_TO_SAY"));
    }
    let settings = load_settings(ctx).await;
    let hub = media(ctx)?;
    let mut chosen = settings.tts_model.clone();
    if let Some(m) = p_str(p, "modelId").filter(|m| m.contains('/')) {
        chosen = m.to_string();
    }
    if chosen == "browser" {
        return Err(RpcError::unavailable("the browser voice is selected: the page speaks with the browser, not the server").with_detail_code("BROWSER_VOICE_SELECTED"));
    }
    // Language of the text: the setting, else Turkish letters in the text itself, else the page language.
    let lang = settings.language_code().or_else(|| looks_turkish(&text).then(|| "tr".to_string())).or_else(|| rank_language(&settings, p));
    let cands = candidates(ctx, MediaKind::Speech, &chosen, lang.as_deref()).await?;
    if cands.is_empty() {
        let lang_name = lang.as_deref().map(pm_media::providers::gemini::language_name);
        let (code, msg) = if chosen.is_empty() {
            match lang_name {
                Some(n) => ("NO_TTS_MODEL_FOR_LANGUAGE", format!("no usable speech model speaks {n}: add a Google AI Studio (Gemini) key in Accounts & models, or use the browser voice")),
                None => ("NO_TTS_MODEL", "no speech model is usable: add a key in Accounts & models, start a local speech server, or use the browser voice".to_string()),
            }
        } else {
            ("MODEL_NOT_USABLE", format!("{chosen} cannot be used for speech right now"))
        };
        return Err(RpcError::unavailable(msg).with_detail_code(code));
    }
    let wanted_voice = p_str(p, "voiceId").map(str::to_string).or_else(|| (!settings.voice.is_empty()).then(|| settings.voice.clone()));
    let mut last_err = String::new();
    for m in cands {
        let voice = wanted_voice.clone().filter(|v| m.voices.is_empty() || m.voices.contains(v));
        let style = p_str(p, "style").map(str::to_string).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| settings.style.clone());
        // Only Gemini voices read a style; others would speak the directive aloud.
        let prompt = if m.model.provider == "gemini" && !style.trim().is_empty() { format!("[[style: {}]]\n{text}", style.trim()) } else { text.clone() };
        let req = MediaRequest { kind: Some(MediaKind::Speech), prompt, models: vec![m.model.clone()], voice, language: p_str(p, "language").map(str::to_string).or_else(|| settings.language_code()), ..Default::default() };
        match hub.run_once(req).await {
            Ok(assets) => {
                let Some(a) = assets.first().filter(|a| !a.path.is_empty()) else {
                    pm_media::oneshot::remove_assets(&assets).await;
                    last_err = format!("{}: it returned no audio", m.model);
                    continue;
                };
                let bytes = tokio::fs::read(&a.path).await;
                let ext = std::path::Path::new(&a.path).extension().and_then(|e| e.to_str()).unwrap_or("mp3").to_string();
                let mime = a.mime.clone();
                pm_media::oneshot::remove_assets(&assets).await;
                let bytes = bytes.map_err(|e| RpcError::new("INTERNAL", format!("cannot read the generated audio: {e}")))?;
                return Ok(json!({
                    "audioBase64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                    "provider": m.model.provider, "outputFormat": ext, "mimeType": mime, "fileExtension": ext, "model": m.model.to_string(),
                    "truncated": truncated, "spokenChars": total_chars.min(MAX_SPEECH_CHARS), "totalChars": total_chars,
                }));
            }
            Err(e) => last_err = format!("{}: {}", m.model, failure_reason(&e)),
        }
    }
    Err(RpcError::new("UNAVAILABLE", format!("speech failed ({last_err})")).with_detail_code("SPEECH_FAILED"))
}

/// Why a model failed, in English and Turkish (voice models here, the models of a meeting in `feat_meetings`). The provider's own answer can hold account ids or parts of a key and
/// is in the provider's language, so it is never passed on; the kind of failure is what the user can act on.
const FAILURE_REASONS: [(&str, &str); 13] = [
    ("its key was not accepted", "anahtarı kabul edilmedi"),
    ("too many requests right now, try again shortly", "şu anda çok fazla istek var, biraz sonra yeniden deneyin"),
    ("its usage limit is reached", "kullanım sınırına ulaşıldı"),
    ("it refused the request", "isteği reddetti"),
    ("the provider does not offer this model any more", "sağlayıcı bu modeli artık sunmuyor"),
    ("it could not be reached", "sunucusuna ulaşılamadı"),
    ("the provider has a problem right now", "sağlayıcıda şu anda bir sorun var"),
    ("it cannot do this", "bunu yapamıyor"),
    ("it did not answer in time", "zamanında yanıt vermedi"),
    ("it returned no audio", "ses döndürmedi"),
    ("it failed", "başarısız oldu"),
    ("it returned nothing", "hiçbir şey döndürmedi"),
    ("the app was closed while it ran", "çalışırken uygulama kapandı"),
];

fn provider_reason_index(e: &ProviderError) -> usize {
    match e {
        ProviderError::Auth { .. } => 0,
        ProviderError::RateLimited { .. } => 1,
        ProviderError::QuotaExhausted { .. } => 2,
        ProviderError::BadRequest { .. } | ProviderError::ContextTooLong { .. } => 3,
        ProviderError::ModelNotFound { .. } => 4,
        ProviderError::Network { .. } => 5,
        ProviderError::Server { .. } => 6,
        ProviderError::Unsupported { .. } => 7,
        ProviderError::Cancelled | ProviderError::Other { .. } => 10,
    }
}

/// The kind of failure of a chat model.
pub(super) fn provider_failure_reason(e: &ProviderError) -> &'static str {
    FAILURE_REASONS[provider_reason_index(e)].0
}

/// The kind of failure of a media job, from the text the media hub stored for it.
pub(super) fn job_failure_reason(error: &str) -> &'static str {
    const STARTS: [(&str, usize); 13] = [
        ("authentication failed:", 0),
        ("rate limited:", 1),
        ("quota exhausted:", 2),
        ("bad request:", 3),
        ("context too long:", 3),
        ("model not found:", 4),
        ("network error:", 5),
        ("server error (", 6),
        ("unsupported:", 7),
        ("timed out after ", 8),
        ("provider returned no ", 11),
        ("provider returned an empty file", 11),
        ("interrupted (", 12),
    ];
    FAILURE_REASONS[STARTS.iter().find(|(s, _)| error.starts_with(s)).map_or(10, |(_, i)| *i)].0
}

pub(super) fn failure_reason(e: &PmError) -> &'static str {
    let i = match e {
        PmError::Provider(p) => provider_reason_index(p),
        // `MediaHub::run_once` words its own time limit
        PmError::Other(m) if m.contains(" did not answer within ") => 8,
        PmError::Other(m) if m.contains(" is busy with other media jobs") => 1,
        _ => 10,
    };
    FAILURE_REASONS[i].0
}

/// `(model: reason)` with the reason in Turkish.
fn failure_tr(rest: &str) -> String {
    let known = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')).and_then(model_failure_tr);
    known.map_or_else(|| rest.to_string(), |k| format!("({k})"))
}

/// `model: reason` with the reason in Turkish; `None` when it is not one of [`FAILURE_REASONS`].
pub(super) fn model_failure_tr(text: &str) -> Option<String> {
    FAILURE_REASONS.iter().find_map(|(en, tr)| text.strip_suffix(en).filter(|model| model.ends_with(": ")).map(|model| format!("{model}{tr}")))
}

// ================================================================== transcription

fn ext_for_mime(mime: &str) -> &'static str {
    let m = mime.to_ascii_lowercase();
    if m.contains("webm") {
        "webm"
    } else if m.contains("ogg") || m.contains("opus") {
        "ogg"
    } else if m.contains("mp4") || m.contains("m4a") || m.contains("aac") {
        "m4a"
    } else if m.contains("mpeg") || m.contains("mp3") {
        "mp3"
    } else if m.contains("flac") {
        "flac"
    } else {
        "wav"
    }
}

/// Transcribes an audio file with the chosen (or the first usable) model. `Ok(String::new())` = nothing was said.
async fn transcribe_file(ctx: &UiCtx, path: &std::path::Path, language: Option<String>, ui_language: Option<String>, model_override: Option<String>) -> Result<(String, String), RpcError> {
    let hub = media(ctx)?;
    let settings = load_settings(ctx).await;
    let chosen = model_override.unwrap_or(settings.stt_model);
    // The spoken language (when known) decides which models fit; the page language is only the fallback.
    let cands = candidates(ctx, MediaKind::Transcription, &chosen, language.as_deref().or(ui_language.as_deref())).await?;
    if cands.is_empty() {
        return Err(if chosen.is_empty() {
            RpcError::unavailable("no transcription model is usable: add a Gemini (Google AI Studio) or Groq key in Accounts & models, or start a local whisper server").with_detail_code("NO_STT_MODEL")
        } else {
            RpcError::unavailable(format!("{chosen} cannot be used for transcription right now")).with_detail_code("MODEL_NOT_USABLE")
        });
    }
    let mut last_err = String::new();
    for m in cands {
        let req = MediaRequest { kind: Some(MediaKind::Transcription), models: vec![m.model.clone()], input_path: Some(path.to_string_lossy().into_owned()), language: language.clone(), ..Default::default() };
        match hub.run_once(req).await {
            Ok(assets) => {
                let text = assets.iter().find_map(|a| a.text.clone()).unwrap_or_default().trim().to_string();
                pm_media::oneshot::remove_assets(&assets).await;
                return Ok((text, m.model.to_string()));
            }
            Err(e) => last_err = format!("{}: {}", m.model, failure_reason(&e)),
        }
    }
    Err(RpcError::new("UNAVAILABLE", format!("transcription failed ({last_err})")).with_detail_code("TRANSCRIPTION_FAILED"))
}

fn voice_tmp_path(ext: &str) -> std::path::PathBuf {
    std::env::temp_dir().join("polymind-voice").join(format!("{}.{ext}", new_id()))
}

async fn write_tmp(ext: &str, bytes: &[u8]) -> Result<std::path::PathBuf, RpcError> {
    let path = voice_tmp_path(ext);
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(|e| RpcError::new("INTERNAL", format!("cannot create the temporary folder: {e}")))?;
    }
    tokio::fs::write(&path, bytes).await.map_err(|e| RpcError::new("INTERNAL", format!("cannot write the temporary audio file: {e}")))?;
    Ok(path)
}

fn bad_audio_data() -> RpcError {
    RpcError::invalid("the audio data is not valid base64").with_detail_code("BAD_AUDIO_DATA")
}

async fn transcribe_upload(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let b64 = p_str(p, "audioBase64").ok_or_else(|| RpcError::invalid("`audioBase64` is required"))?;
    if b64.len() > MAX_UPLOAD_BYTES * 4 / 3 + 16 {
        return Err(RpcError::invalid(format!("the recording is too long (limit {} MB)", MAX_UPLOAD_BYTES / 1_000_000)).with_detail_code("RECORDING_TOO_LONG"));
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()).map_err(|_| bad_audio_data())?;
    if bytes.len() < 200 {
        return Ok(json!({ "text": "", "empty": true }));
    }
    if !super::feat_meetings::looks_like_media(&bytes[..64]) {
        return Err(RpcError::invalid("this is not an audio recording").with_detail_code("NOT_AUDIO"));
    }
    let ext = ext_for_mime(p_str(p, "mimeType").unwrap_or(""));
    let settings = load_settings(ctx).await;
    let language = p_str(p, "language").map(str::to_string).filter(|l| l != "auto").or_else(|| settings.language_code());
    let path = write_tmp(ext, &bytes).await?;
    // Silence is "nothing was said", not a failure (and no model is asked: they answer silence with made-up text).
    let quiet = path.clone();
    if tokio::task::spawn_blocking(move || pm_media::silence::wav_is_silent(&quiet)).await.ok().flatten() == Some(true) {
        let _ = tokio::fs::remove_file(&path).await;
        return Ok(json!({ "text": "", "empty": true }));
    }
    let started = Instant::now();
    let ui_language = rank_language(&settings, p);
    let result = transcribe_file(ctx, &path, language, ui_language, p_str(p, "model").map(str::to_string)).await;
    let _ = tokio::fs::remove_file(&path).await;
    let (text, model) = result?;
    Ok(json!({ "text": text, "model": model, "empty": text.is_empty(), "elapsedMs": started.elapsed().as_millis() as u64 }))
}

// ================================================================== dictation sessions (composer microphone)

struct Dictation {
    /// The window that dictates. The text goes back to it alone, so no other one may add audio or close it.
    owner: Option<String>,
    /// The server the window is connected to (`UiCtx::boot_id`).
    server: String,
    /// Only the window that started the session was told this. After a reconnect it shows with it that the session is
    /// its own (`talk.session.resume`); the session id alone is not enough.
    token: String,
    /// It was closed and its text is being made. It stays until the text has reached its window.
    closing: bool,
    audio: Vec<u8>,
    language: Option<String>,
    ui_language: Option<String>,
    created: Instant,
    last_audio: Instant,
}

static SESSIONS: OnceLock<Mutex<HashMap<String, Dictation>>> = OnceLock::new();

fn sessions() -> std::sync::MutexGuard<'static, HashMap<String, Dictation>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Drops expired sessions and those of windows that are closed (`open` lists the connections of `server`) and did not
/// come back in time. When all places together are taken, a closed window's sessions go at once; when the places (of
/// `owner`, or of all windows) are still taken, so do those left without audio. False when there is still no room for
/// `owner`.
fn make_room(s: &mut HashMap<String, Dictation>, server: &str, open: &[String], owner: &Option<String>, now: Instant) -> bool {
    let full = |s: &HashMap<String, Dictation>| s.len() >= DICTATION_MAX_TOTAL || s.values().filter(|d| d.owner == *owner).count() >= DICTATION_MAX_OPEN;
    s.retain(|_, d| now.saturating_duration_since(d.created) < DICTATION_TTL);
    let gone = |d: &Dictation| d.server == server && d.owner.as_ref().is_some_and(|o| !open.contains(o));
    s.retain(|_, d| !gone(d) || now.saturating_duration_since(d.last_audio) < DICTATION_IDLE);
    if s.len() >= DICTATION_MAX_TOTAL {
        s.retain(|_, d| !gone(d));
    }
    if full(s) {
        s.retain(|_, d| now.saturating_duration_since(d.last_audio) < DICTATION_IDLE);
    }
    !full(s)
}

/// Gives session `id` to `owner`, a new connection of the window that started it: `token` proves that. Returns how much
/// audio the session holds (one byte per sample); `None` for an unknown session or a wrong token.
fn take_over(s: &mut HashMap<String, Dictation>, server: &str, id: &str, token: &str, owner: Option<String>, now: Instant) -> Option<usize> {
    let d = s.get_mut(id).filter(|d| d.server == server && crate::conn::ct_eq(&d.token, token) && now.saturating_duration_since(d.created) < DICTATION_TTL)?;
    d.owner = owner;
    d.last_audio = now;
    // Closed before, but its text never arrived: it can be closed again.
    d.closing = false;
    Some(d.audio.len())
}

/// The text of a closed session was sent to `owner`. The session goes, unless that window is no longer connected or
/// came back meanwhile: then it can still be resumed and closed again.
fn delivered(s: &mut HashMap<String, Dictation>, id: &str, owner: &Option<String>, open: &[String]) {
    let connected = owner.as_ref().is_none_or(|o| open.contains(o));
    if connected && s.get(id).is_some_and(|d| d.closing && d.owner == *owner) {
        s.remove(id);
    }
}

fn open_connections(ctx: &UiCtx) -> Vec<String> {
    crate::clients::list(&ctx.boot_id).into_iter().map(|c| c.conn_id).collect()
}

/// `talk.session.resume {sessionId, resumeToken}`: a window that lost its connection goes on with its dictation.
fn session_resume(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = p_str(p, "sessionId").ok_or_else(|| RpcError::invalid("`sessionId` is required"))?;
    let token = p_str(p, "resumeToken").ok_or_else(|| RpcError::invalid("`resumeToken` is required"))?;
    let received = take_over(&mut sessions(), &ctx.boot_id, id, token, crate::translate::request_connection(), Instant::now()).ok_or_else(unknown_dictation)?;
    Ok(json!({ "ok": true, "sessionId": id, "transcriptionSessionId": id, "receivedBytes": received }))
}

fn unknown_dictation() -> RpcError {
    RpcError::invalid("unknown dictation session").with_detail_code("DICTATION_NOT_FOUND")
}

fn session_create(ctx: &UiCtx, p: &Value) -> RpcResult {
    let mode = p_str(p, "mode").unwrap_or("transcription");
    if mode != "transcription" {
        return Err(RpcError::unavailable("only microphone dictation and the speech conversation are available; realtime voice providers are not supported").with_detail_code("REALTIME_NOT_SUPPORTED"));
    }
    let id = new_id();
    // (read before the sessions are locked)
    let open = open_connections(ctx);
    let token = format!("{}{}", new_id(), new_id());
    let mut s = sessions();
    let now = Instant::now();
    let owner = crate::translate::request_connection();
    if !make_room(&mut s, &ctx.boot_id, &open, &owner, now) {
        return Err(RpcError::unavailable("too many open dictation sessions").with_detail_code("TOO_MANY_DICTATIONS"));
    }
    s.insert(id.clone(), Dictation { owner, server: ctx.boot_id.clone(), token: token.clone(), closing: false, audio: Vec::new(), language: p_str(p, "language").map(str::to_string), ui_language: p_str(p, "uiLanguage").map(str::to_string), created: now, last_audio: now });
    Ok(json!({
        "sessionId": id, "mode": "transcription", "transport": "gateway-relay", "brain": "none", "transcriptionSessionId": id,
        "resumeToken": token, "resumeWithinMs": DICTATION_IDLE.as_millis() as u64,
        "audio": { "inputEncoding": "g711_ulaw", "inputSampleRateHz": DICTATION_RATE_HZ, "outputEncoding": "g711_ulaw", "outputSampleRateHz": DICTATION_RATE_HZ },
    }))
}

fn session_append(p: &Value) -> RpcResult {
    let id = p_str(p, "sessionId").ok_or_else(|| RpcError::invalid("`sessionId` is required"))?;
    let b64 = p_str(p, "audioBase64").ok_or_else(|| RpcError::invalid("`audioBase64` is required"))?;
    let chunk = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()).map_err(|_| bad_audio_data())?;
    let mut s = sessions();
    let d = s.get_mut(id).filter(|d| !d.closing && d.owner == crate::translate::request_connection()).ok_or_else(unknown_dictation)?;
    if d.audio.len() + chunk.len() > DICTATION_MAX_BYTES {
        return Err(RpcError::invalid("the recording is too long (limit 10 minutes)").with_detail_code("RECORDING_TOO_LONG"));
    }
    d.audio.extend_from_slice(&chunk);
    d.last_audio = Instant::now();
    Ok(json!({ "ok": true }))
}

fn ulaw_to_linear(b: u8) -> i16 {
    let b = !b;
    let sign = b & 0x80;
    let exp = (b >> 4) & 0x07;
    let man = (b & 0x0f) as i32;
    let s = (((man << 3) + 0x84) << exp) - 0x84;
    (if sign != 0 { -s } else { s }) as i16
}

/// (pcm16 little endian bytes, peak amplitude)
fn decode_ulaw(audio: &[u8]) -> (Vec<u8>, i32) {
    let mut pcm = Vec::with_capacity(audio.len() * 2);
    let mut peak = 0i32;
    for b in audio {
        let s = ulaw_to_linear(*b);
        peak = peak.max((s as i32).abs());
        pcm.extend_from_slice(&s.to_le_bytes());
    }
    (pcm, peak)
}

async fn session_close(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "sessionId").ok_or_else(|| RpcError::invalid("`sessionId` is required"))?.to_string();
    let discard = p_bool(p, "discard").unwrap_or(false);
    let owner = crate::translate::request_connection();
    // What is transcribed: (audio, language, page language). The session itself stays until its text was sent.
    let session = {
        let mut s = sessions();
        match s.get_mut(&id) {
            Some(d) if d.owner != owner => return Err(unknown_dictation()),
            Some(_) if discard => s.remove(&id).map(|d| (d.audio, d.language, d.ui_language)),
            Some(d) if !d.closing => {
                d.closing = true;
                Some((d.audio.clone(), d.language.clone(), d.ui_language.clone()))
            }
            _ => None,
        }
    };
    // dictated text goes to the window that dictated it, not to every open one
    let emit = |payload: Value| ctx.emit(crate::hub::OutFrame::new("talk.event", payload).for_requester());
    let Some((audio, language, ui_language)) = session else {
        return Ok(json!({ "ok": true }));
    };
    if discard {
        emit(json!({ "type": "close", "reason": "discarded", "transcriptionSessionId": id }));
        return Ok(json!({ "ok": true }));
    }
    let sent = || {
        let open = open_connections(ctx);
        delivered(&mut sessions(), &id, &owner, &open);
    };
    let (pcm, peak) = decode_ulaw(&audio);
    // Under a third of a second, or silence: nothing was said (and a speech model would invent words for silence).
    if audio.len() < (DICTATION_RATE_HZ as usize) / 3 || peak < 80 {
        emit(json!({ "type": "close", "reason": "closed", "transcriptionSessionId": id }));
        sent();
        return Ok(json!({ "ok": true }));
    }
    let wav = pm_media::util::pcm_to_wav(&pcm, DICTATION_RATE_HZ);
    let settings = load_settings(ctx).await;
    let language = language.filter(|l| l != "auto").or_else(|| settings.language_code());
    let path = match write_tmp("wav", &wav).await {
        Ok(p) => p,
        Err(e) => {
            ctx.emit(talk_error_frame(&id, &e).for_requester());
            emit(json!({ "type": "close", "reason": "error", "transcriptionSessionId": id }));
            sent();
            return Ok(json!({ "ok": true }));
        }
    };
    let ui_language = rank_language(&settings, &json!({ "uiLanguage": ui_language }));
    let result = transcribe_file(ctx, &path, language, ui_language, None).await;
    let _ = tokio::fs::remove_file(&path).await;
    match result {
        Ok((text, _model)) => {
            if !text.is_empty() {
                emit(json!({ "type": "transcript", "final": true, "text": text, "transcriptionSessionId": id }));
            }
            emit(json!({ "type": "close", "reason": "closed", "transcriptionSessionId": id }));
        }
        Err(e) => {
            ctx.emit(talk_error_frame(&id, &e).for_requester());
            emit(json!({ "type": "close", "reason": "error", "transcriptionSessionId": id }));
        }
    }
    sent();
    Ok(json!({ "ok": true }))
}

/// A dictation `error` event: English, plus a Turkish copy for Turkish windows (S2-174). The code stays the same.
fn talk_error_frame(id: &str, e: &RpcError) -> crate::hub::OutFrame {
    let payload = json!({ "type": "error", "message": e.message, "code": detail_code(e), "transcriptionSessionId": id });
    crate::translate::in_both(crate::hub::OutFrame::new("talk.event", payload), false, |v| {
        if let Some(t) = talk_error_tr(&e.message) {
            v["message"] = json!(t);
        }
    })
}

/// The Turkish text of an error this file words in English (the part after a prefix is kept as is).
pub(super) fn talk_error_tr(msg: &str) -> Option<String> {
    let exact = match msg {
        "voice needs the media service, which is not configured here" => "Ses özelliği medya hizmetine gerek duyar; bu hizmet burada kurulu değil",
        "there is nothing to say once code and formatting are removed" => "Kod ve biçimlendirme çıkarılınca okunacak bir şey kalmıyor",
        "the browser voice is selected: the page speaks with the browser, not the server" => "Tarayıcının sesi seçili: metni sunucu değil, sayfa okur",
        "no speech model is usable: add a key in Accounts & models, start a local speech server, or use the browser voice" => {
            "Kullanılabilir bir ses modeli yok: Hesaplar ve modeller sayfasında bir anahtar ekleyin, yerel bir ses sunucusu başlatın ya da tarayıcının sesini kullanın"
        }
        "the audio data is not valid base64" => "Ses verisi bozuk (base64 olarak okunamadı)",
        "this is not an audio recording" => "Bu bir ses kaydı değil",
        "only microphone dictation and the speech conversation are available; realtime voice providers are not supported" => {
            "Yalnızca mikrofonla yazdırma ve sesli sohbet kullanılabilir; gerçek zamanlı ses sağlayıcıları desteklenmiyor"
        }
        "too many open dictation sessions" => "Çok fazla açık yazdırma oturumu var; birini kapatıp yeniden deneyin",
        "unknown dictation session" => "Bu yazdırma oturumu artık yok; yeniden başlatın",
        "the recording is too long (limit 10 minutes)" => "Kayıt çok uzun (sınır 10 dakika)",
        _ => "",
    };
    if !exact.is_empty() {
        return Some(exact.into());
    }
    if let Some(mb) = msg.strip_prefix("the recording is too long (limit ").and_then(|m| m.strip_suffix(" MB)")) {
        return Some(format!("Kayıt çok uzun (sınır {mb} MB)"));
    }
    if msg.starts_with("no usable speech model speaks ") {
        return Some("Bu dili konuşan kullanılabilir bir ses modeli yok: Hesaplar ve modeller sayfasında bir Google AI Studio (Gemini) anahtarı ekleyin ya da tarayıcının sesini kullanın".into());
    }
    for (kind, tr) in [("transcription", "yazıya dökme"), ("speech", "seslendirme")] {
        if let Some(model) = msg.strip_suffix(&format!(" cannot be used for {kind} right now (add its key in Accounts & models, or pick another model)")) {
            return Some(format!("{model} şu anda {tr} için kullanılamıyor (Hesaplar ve modeller sayfasında anahtarını ekleyin ya da başka bir model seçin)"));
        }
    }
    if let Some(model) = msg.strip_suffix(" cannot be used for speech right now") {
        return Some(format!("{model} şu anda seslendirme için kullanılamıyor"));
    }
    if let Some(rest) = msg.strip_prefix("speech failed ") {
        return Some(format!("Seslendirme başarısız oldu {}", failure_tr(rest)));
    }
    if msg.starts_with("no transcription model is usable") {
        return Some("Kullanılabilir bir yazıya dökme modeli yok: Hesaplar ve modeller sayfasında bir Gemini (Google AI Studio) ya da Groq anahtarı ekleyin veya yerel bir whisper sunucusu başlatın".into());
    }
    if let Some(model) = msg.strip_suffix(" cannot be used for transcription right now") {
        return Some(format!("{model} şu anda yazıya dökme için kullanılamıyor"));
    }
    if let Some(rest) = msg.strip_prefix("transcription failed ") {
        return Some(format!("Yazıya dökme başarısız oldu {}", failure_tr(rest)));
    }
    if let Some(rest) = msg.strip_prefix("cannot create the temporary folder: ") {
        return Some(format!("Geçici klasör oluşturulamadı: {rest}"));
    }
    msg.strip_prefix("cannot write the temporary audio file: ").map(|rest| format!("Geçici ses dosyası yazılamadı: {rest}"))
}

/// The stable code of an error (its detail code, else its protocol code), for the page to translate.
fn detail_code(e: &RpcError) -> String {
    e.details.as_ref().and_then(|d| d.get("code")).and_then(Value::as_str).unwrap_or(&e.code).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // S2-174: a broadcast dictation error follows each window's language
    #[test]
    fn dictation_errors_reach_each_window_in_its_language() {
        let e = RpcError::new("UNAVAILABLE", "transcription failed (groq/whisper: timed out)").with_detail_code("TRANSCRIPTION_FAILED");
        let f = talk_error_frame("s1", &e);
        assert_eq!(f.payload_for(false)["message"], "transcription failed (groq/whisper: timed out)");
        assert_eq!(f.payload_for(true)["message"], "Yazıya dökme başarısız oldu (groq/whisper: timed out)");
        assert_eq!(f.payload_for(true)["code"], "TRANSCRIPTION_FAILED");
        assert_eq!(f.payload_for(true)["transcriptionSessionId"], "s1");
        let none = RpcError::unavailable("no transcription model is usable: add a key").with_detail_code("NO_STT_MODEL");
        assert!(talk_error_frame("s1", &none).payload_for(true)["message"].as_str().unwrap().starts_with("Kullanılabilir"));
        assert_eq!(talk_error_tr("groq/x cannot be used for transcription right now").as_deref(), Some("groq/x şu anda yazıya dökme için kullanılamıyor"));
        assert_eq!(talk_error_tr("cannot write the temporary audio file: disk full").as_deref(), Some("Geçici ses dosyası yazılamadı: disk full"));
        // an unknown text stays English in both
        let other = RpcError::new("INTERNAL", "odd");
        assert_eq!(talk_error_frame("s1", &other).payload_for(true)["message"], "odd");
    }

    #[test]
    fn a_dictation_left_behind_gives_its_place_to_a_new_one() {
        let t0 = Instant::now();
        let me = Some("w1".to_string());
        let open = ["w1".to_string(), "w2".to_string()];
        let make_room = |s: &mut HashMap<String, Dictation>, owner: &Option<String>, now| make_room(s, "s", &open, owner, now);
        let session = || Dictation { owner: Some("w1".into()), server: "s".into(), token: "t".into(), closing: false, audio: vec![], language: None, ui_language: None, created: t0, last_audio: t0 };
        let mut s: HashMap<String, Dictation> = (0..DICTATION_MAX_OPEN).map(|i| (i.to_string(), session())).collect();
        assert!(!make_room(&mut s, &me, t0 + DICTATION_IDLE / 2), "all of them may still be in use");
        assert!(make_room(&mut s, &Some("w2".into()), t0 + DICTATION_IDLE / 2) && s.len() == DICTATION_MAX_OPEN, "another window has its own places");
        let later = t0 + DICTATION_IDLE * 2;
        s.get_mut("3").unwrap().last_audio = later;
        assert!(make_room(&mut s, &me, later));
        assert_eq!(s.keys().collect::<Vec<_>>(), ["3"], "the one that still gets audio stays");
        // with room left, a quiet session is not touched before it expires
        assert!(make_room(&mut s, &me, later + DICTATION_IDLE * 2) && s.len() == 1);
        assert!(make_room(&mut s, &me, t0 + DICTATION_TTL) && s.is_empty());
    }

    #[test]
    fn a_window_that_comes_back_takes_its_dictation_with_its_token_only() {
        let t0 = Instant::now();
        let mine = || Dictation { owner: Some("old".into()), server: "s".into(), token: "right".into(), closing: false, audio: vec![1, 2, 3], language: None, ui_language: None, created: t0, last_audio: t0 };
        let mut s = HashMap::from([("d".to_string(), mine())]);
        let open = ["new".to_string(), "other".to_string()];
        let new = || Some("new".to_string());
        // another window dictates meanwhile: the lost one keeps its place for a while
        assert!(make_room(&mut s, "s", &open, &Some("other".into()), t0 + DICTATION_IDLE / 2) && s.len() == 1);
        for (server, id, token) in [("s", "d", "wrong"), ("s", "d", ""), ("s2", "d", "right"), ("s", "x", "right")] {
            assert_eq!(take_over(&mut s, server, id, token, Some("other".into()), t0), None);
        }
        assert_eq!(s["d"].owner.as_deref(), Some("old"));
        assert_eq!(take_over(&mut s, "s", "d", "right", new(), t0), Some(3));
        assert_eq!(s["d"].owner, new());

        // closed, and the connection broke before the text arrived: it can still be resumed and closed again
        s.get_mut("d").unwrap().closing = true;
        delivered(&mut s, "d", &new(), &["other".into()]);
        assert_eq!(take_over(&mut s, "s", "d", "right", Some("newer".into()), t0), Some(3));
        assert!(!s["d"].closing);
        // the late answer to the lost connection does not end the resumed session
        delivered(&mut s, "d", &new(), &open);
        assert_eq!(s.len(), 1);
        s.get_mut("d").unwrap().closing = true;
        delivered(&mut s, "d", &Some("newer".into()), &["newer".into()]);
        assert!(s.is_empty());

        // too late: the audio of a window that did not come back is dropped
        s.insert("d".into(), mine());
        assert!(make_room(&mut s, "s", &open, &new(), t0 + DICTATION_IDLE) && s.is_empty());
        s.insert("d".into(), mine());
        assert_eq!(take_over(&mut s, "s", "d", "right", new(), t0 + DICTATION_TTL), None);
    }

    #[test]
    fn a_media_job_is_told_by_its_kind_of_failure() {
        for (error, reason) in [
            ("authentication failed: the provider did not accept the key", "its key was not accepted"),
            ("server error (500): x", "the provider has a problem right now"),
            ("timed out after 10 min", "it did not answer in time"),
            ("provider returned no output", "it returned nothing"),
            ("interrupted (the app was closed while this job was running)", "the app was closed while it ran"),
            ("something else", "it failed"),
        ] {
            assert_eq!(job_failure_reason(error), reason);
        }
        assert_eq!(model_failure_tr("groq/x: it failed").as_deref(), Some("groq/x: başarısız oldu"));
        assert_eq!(model_failure_tr("groq/x: some text of a provider"), None);
        for (en, tr) in FAILURE_REASONS {
            assert_eq!(model_failure_tr(&format!("a/b: {en}")), Some(format!("a/b: {tr}")));
        }
    }

    #[test]
    fn dictations_of_closed_windows_give_their_places_back_at_once() {
        let t0 = Instant::now();
        let session = |owner: &str, server: &str| Dictation { owner: Some(owner.into()), server: server.into(), token: "t".into(), closing: false, audio: vec![], language: None, ui_language: None, created: t0, last_audio: t0 };
        let mut s: HashMap<String, Dictation> = (0..DICTATION_MAX_TOTAL).map(|i| (i.to_string(), session(&format!("closed{}", i / 8), "s"))).collect();
        s.insert("mine".into(), session("w1", "s"));
        // the windows of another server in this process are not known here
        s.insert("other".into(), session("closed0", "s2"));
        assert!(make_room(&mut s, "s", &["w1".into(), "w2".into()], &Some("w2".into()), t0));
        let mut left: Vec<_> = s.keys().map(String::as_str).collect();
        left.sort();
        assert_eq!(left, ["mine", "other"]);
    }

    #[test]
    fn a_failure_never_repeats_what_the_provider_answered() {
        let body = || "SECRET-BODY for acct 123".to_string();
        let all = [
            ProviderError::Auth { message: body() },
            ProviderError::RateLimited { retry_after_ms: None, message: body() },
            ProviderError::QuotaExhausted { message: body() },
            ProviderError::ContextTooLong { message: body() },
            ProviderError::BadRequest { message: body() },
            ProviderError::ModelNotFound { message: body() },
            ProviderError::Network { message: body() },
            ProviderError::Server { status: 500, message: body() },
            ProviderError::Unsupported { message: body() },
            ProviderError::Other { message: body() },
        ];
        for e in all {
            let why = failure_reason(&PmError::Provider(e));
            let tr = talk_error_tr(&format!("speech failed (gemini/x: {why})")).unwrap();
            assert!(!why.contains("SECRET") && tr.starts_with("Seslendirme başarısız oldu (gemini/x: ") && !tr.contains(why), "{tr}");
        }
        assert_eq!(failure_reason(&PmError::other("gemini/x did not answer within 90 seconds")), "it did not answer in time");
    }

    #[test]
    fn speech_text_drops_code_and_marks() {
        let t = "# Title\nSome **bold** and `code` text with a [link](http://x.y).\n```rust\nfn main() {}\n```\n- item one\nDone.";
        assert_eq!(clean_for_speech(t), "Title Some bold and code text with a link. item one Done.");
        assert_eq!(clean_for_speech("```\nonly code\n```"), "");
        // signs inside words and numbers are read, only the formatting goes
        assert_eq!(clean_for_speech("Set **max_tokens** to 2*3, about ~5 _seconds_."), "Set max_tokens to 2*3, about ~5 seconds.");
    }

    #[test]
    fn settings_are_clamped() {
        let s = Settings::from_value(&json!({ "language": "TR!", "speed": 9.0, "silenceMs": 5, "mode": "x", "voice": " alloy " }));
        assert_eq!(s.language, "auto");
        assert_eq!(s.speed, 2.0);
        assert_eq!(s.silence_ms, 400);
        assert_eq!(s.mode, "continuous");
        assert_eq!(s.voice, "alloy");
        let s = Settings::from_value(&json!({ "language": "tr", "speed": 1.23 }));
        assert_eq!(s.language, "tr");
        assert_eq!(s.speed, 1.25);
    }

    #[test]
    fn ulaw_decodes_silence_and_extremes() {
        assert_eq!(ulaw_to_linear(0xFF), 0);
        assert_eq!(ulaw_to_linear(0x7F), 0);
        assert_eq!(ulaw_to_linear(0x00), -32124);
        assert_eq!(ulaw_to_linear(0x80), 32124);
        let (pcm, peak) = decode_ulaw(&[0xFF, 0xFF]);
        assert_eq!(pcm.len(), 4);
        assert_eq!(peak, 0);
    }

    fn info(model: &str, kind: MediaKind, free: bool) -> MediaModelInfo {
        // Built from JSON so the test does not depend on optional fields of the struct.
        serde_json::from_value(json!({ "model": model, "kind": kind, "displayName": model, "free": free, "needsKey": false, "local": model.starts_with("local/") })).unwrap()
    }

    fn first(list: &[MediaModelInfo], kind: MediaKind, lang: Option<&str>) -> Option<String> {
        auto_pick(list, kind, lang).map(|(_, m)| m.model.to_string())
    }

    #[test]
    fn turkish_speech_to_text_prefers_local_whisper_then_gemini_then_groq() {
        let all = vec![
            info("openai/whisper-1", MediaKind::Transcription, false),
            info("groq/whisper-large-v3-turbo", MediaKind::Transcription, true),
            info("groq/whisper-large-v3", MediaKind::Transcription, true),
            info("gemini/gemini-transcribe-1", MediaKind::Transcription, true),
            info("local/whisper.cpp", MediaKind::Transcription, true),
        ];
        assert_eq!(first(&all, MediaKind::Transcription, Some("tr")).as_deref(), Some("local/whisper.cpp"));
        assert_eq!(first(&all[..4], MediaKind::Transcription, Some("tr")).as_deref(), Some("gemini/gemini-transcribe-1"));
        assert_eq!(first(&all[..3], MediaKind::Transcription, Some("tr")).as_deref(), Some("groq/whisper-large-v3"));
        assert_eq!(first(&all[..1], MediaKind::Transcription, Some("tr")).as_deref(), Some("openai/whisper-1"));
        // The order of the full list for Turkish.
        let order: Vec<String> = usable_sorted(&all, MediaKind::Transcription, Some("tr")).iter().map(|m| m.model.to_string()).collect();
        assert_eq!(order, ["local/whisper.cpp", "gemini/gemini-transcribe-1", "groq/whisper-large-v3", "groq/whisper-large-v3-turbo", "openai/whisper-1"]);
    }

    #[test]
    fn turkish_speech_never_picks_english_only_models() {
        let english_only = vec![
            info("cloudflare/@cf/deepgram/aura-1", MediaKind::Speech, true),
            info("groq/canopylabs/orpheus-v1-english", MediaKind::Speech, true),
            info("local/kokoro", MediaKind::Speech, true),
        ];
        assert_eq!(first(&english_only, MediaKind::Speech, Some("tr")), None, "no automatic pick, the page falls back to the browser voice");
        assert_eq!(first(&english_only, MediaKind::Speech, Some("en")).as_deref(), Some("local/kokoro"));
        // They stay listed (last), flagged for the page.
        assert_eq!(usable_sorted(&english_only, MediaKind::Speech, Some("tr")).len(), 3);
        assert_eq!(model_json(&english_only[2], Some("tr"))["unfitForLanguage"], true);
        let mut all = english_only;
        all.push(info("gemini/gemini-3.8-flash-tts", MediaKind::Speech, true));
        all.push(info("edge/neural", MediaKind::Speech, true));
        assert_eq!(first(&all, MediaKind::Speech, Some("tr")).as_deref(), Some("gemini/gemini-3.8-flash-tts"));
        let (rank, _) = auto_pick(&all, MediaKind::Speech, Some("tr")).unwrap();
        assert_eq!(rank, 0);
        let j = model_json(&all[3], Some("tr"));
        assert_eq!(j["turkish"], true);
        assert!(j["turkishReason"].as_str().unwrap().contains("Turkish"));
    }

    #[test]
    fn no_language_keeps_the_free_first_order() {
        let all = vec![info("openai/gpt-4o-mini-tts", MediaKind::Speech, false), info("pollinations/tts-1", MediaKind::Speech, true)];
        assert_eq!(first(&all, MediaKind::Speech, None).as_deref(), Some("pollinations/tts-1"));
    }

    #[test]
    fn language_comes_from_settings_then_the_page() {
        let auto = Settings::default();
        assert_eq!(rank_language(&auto, &json!({ "uiLanguage": "tr" })).as_deref(), Some("tr"));
        assert_eq!(rank_language(&auto, &json!({ "uiLanguage": "tr-TR" })).as_deref(), Some("tr"));
        assert_eq!(rank_language(&auto, &json!({})), None);
        let en = Settings::from_value(&json!({ "language": "en" }));
        assert_eq!(rank_language(&en, &json!({ "uiLanguage": "tr" })).as_deref(), Some("en"));
        assert!(looks_turkish("Bugün hava çok güzel, ışık parlıyor"));
        assert!(!looks_turkish("Straße über Köln"));
        assert!(looks_turkish("Bugün çok güzel, değil mi?"));
        assert!(looks_turkish("Evet, bu bir test."));
        assert!(!looks_turkish("Müller and Söhne met in München"));
        assert!(!looks_turkish("This is a test."));
    }

    #[test]
    fn style_is_cleaned() {
        let s = Settings::from_value(&json!({ "speechStyle": " [[cheerful]]\nslow " }));
        assert_eq!(s.style, "cheerfulslow");
    }

    #[test]
    fn long_non_ascii_values_are_cut_by_characters() {
        let s = Settings::from_value(&json!({ "voice": "ş".repeat(300), "sessionKey": "ğ".repeat(500) }));
        assert_eq!(s.voice.chars().count(), 120);
        assert_eq!(s.session_key.chars().count(), 200);
    }

    #[test]
    fn errors_report_their_detail_code_and_model_ids_are_bounded() {
        assert_eq!(detail_code(&RpcError::invalid("x").with_detail_code("NO_STT_MODEL")), "NO_STT_MODEL");
        assert_eq!(detail_code(&RpcError::unavailable("x")), "UNAVAILABLE");
        let s = Settings::from_value(&json!({ "sttModel": format!("x/{}", "ç".repeat(400)), "ttsModel": "ş".repeat(300) }));
        assert_eq!(s.stt_model.chars().count(), 200);
        assert_eq!(s.tts_model.chars().count(), 200);
    }

    #[test]
    fn mime_maps_to_extension() {
        assert_eq!(ext_for_mime("audio/webm;codecs=opus"), "webm");
        assert_eq!(ext_for_mime("audio/mp4"), "m4a");
        assert_eq!(ext_for_mime("audio/ogg"), "ogg");
        assert_eq!(ext_for_mime(""), "wav");
    }
}
