//! OpenAI-style HTTP APIs: OpenAI, Groq, OpenRouter, Together, xAI.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use pm_types::*;
use serde_json::{json, Value};

use crate::util::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flavor {
    OpenAi,
    Groq,
    OpenRouter,
    Together,
    Xai,
}

pub struct OaiProvider {
    flavor: Flavor,
    id: &'static str,
    base: String,
    secrets: Arc<dyn SecretStore>,
}

impl OaiProvider {
    pub fn new(flavor: Flavor, secrets: Arc<dyn SecretStore>) -> Self {
        let (id, base) = match flavor {
            Flavor::OpenAi => ("openai", "https://api.openai.com/v1"),
            Flavor::Groq => ("groq", "https://api.groq.com/openai/v1"),
            Flavor::OpenRouter => ("openrouter", "https://openrouter.ai/api/v1"),
            Flavor::Together => ("together", "https://api.together.ai/v1"),
            Flavor::Xai => ("xai", "https://api.x.ai/v1"),
        };
        Self { flavor, id, base: base.into(), secrets }
    }
    pub fn with_base(mut self, base: &str) -> Self {
        self.base = base.trim_end_matches('/').into();
        self
    }
}

// ---------- pure builders (unit tested) ----------

/// gpt-image sizes: nearest of the three supported ones.
pub fn openai_image_size(size: Option<(u32, u32)>) -> &'static str {
    match size {
        Some((w, h)) if w as f64 / h as f64 > 1.2 => "1536x1024",
        Some((w, h)) if (w as f64 / h as f64) < 0.83 => "1024x1536",
        Some(_) => "1024x1024",
        None => "1024x1024",
    }
}

pub fn openai_image_body(model: &str, prompt: &str, n: u32, size: Option<(u32, u32)>) -> Value {
    let mut b = json!({ "model": model, "prompt": prompt, "n": n, "size": openai_image_size(size) });
    if model.starts_with("dall-e") {
        b["response_format"] = "b64_json".into();
    }
    b
}

pub fn together_image_body(model: &str, prompt: &str, negative: Option<&str>, size: (u32, u32), seed: Option<u64>, n: u32) -> Value {
    // Together requires multiples of 8 (FLUX family: 64..1792).
    let r = |x: u32| ((x / 8) * 8).clamp(64, 1792);
    let mut b = json!({
        "model": model, "prompt": prompt, "width": r(size.0), "height": r(size.1),
        "steps": if model.contains("schnell") { 4 } else { 28 }, "n": n, "response_format": "b64_json"
    });
    if let Some(n) = negative.filter(|n| !n.is_empty()) {
        b["negative_prompt"] = n.into();
    }
    if let Some(s) = seed {
        b["seed"] = s.into();
    }
    b
}

pub fn xai_video_body(model: &str, req: &MediaRequest, frame: Option<String>) -> Value {
    let mut b = json!({ "model": model, "prompt": req.prompt });
    if let Some(d) = req.duration_secs {
        b["duration"] = (d.round().clamp(1.0, 15.0) as u32).into();
    }
    if let Some(uri) = frame {
        b["image"] = json!({ "url": uri });
    }
    b
}

pub fn xai_image_body(model: &str, prompt: &str, n: u32) -> Value {
    json!({ "model": model, "prompt": prompt, "n": n, "response_format": "b64_json" })
}

pub fn openrouter_image_body(model: &str, prompt: &str, n: u32, size: Option<(u32, u32)>, seed: Option<u64>) -> Value {
    let mut b = json!({ "model": model, "prompt": prompt, "n": n, "response_format": "b64_json" });
    if let Some((w, h)) = size {
        b["aspect_ratio"] = aspect_ratio(w, h).into();
    }
    if let Some(s) = seed {
        b["seed"] = s.into();
    }
    b
}

pub fn speech_body(flavor: Flavor, model: &str, text: &str, voice: Option<&str>) -> Value {
    let mut b = json!({ "model": model, "input": text });
    match flavor {
        Flavor::Groq => {
            b["voice"] = voice.filter(|v| !v.is_empty()).unwrap_or("autumn").into();
            b["response_format"] = "wav".into();
        }
        Flavor::OpenAi => {
            b["voice"] = voice.filter(|v| !v.is_empty()).unwrap_or("alloy").into();
            b["response_format"] = "mp3".into();
        }
        Flavor::Together => {
            // Together requires a voice.
            b["voice"] = voice.filter(|v| !v.is_empty()).unwrap_or("af_heart").into();
            b["response_format"] = "mp3".into();
        }
        _ => {
            if let Some(v) = voice.filter(|v| !v.is_empty()) {
                b["voice"] = v.into();
            }
            b["response_format"] = "mp3".into();
        }
    }
    b
}

pub fn openrouter_video_body(model: &str, req: &MediaRequest, frame: Option<String>) -> Value {
    let mut b = json!({ "model": model, "prompt": req.prompt });
    if let Some(d) = req.duration_secs {
        b["duration"] = if model.contains("veo") { snap_secs(d, &[4, 6, 8]) } else { d.round() as u32 }.into();
    }
    if let Some((w, h)) = req.size.as_deref().and_then(parse_size) {
        b["aspect_ratio"] = if model.contains("veo") { if h > w { "9:16" } else { "16:9" } } else { aspect_ratio(w, h) }.into();
    }
    if let Some(s) = req.seed {
        b["seed"] = s.into();
    }
    if let Some(uri) = frame {
        b["frame_images"] = json!([{ "type": "image_url", "image_url": { "url": uri }, "frame_type": "first_frame" }]);
    }
    b
}

/// Snap a requested duration to the nearest allowed value (Veo on OpenRouter only accepts 4/6/8 s).
fn snap_secs(d: f32, allowed: &[u32]) -> u32 {
    allowed.iter().copied().min_by(|a, b| (*a as f32 - d).abs().partial_cmp(&(*b as f32 - d).abs()).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(d.round() as u32)
}

fn terminal_ok(s: &str) -> bool {
    matches!(s, "completed" | "succeeded" | "done")
}

impl OaiProvider {
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    async fn images(&self, key: &str, model: &str, req: &MediaRequest, out_dir: &Path, cancel: &CancellationToken) -> PResult<Vec<MediaAsset>> {
        let h = [bearer(key)];
        let n = count(req);
        let size = req.size.as_deref().and_then(parse_size);
        let (path, body) = match self.flavor {
            Flavor::OpenAi => ("/images/generations", openai_image_body(model, &req.prompt, n, size)),
            Flavor::Together => ("/images/generations", together_image_body(model, &req.prompt, req.negative_prompt.as_deref(), size.unwrap_or((1024, 1024)), req.seed, n)),
            Flavor::Xai => ("/images/generations", xai_image_body(model, &req.prompt, n)),
            Flavor::OpenRouter => ("/images", openrouter_image_body(model, &req.prompt, n, size, req.seed)),
            Flavor::Groq => return Err(ProviderError::unsupported("Groq has no image models")),
        };
        let mut resp = post_json(&self.url(path), &h, &body, cancel).await;
        if self.flavor == Flavor::OpenRouter && matches!(resp, Err(ProviderError::ModelNotFound { .. })) {
            resp = post_json(&self.url("/images/generations"), &h, &body, cancel).await;
        }
        let v = read_json(resp?, cancel).await?;
        assets_from_openai_images(&v, out_dir, &h, cancel).await
    }

    async fn speech(&self, key: &str, model: &str, req: &MediaRequest, out_dir: &Path, cancel: &CancellationToken) -> PResult<Vec<MediaAsset>> {
        let body = speech_body(self.flavor, model, &req.prompt, req.voice.as_deref());
        let r = post_json(&self.url("/audio/speech"), &[bearer(key)], &body, cancel).await?;
        let ext = if self.flavor == Flavor::Groq { "wav" } else { "mp3" };
        let bytes = read_bytes(r, cancel).await?;
        Ok(vec![save_bytes(out_dir, bytes, ext).await?])
    }

    async fn transcribe(&self, key: &str, model: &str, req: &MediaRequest, out_dir: &Path, cancel: &CancellationToken) -> PResult<Vec<MediaAsset>> {
        let (bytes, name) = read_input(req).await?;
        let v = if self.flavor == Flavor::OpenRouter {
            let mut b = json!({ "model": model, "input_audio": { "data": b64_encode(&bytes), "format": audio_ext_from_name(&name) } });
            if let Some(l) = &req.language {
                b["language"] = l.clone().into();
            }
            read_json(post_json(&self.url("/audio/transcriptions"), &[bearer(key)], &b, cancel).await?, cancel).await?
        } else {
            let mut form = reqwest::multipart::Form::new()
                .text("model", model.to_string())
                .text("response_format", "json")
                .part("file", reqwest::multipart::Part::bytes(bytes).file_name(name));
            if let Some(l) = req.language.as_ref().filter(|_| model != "gpt-transcribe") {
                form = form.text("language", l.split(['-', '_']).next().unwrap_or("en").to_string());
            }
            let rb = client().post(self.url("/audio/transcriptions")).header("Authorization", format!("Bearer {key}")).multipart(form);
            read_json(send(rb, cancel).await?, cancel).await?
        };
        let text = v.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
        Ok(vec![save_transcript(out_dir, text).await?])
    }

    async fn video(&self, key: &str, model: &str, req: &MediaRequest, out_dir: &Path, cancel: &CancellationToken) -> PResult<Vec<MediaAsset>> {
        let h = [bearer(key)];
        let frame = match req.input_path {
            Some(_) => {
                let (b, n) = read_input(req).await?;
                Some(input_data_uri(&b, &n))
            }
            None => None,
        };
        let (body, status_path, submit) = match self.flavor {
            Flavor::OpenRouter => (openrouter_video_body(model, req, frame), "/videos", "/videos"),
            Flavor::Xai => (xai_video_body(model, req, frame), "/videos", "/videos/generations"),
            _ => return Err(ProviderError::unsupported("video not supported by this provider (OpenAI Sora was shut down in Sept 2026)")),
        };
        let v = read_json(post_json(&self.url(submit), &h, &body, cancel).await?, cancel).await?;
        let id = v.get("id").or_else(|| v.get("request_id")).and_then(|x| x.as_str()).ok_or_else(|| ProviderError::other("video job has no id"))?.to_string();
        let poll_url = v.get("polling_url").and_then(|x| x.as_str()).map(String::from).unwrap_or_else(|| self.url(&format!("{status_path}/{id}")));
        let mut delay = 4;
        loop {
            sleep_cancel(Duration::from_secs(delay), cancel).await?;
            delay = (delay + 2).min(15);
            let s = read_json(get(&poll_url, &h, cancel).await?, cancel).await?;
            let st = s.get("status").and_then(|x| x.as_str()).unwrap_or("");
            if terminal_ok(st) {
                if self.flavor == Flavor::Xai {
                    let u = s.pointer("/video/url").and_then(|u| u.as_str()).ok_or_else(|| ProviderError::other("xAI video finished without a url"))?;
                    let bytes = download(u, &[], cancel).await?;
                    return Ok(vec![save_bytes(out_dir, bytes, "mp4").await?]);
                }
                let content = match self.flavor {
                    Flavor::OpenRouter => s.pointer("/unsigned_urls/0").and_then(|u| u.as_str()).map(String::from).unwrap_or_else(|| format!("{}/content?index=0", poll_url)),
                    _ => self.url(&format!("/videos/{id}/content")),
                };
                let bytes = download(&content, &h, cancel).await?;
                return Ok(vec![save_bytes(out_dir, bytes, "mp4").await?]);
            }
            if matches!(st, "failed" | "cancelled" | "expired" | "canceled") {
                let msg = first_str(&s, &["/error/message", "/error"]).unwrap_or("video generation failed");
                return Err(ProviderError::other(format!("video job {st}: {msg}")));
            }
        }
    }
}

#[async_trait::async_trait]
impl MediaProvider for OaiProvider {
    fn id(&self) -> &str {
        self.id
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let id = self.id;
        match self.flavor {
            Flavor::OpenAi => vec![
                model_info(id, "gpt-image-2.6-flare", MediaKind::Image, "GPT Image 2.6 Flare", false).sizes(&["1024x1024", "1536x1024", "1024x1536"]).price("paid").done(),
                model_info(id, "gpt-image-2.5-flare", MediaKind::Image, "GPT Image 2.5 Flare", false).sizes(&["1024x1024", "1536x1024", "1024x1536"]).price("paid").done(),
                model_info(id, "gpt-4o-mini-tts", MediaKind::Speech, "GPT-4o mini TTS", false).voices(&["alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer", "verse", "marin", "cedar"]).desc("Scheduled to shut down 2027-01-06").price("paid").done(),
                model_info(id, "tts-1", MediaKind::Speech, "TTS-1", false).voices(&["alloy", "ash", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer"]).desc("Scheduled to shut down 2027-01-06").price("paid").done(),
                model_info(id, "gpt-transcribe", MediaKind::Transcription, "GPT Transcribe", false).price("paid").done(),
                model_info(id, "gpt-4o-mini-transcribe", MediaKind::Transcription, "GPT-4o mini Transcribe", false).desc("Scheduled to shut down 2027-02-26").price("paid").done(),
                model_info(id, "whisper-1", MediaKind::Transcription, "Whisper", false).desc("Scheduled to shut down 2027-02-26").price("paid").done(),
            ],
            Flavor::Groq => vec![
                model_info(id, "whisper-large-v3-turbo", MediaKind::Transcription, "Whisper large v3 turbo", true).price("free tier").done(),
                model_info(id, "whisper-large-v3", MediaKind::Transcription, "Whisper large v3", true).price("free tier").done(),
                model_info(id, "canopylabs/orpheus-v1-english", MediaKind::Speech, "Orpheus v1 English", true).voices(&["autumn", "diana", "hannah", "austin", "daniel", "troy"]).desc("Max ~200 characters per request").price("free tier (limited)").done(),
                model_info(id, "canopylabs/orpheus-arabic-saudi", MediaKind::Speech, "Orpheus Arabic (Saudi)", true).voices(&["abdullah", "fahad", "sultan", "lulwa", "noura", "aisha"]).desc("Max ~200 characters per request").price("free tier (limited)").done(),
            ],
            Flavor::OpenRouter => vec![
                model_info(id, "fish-audio/s3-pro:free", MediaKind::Speech, "Fish Audio S3 Pro (free)", true).price("free model (daily request cap)").done(),
                model_info(id, "fish-audio/s2.1-pro-free:free", MediaKind::Speech, "Fish Audio S2.1 Pro (free)", true).price("free model (daily request cap)").done(),
                model_info(id, "black-forest-labs/flux.2-klein-4b", MediaKind::Image, "FLUX.2 klein 4B", false).price("pay per use (very cheap)").done(),
                model_info(id, "bytedance-seed/seedream-4.5", MediaKind::Image, "Seedream 4.5", false).price("pay per use").done(),
                model_info(id, "mistralai/voxtral-mini-tts-2603", MediaKind::Speech, "Voxtral Mini TTS", false).voices(&["en_paul_neutral", "en_paul_happy"]).price("pay per use").done(),
                model_info(id, "hexgrad/kokoro-82m", MediaKind::Speech, "Kokoro 82M", false).voices(&["af_heart", "af_bella", "af_nicole", "am_adam", "am_michael", "bf_emma"]).price("pay per use (very cheap)").done(),
                model_info(id, "openai/whisper-large-v3-turbo", MediaKind::Transcription, "Whisper large v3 turbo", false).price("pay per use").done(),
                model_info(id, "openai/whisper-large-v3", MediaKind::Transcription, "Whisper large v3", false).price("pay per use").done(),
                model_info(id, "google/veo-3.1", MediaKind::Video, "Veo 3.1", false).sizes(&["1280x720", "720x1280"]).price("pay per use").done(),
                model_info(id, "google/veo-3.1-fast", MediaKind::Video, "Veo 3.1 Fast", false).sizes(&["1280x720", "720x1280"]).price("pay per use").done(),
                model_info(id, "google/veo-3.1-lite", MediaKind::Video, "Veo 3.1 Lite", false).sizes(&["1280x720", "720x1280"]).price("pay per use (cheapest Veo)").done(),
            ],
            Flavor::Together => vec![
                // Together serverless no longer offers image/video models (removed 2025-12 .. 2026-12).
                model_info(id, "hexgrad/Kokoro-82M", MediaKind::Speech, "Kokoro 82M", false).voices(&["af_heart", "af_bella", "am_adam", "bf_emma"]).price("pay per use (cheap)").done(),
                model_info(id, "openai/whisper-large-v3", MediaKind::Transcription, "Whisper large v3", false).price("pay per use (cheap)").done(),
            ],
            Flavor::Xai => vec![
                model_info(id, "grok-imagine-image", MediaKind::Image, "Grok Imagine", false).price("paid").done(),
                model_info(id, "grok-imagine-image-2.0", MediaKind::Image, "Grok Imagine 2.0", false).price("paid").done(),
                model_info(id, "grok-imagine-video-1.5-lite", MediaKind::Video, "Grok Imagine Video 1.5 Lite", false).desc("Up to 15 s; an input image is optional").price("paid (cheapest)").done(),
                model_info(id, "grok-imagine-video-1.5", MediaKind::Video, "Grok Imagine Video 1.5", false).desc("Up to 15 s; an input image is optional").price("paid").done(),
            ],
        }
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, self.id).await?;
        match req.kind {
            Some(MediaKind::Image) => self.images(&key, model, req, out_dir, &cancel).await,
            Some(MediaKind::Speech) => self.speech(&key, model, req, out_dir, &cancel).await,
            Some(MediaKind::Transcription) => self.transcribe(&key, model, req, out_dir, &cancel).await,
            Some(MediaKind::Video) => self.video(&key, model, req, out_dir, &cancel).await,
            _ => Err(ProviderError::unsupported(format!("{} does not support this media kind", self.id))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bodies() {
        assert_eq!(openai_image_size(Some((1920, 1080))), "1536x1024");
        assert_eq!(openai_image_size(Some((512, 900))), "1024x1536");
        assert!(openai_image_body("gpt-image-1", "p", 2, None).get("response_format").is_none());
        assert_eq!(openai_image_body("dall-e-3", "p", 1, None)["response_format"], "b64_json");
        let t = together_image_body("black-forest-labs/FLUX.1-schnell-Free", "p", None, (1023, 500), Some(2), 1);
        assert_eq!(t["width"], 1016);
        assert_eq!(t["steps"], 4);
        assert_eq!(speech_body(Flavor::Groq, "m", "t", None)["voice"], "autumn");
        assert_eq!(speech_body(Flavor::OpenRouter, "m", "t", None).get("voice"), None);
        let r = MediaRequest { prompt: "x".into(), duration_secs: Some(9.0), size: Some("720x1280".into()), ..Default::default() };
        let o = openrouter_video_body("google/veo-3.1", &r, None);
        assert_eq!(o["aspect_ratio"], "9:16");
        assert_eq!(o["duration"], 8);
        assert_eq!(speech_body(Flavor::Together, "m", "t", None)["voice"], "af_heart");
        assert_eq!(xai_video_body("m", &r, Some("data:x".into()))["image"]["url"], "data:x");
    }
    #[tokio::test]
    async fn urls() {
        struct S;
        #[async_trait::async_trait]
        impl SecretStore for S {
            async fn get(&self, _: &str, _: &str) -> Option<String> { None }
            async fn set(&self, _: &str, _: &str, _: &str) -> Result<(), String> { Ok(()) }
            async fn delete(&self, _: &str, _: &str) -> Result<(), String> { Ok(()) }
        }
        let p = OaiProvider::new(Flavor::OpenRouter, Arc::new(S));
        assert_eq!(p.url("/images"), "https://openrouter.ai/api/v1/images");
        assert_eq!(p.id(), "openrouter");
    }
}
