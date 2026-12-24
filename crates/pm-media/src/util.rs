//! Shared helpers: key lookup, HTTP error mapping, file saving, sniffing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use crate::failure;
use pm_types::{CancellationToken, MediaAsset, ProviderError, SecretStore};

pub type PResult<T> = Result<T, ProviderError>;

/// Static info about every provider that may need credentials.
pub struct KeyInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub env: &'static [&'static str],
    pub url: &'static str,
    /// Extra secret labels (besides "default") that must also exist.
    pub extra_labels: &'static [(&'static str, &'static str)],
}

pub const KEY_TABLE: &[KeyInfo] = &[
    KeyInfo { id: "gemini", name: "Google Gemini", env: &["GEMINI_API_KEY", "GOOGLE_API_KEY"], url: "https://aistudio.google.com/apikey", extra_labels: &[] },
    KeyInfo { id: "openai", name: "OpenAI", env: &["OPENAI_API_KEY"], url: "https://platform.openai.com/api-keys", extra_labels: &[] },
    KeyInfo { id: "openrouter", name: "OpenRouter", env: &["OPENROUTER_API_KEY"], url: "https://openrouter.ai/keys", extra_labels: &[] },
    KeyInfo { id: "huggingface", name: "Hugging Face", env: &["HF_TOKEN", "HUGGINGFACE_API_KEY", "HUGGING_FACE_HUB_TOKEN"], url: "https://huggingface.co/settings/tokens", extra_labels: &[] },
    KeyInfo { id: "cloudflare", name: "Cloudflare Workers AI", env: &["CLOUDFLARE_API_TOKEN"], url: "https://dash.cloudflare.com/profile/api-tokens", extra_labels: &[("account_id", "CLOUDFLARE_ACCOUNT_ID")] },
    KeyInfo { id: "together", name: "Together AI", env: &["TOGETHER_API_KEY"], url: "https://api.together.ai/settings/api-keys", extra_labels: &[] },
    KeyInfo { id: "groq", name: "Groq", env: &["GROQ_API_KEY"], url: "https://console.groq.com/keys", extra_labels: &[] },
    KeyInfo { id: "xai", name: "xAI", env: &["XAI_API_KEY"], url: "https://console.x.ai", extra_labels: &[] },
    KeyInfo { id: "fal", name: "fal.ai", env: &["FAL_KEY"], url: "https://fal.ai/dashboard/keys", extra_labels: &[] },
    KeyInfo { id: "replicate", name: "Replicate", env: &["REPLICATE_API_TOKEN"], url: "https://replicate.com/account/api-tokens", extra_labels: &[] },
    KeyInfo { id: "elevenlabs", name: "ElevenLabs", env: &["ELEVENLABS_API_KEY", "XI_API_KEY"], url: "https://elevenlabs.io/app/settings/api-keys", extra_labels: &[] },
    KeyInfo { id: "runway", name: "Runway", env: &["RUNWAYML_API_SECRET", "RUNWAY_API_KEY"], url: "https://dev.runwayml.com", extra_labels: &[] },
];

pub fn key_info(id: &str) -> Option<&'static KeyInfo> {
    KEY_TABLE.iter().find(|k| k.id == id)
}

/// Pollinations has keyless models too, so it is not in `KEY_TABLE` (that would mark all its models as needing a key).
/// Its keyed speech and transcription models still need this one.
static POLLINATIONS_KEY: KeyInfo = KeyInfo { id: "pollinations", name: "Pollinations", env: &["POLLINATIONS_API_KEY"], url: "https://enter.pollinations.ai", extra_labels: &[] };

/// The key to add for a provider's locked models, for the "no model ready" note: `key_info`, plus Pollinations.
pub fn setup_info(id: &str) -> Option<&'static KeyInfo> {
    key_info(id).or_else(|| (id == POLLINATIONS_KEY.id).then_some(&POLLINATIONS_KEY))
}

fn env_first(names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.trim().is_empty()))
}

/// Where the Accounts page (pm-router) lists the key labels of a provider: `router/keys/<provider>` holds a JSON
/// array of `pm_types::KeyInfo`. The same constant as the router's, so the two cannot drift apart.
pub use pm_router::KEYS_PREFIX as ACCOUNT_KEYS_PREFIX;

/// A `SecretStore` view that also finds keys added on the Accounts page.
///
/// Media providers ask for the label `"default"`. The Accounts page saves keys as `key-1`, `key-2` or a label the
/// user picked, so a plain lookup never saw them. When `"default"` is empty, this view tries the provider's enabled
/// Accounts keys in priority order. Other labels (for example Cloudflare's `account_id`) are looked up as they are.
pub struct AccountSecrets {
    inner: Arc<dyn SecretStore>,
    store: Arc<dyn pm_types::Store>,
}

impl AccountSecrets {
    pub fn new(inner: Arc<dyn SecretStore>, store: Arc<dyn pm_types::Store>) -> Self {
        Self { inner, store }
    }

    /// Enabled Accounts key labels of a provider, lowest priority value first.
    async fn account_labels(&self, provider_id: &str) -> Vec<String> {
        let Ok(Some(v)) = self.store.kv_get(&format!("{ACCOUNT_KEYS_PREFIX}{provider_id}")).await else { return vec![] };
        let Ok(mut keys) = serde_json::from_value::<Vec<pm_types::KeyInfo>>(v) else { return vec![] };
        keys.retain(|k| k.enabled);
        keys.sort_by_key(|k| k.priority);
        keys.into_iter().map(|k| k.label).collect()
    }
}

#[async_trait::async_trait]
impl SecretStore for AccountSecrets {
    async fn get(&self, provider_id: &str, label: &str) -> Option<String> {
        if let Some(v) = self.inner.get(provider_id, label).await.filter(|v| !v.trim().is_empty()) {
            return Some(v);
        }
        if label != "default" {
            return None;
        }
        for l in self.account_labels(provider_id).await {
            if l == "default" {
                continue;
            }
            if let Some(v) = self.inner.get(provider_id, &l).await.filter(|v| !v.trim().is_empty()) {
                return Some(v);
            }
        }
        None
    }
    async fn set(&self, provider_id: &str, label: &str, secret: &str) -> Result<(), String> {
        self.inner.set(provider_id, label, secret).await
    }
    async fn delete(&self, provider_id: &str, label: &str) -> Result<(), String> {
        self.inner.delete(provider_id, label).await
    }
}

/// Secret (label "default", or a key added on the Accounts page when the store is an `AccountSecrets`) or
/// environment variable.
pub async fn api_key(secrets: &Arc<dyn SecretStore>, id: &str) -> Option<String> {
    if let Some(v) = secrets.get(id, "default").await.filter(|v| !v.trim().is_empty()) {
        return Some(v.trim().to_string());
    }
    key_info(id).and_then(|k| env_first(k.env))
}

pub async fn extra_secret(secrets: &Arc<dyn SecretStore>, id: &str, label: &str) -> Option<String> {
    if let Some(v) = secrets.get(id, label).await.filter(|v| !v.trim().is_empty()) {
        return Some(v.trim().to_string());
    }
    key_info(id)
        .and_then(|k| k.extra_labels.iter().find(|(l, _)| *l == label))
        .and_then(|(_, env)| env_first(&[env]))
}

/// All credentials present?
pub async fn has_credentials(secrets: &Arc<dyn SecretStore>, id: &str) -> bool {
    let Some(k) = key_info(id) else { return true };
    if api_key(secrets, id).await.is_none() {
        return false;
    }
    for (label, _) in k.extra_labels {
        if extra_secret(secrets, id, label).await.is_none() {
            return false;
        }
    }
    true
}

pub fn missing_key_error(id: &str) -> ProviderError {
    match key_info(id) {
        Some(k) => ProviderError::Auth { message: format!("needs API key for {} - get one at {}", k.name, k.url) },
        None => ProviderError::Auth { message: format!("needs API key for {id}") },
    }
}

pub async fn require_key(secrets: &Arc<dyn SecretStore>, id: &str) -> PResult<String> {
    api_key(secrets, id).await.ok_or_else(|| missing_key_error(id))
}

pub fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .user_agent("polymind-media/0.1")
            .build()
            .expect("http client")
    })
}

/// Pull a readable message out of an error response body.
pub fn error_message(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        let cands = [
            v.pointer("/error/message"),
            v.pointer("/error"),
            v.pointer("/message"),
            v.pointer("/detail"),
            v.pointer("/errors/0/message"),
            v.pointer("/errors/0"),
        ];
        for c in cands.into_iter().flatten() {
            if let Some(s) = c.as_str() {
                return s.chars().take(400).collect();
            }
        }
    }
    body.chars().take(400).collect()
}

/// The kind of failure a status stands for. The body is only looked at, its text goes nowhere (see [`failure`]).
pub fn map_status(status: u16, retry_after_ms: Option<u64>, body: &str) -> ProviderError {
    let is = |words: &str| words.to_string();
    match status {
        401 | 403 => ProviderError::Auth { message: is(failure::AUTH) },
        402 if error_message(body).starts_with("Free limit") => ProviderError::RateLimited { retry_after_ms, message: is(failure::RATE) },
        402 => ProviderError::QuotaExhausted { message: is(failure::QUOTA) },
        429 => ProviderError::RateLimited { retry_after_ms, message: is(failure::RATE) },
        // 414: a prompt too long for a GET url (Pollinations puts the prompt in the path).
        400 | 413 | 414 | 415 | 422 => ProviderError::BadRequest { message: is(failure::REFUSED) },
        // 408: the server gave up waiting for our request; worth another try like a network error.
        408 => ProviderError::Network { message: is("request timed out") },
        404 => ProviderError::ModelNotFound { message: is(failure::NO_MODEL) },
        500..=599 => ProviderError::Server { status, message: is(failure::SERVER) },
        _ => ProviderError::Other { message: format!("HTTP {status}") },
    }
}

pub async fn check(resp: reqwest::Response) -> PResult<reqwest::Response> {
    if resp.status().is_success() {
        return Ok(resp);
    }
    let status = resp.status().as_u16();
    let retry = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|s| (s * 1000.0) as u64);
    let body = resp.text().await.unwrap_or_default();
    Err(map_status(status, retry, &body))
}

fn net_err(e: reqwest::Error) -> ProviderError {
    if e.is_timeout() {
        ProviderError::Network { message: "request timed out".into() }
    } else {
        ProviderError::Network { message: e.without_url().to_string() }
    }
}

/// Send a request honouring cancellation, mapping non-2xx to `ProviderError`.
pub async fn send(rb: reqwest::RequestBuilder, cancel: &CancellationToken) -> PResult<reqwest::Response> {
    let fut = rb.send();
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
        r = fut => r.map_err(net_err)?,
    };
    check(resp).await
}

pub async fn read_bytes(resp: reqwest::Response, cancel: &CancellationToken) -> PResult<Vec<u8>> {
    tokio::select! {
        _ = cancel.cancelled() => Err(ProviderError::Cancelled),
        r = resp.bytes() => r.map(|b| b.to_vec()).map_err(net_err),
    }
}

pub async fn read_json(resp: reqwest::Response, cancel: &CancellationToken) -> PResult<serde_json::Value> {
    let b = read_bytes(resp, cancel).await?;
    serde_json::from_slice(&b).map_err(|e| ProviderError::other(format!("invalid JSON response: {e}")))
}

pub async fn post_json(
    url: &str,
    headers: &[(&str, String)],
    body: &serde_json::Value,
    cancel: &CancellationToken,
) -> PResult<reqwest::Response> {
    let mut rb = client().post(url).json(body);
    for (k, v) in headers {
        rb = rb.header(*k, v);
    }
    send(rb, cancel).await
}

pub async fn get(url: &str, headers: &[(&str, String)], cancel: &CancellationToken) -> PResult<reqwest::Response> {
    let mut rb = client().get(url);
    for (k, v) in headers {
        rb = rb.header(*k, v);
    }
    send(rb, cancel).await
}

pub async fn download(url: &str, headers: &[(&str, String)], cancel: &CancellationToken) -> PResult<Vec<u8>> {
    read_bytes(get(url, headers, cancel).await?, cancel).await
}

pub fn bearer(key: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {key}"))
}

pub async fn sleep_cancel(d: Duration, cancel: &CancellationToken) -> PResult<()> {
    tokio::select! {
        _ = cancel.cancelled() => Err(ProviderError::Cancelled),
        _ = tokio::time::sleep(d) => Ok(()),
    }
}

pub fn b64_decode(s: &str) -> PResult<Vec<u8>> {
    let s = s.trim();
    let s = s.split_once(";base64,").map(|(_, r)| r).unwrap_or(s);
    // Some APIs wrap long base64 payloads in lines; the decoder rejects whitespace.
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&clean)
        .map_err(|e| ProviderError::other(format!("invalid base64 data: {e}")))
}

pub fn b64_encode(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// Parse "1024x768" (also "1024*768").
pub fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once(['x', 'X', '*'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

pub fn size_or(req: &pm_types::MediaRequest, default: (u32, u32)) -> (u32, u32) {
    req.size.as_deref().and_then(parse_size).unwrap_or(default)
}

/// Nearest of the common aspect ratios for a WxH size.
pub fn aspect_ratio(w: u32, h: u32) -> &'static str {
    let r = w as f64 / h as f64;
    const T: &[(&str, f64)] = &[
        ("1:1", 1.0), ("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0), ("4:3", 4.0 / 3.0),
        ("3:4", 3.0 / 4.0), ("3:2", 1.5), ("2:3", 2.0 / 3.0), ("21:9", 21.0 / 9.0),
    ];
    T.iter()
        .min_by(|a, b| (a.1 - r).abs().partial_cmp(&(b.1 - r).abs()).unwrap_or(std::cmp::Ordering::Equal))
        .map(|t| t.0)
        .unwrap_or("1:1")
}

/// Returns (extension, mime) detected from magic bytes.
pub fn sniff(b: &[u8]) -> Option<(&'static str, &'static str)> {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(("png", "image/png"))
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpg", "image/jpeg"))
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else if b.starts_with(b"GIF8") {
        Some(("gif", "image/gif"))
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE" {
        Some(("wav", "audio/wav"))
    } else if b.starts_with(b"ID3") || (b.len() > 2 && b[0] == 0xFF && (b[1] & 0xE0) == 0xE0) {
        Some(("mp3", "audio/mpeg"))
    } else if b.starts_with(b"OggS") {
        Some(("ogg", "audio/ogg"))
    } else if b.starts_with(b"fLaC") {
        Some(("flac", "audio/flac"))
    } else if b.len() > 12 && &b[4..8] == b"ftyp" {
        Some(("mp4", "video/mp4"))
    } else if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some(("webm", "video/webm"))
    } else {
        None
    }
}

pub fn mime_for_ext(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

pub fn image_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() > 24 && b.starts_with(&[0x89, b'P', b'N', b'G']) {
        let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
        return Some((w, h));
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = b[i + 1];
            // Fill bytes (FF FF ...) and markers without a length field (TEM, RSTn, SOI).
            if m == 0xFF {
                i += 1;
                continue;
            }
            if m == 0x01 || (0xD0..=0xD8).contains(&m) {
                i += 2;
                continue;
            }
            if (0xC0..=0xCF).contains(&m) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
                let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
                return Some((w, h));
            }
            let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            i += 2 + len.max(2);
        }
    }
    None
}

/// Wrap raw 16-bit mono PCM into a WAV container.
pub fn pcm_to_wav(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(pcm.len() + 44);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&sample_rate.to_le_bytes());
    v.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    v.extend_from_slice(pcm);
    v
}

/// Duration of a plain PCM WAV (best effort).
pub fn wav_duration(b: &[u8]) -> Option<f32> {
    if b.len() < 44 || &b[0..4] != b"RIFF" {
        return None;
    }
    let byte_rate = u32::from_le_bytes(b[28..32].try_into().ok()?);
    (byte_rate > 0).then(|| (b.len() - 44) as f32 / byte_rate as f32)
}

/// Write bytes to `out_dir` under a temporary unique name (the hub renames it
/// to `<job_id>-<n>.<ext>`). The extension is sniffed, falling back to `ext_hint`.
pub async fn save_bytes(out_dir: &Path, bytes: Vec<u8>, ext_hint: &str) -> PResult<MediaAsset> {
    if bytes.is_empty() {
        return Err(ProviderError::other("provider returned an empty file"));
    }
    let (ext, mime) = match sniff(&bytes) {
        Some((e, m)) => (e.to_string(), m.to_string()),
        None => (ext_hint.to_string(), mime_for_ext(ext_hint).to_string()),
    };
    let (width, height) = image_dimensions(&bytes).map(|(w, h)| (Some(w), Some(h))).unwrap_or((None, None));
    let duration_secs = if ext == "wav" { wav_duration(&bytes) } else { None };
    let path: PathBuf = out_dir.join(format!(".pmtmp-{}.{}", pm_types::new_id(), ext));
    tokio::fs::create_dir_all(out_dir).await.map_err(|e| ProviderError::other(format!("cannot create output dir: {e}")))?;
    tokio::fs::write(&path, &bytes).await.map_err(|e| ProviderError::other(format!("cannot write file: {e}")))?;
    Ok(MediaAsset { path: path.to_string_lossy().into_owned(), mime, width, height, duration_secs, text: None })
}

pub fn text_asset(text: String) -> MediaAsset {
    MediaAsset { path: String::new(), mime: "text/plain".into(), width: None, height: None, duration_secs: None, text: Some(text) }
}

/// Save a transcript as a `.txt` file and attach the text. An empty transcript (no speech in the audio) is a
/// text-only asset with empty text, not an error: callers treat empty text as "nothing was said".
pub async fn save_transcript(out_dir: &Path, text: String) -> PResult<MediaAsset> {
    if text.trim().is_empty() {
        return Ok(text_asset(String::new()));
    }
    let mut a = save_bytes(out_dir, text.clone().into_bytes(), "txt").await?;
    a.mime = "text/plain".into();
    a.text = Some(text);
    Ok(a)
}

/// Largest input file read into memory (audio to transcribe, first frame for video).
pub const MAX_INPUT_BYTES: u64 = 1024 * 1024 * 1024;

/// The request's input file path; a blank path means "no input file".
pub fn input_path(req: &pm_types::MediaRequest) -> Option<&str> {
    req.input_path.as_deref().map(str::trim).filter(|p| !p.is_empty())
}

/// Language hint for a provider: the two letter base code (`tr-TR` -> `tr`), or `None` when unset, blank or `auto`
/// (most APIs reject `auto`; leaving the field out lets them detect the language).
pub fn lang_hint(req: &pm_types::MediaRequest) -> Option<String> {
    req.language.as_deref().map(crate::lang::base_code).filter(|l| !l.is_empty() && l != "auto")
}

/// Read the request's input file (audio / image) from disk.
pub async fn read_input(req: &pm_types::MediaRequest) -> PResult<(Vec<u8>, String)> {
    let p = input_path(req).ok_or_else(|| ProviderError::bad_request("an input file is required"))?;
    let meta = tokio::fs::metadata(p).await.map_err(|e| ProviderError::bad_request(format!("cannot read input file '{p}': {e}")))?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err(ProviderError::bad_request(format!("input file is too large ({} MB, at most {} MB)", meta.len() / (1024 * 1024), MAX_INPUT_BYTES / (1024 * 1024))));
    }
    let bytes = tokio::fs::read(p).await.map_err(|e| ProviderError::bad_request(format!("cannot read input file '{p}': {e}")))?;
    let name = Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "input".into());
    Ok((bytes, name))
}

pub fn input_data_uri(bytes: &[u8], name: &str) -> String {
    let ext = name.rsplit('.').next().unwrap_or("png").to_lowercase();
    let mime = sniff(bytes).map(|s| s.1).unwrap_or_else(|| mime_for_ext(&ext));
    format!("data:{};base64,{}", mime, b64_encode(bytes))
}

/// Lower-case extension of a file name, `wav` when it has none (`recording` is not an extension).
pub fn audio_ext_from_name(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 5)
        .unwrap_or_else(|| "wav".into())
}

pub fn count(req: &pm_types::MediaRequest) -> u32 {
    req.count.unwrap_or(1).clamp(1, 8)
}

/// Pick the first string field found at the given JSON pointers.
pub fn first_str<'a>(v: &'a serde_json::Value, pointers: &[&str]) -> Option<&'a str> {
    pointers.iter().find_map(|p| v.pointer(p).and_then(|x| x.as_str()))
}

/// Assets from an `images/generations`-style response (`data[].b64_json|url`).
pub async fn assets_from_openai_images(
    v: &serde_json::Value,
    out_dir: &Path,
    auth: &[(&str, String)],
    cancel: &CancellationToken,
) -> PResult<Vec<MediaAsset>> {
    let items = v.get("data").and_then(|d| d.as_array()).ok_or_else(|| ProviderError::other("response has no image data"))?;
    let mut out = Vec::new();
    for it in items {
        let bytes = if let Some(b) = it.get("b64_json").and_then(|x| x.as_str()) {
            b64_decode(b)?
        } else if let Some(u) = it.get("url").and_then(|x| x.as_str()) {
            let host = u.strip_prefix("https://").and_then(|r| r.split(['/', '?']).next()).unwrap_or("");
            let h: Vec<(&str, String)> = if host == "openrouter.ai" || host.ends_with(".openrouter.ai") { auth.to_vec() } else { vec![] };
            download(u, &h, cancel).await?
        } else {
            continue;
        };
        out.push(save_bytes(out_dir, bytes, "png").await?);
    }
    if out.is_empty() {
        return Err(ProviderError::other("provider returned no images"));
    }
    Ok(out)
}

/// Builder for `MediaModelInfo`.
pub struct MI(pub pm_types::MediaModelInfo);

pub fn model_info(provider: &str, model: &str, kind: pm_types::MediaKind, name: &str, free: bool) -> MI {
    MI(pm_types::MediaModelInfo {
        model: pm_types::ModelRef::new(provider, model),
        kind,
        display_name: name.to_string(),
        description: None,
        free,
        needs_key: false,
        local: false,
        voices: vec![],
        sizes: vec![],
        price_hint: None,
    })
}

impl MI {
    pub fn desc(mut self, d: &str) -> Self {
        self.0.description = Some(d.into());
        self
    }
    pub fn sizes(mut self, s: &[&str]) -> Self {
        self.0.sizes = s.iter().map(|x| x.to_string()).collect();
        self
    }
    pub fn voices(mut self, s: &[&str]) -> Self {
        self.0.voices = s.iter().map(|x| x.to_string()).collect();
        self
    }
    pub fn local(mut self) -> Self {
        self.0.local = true;
        self
    }
    pub fn done(self) -> pm_types::MediaModelInfo {
        self.0
    }
}

/// UTC civil time from unix milliseconds: (year, month, day, hour, min, sec, weekday 0=Sun).
pub fn civil(ms: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    let wd = (days + 4).rem_euclid(7) as u32;
    (y, m, d, (rem / 3600) as u32, ((rem % 3600) / 60) as u32, (rem % 60) as u32, wd)
}

pub fn date_dir_name(ms: i64) -> String {
    let (y, m, d, ..) = civil(ms);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Day folder name in this computer's time zone: a picture made at 01:30 in Istanbul (UTC+3) goes into that day's
/// folder, not the previous day's. Falls back to the UTC date.
pub fn local_date_dir_name(ms: i64) -> String {
    use chrono::TimeZone as _;
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(t) => t.format("%Y-%m-%d").to_string(),
        None => date_dir_name(ms),
    }
}

/// Is this a scratch entry (`.pmtmp-*` file, or a job's scratch folder)?
pub fn is_scratch_name(name: &str) -> bool {
    name.starts_with(".pmtmp-")
}

/// Removes scratch entries older than `max_age` from `dir` and its direct subfolders (the day folders and `voice`).
/// A job ends within its time limit (20 minutes at most), so an old entry belongs to no running job: it is left over
/// from a failed attempt or from an app that was closed mid-job. Returns how many entries were removed.
pub fn remove_stale_scratch(dir: &Path, max_age: Duration) -> usize {
    fn sweep(dir: &Path, max_age: Duration, depth: u8, removed: &mut usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if !is_scratch_name(&name) {
                if ft.is_dir() && depth == 0 {
                    sweep(&e.path(), max_age, 1, removed);
                }
                continue;
            }
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|age| age > max_age).unwrap_or(false);
            if !old {
                continue;
            }
            let ok = if ft.is_dir() { std::fs::remove_dir_all(e.path()).is_ok() } else { std::fs::remove_file(e.path()).is_ok() };
            if ok {
                *removed += 1;
            }
        }
    }
    let mut removed = 0;
    sweep(dir, max_age, 0, &mut removed);
    removed
}
