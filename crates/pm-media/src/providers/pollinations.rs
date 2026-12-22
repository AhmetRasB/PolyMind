//! Pollinations (https://pollinations.ai).
//!
//! Since 2026 `gen.pollinations.ai` needs a (free) key for every generation; get one at
//! https://enter.pollinations.ai (secret id "pollinations", label "default").
//! The only keyless path is the legacy host `image.pollinations.ai` (model `sana`, limited to
//! 1 image / 45 s per network); it is exposed as model `sana`.

use std::path::Path;
use std::sync::Arc;

use pm_types::*;

use crate::util::*;

pub const BASE: &str = "https://gen.pollinations.ai";
/// Legacy keyless image host (model `sana` only, 1 image per 45 s per network).
pub const LEGACY_IMAGE_BASE: &str = "https://image.pollinations.ai";
pub const KEYLESS_MODEL: &str = "sana";

pub struct Pollinations {
    secrets: Arc<dyn SecretStore>,
}

impl Pollinations {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

/// GET URL for an image generation.
pub fn image_url(prompt: &str, model: &str, w: u32, h: u32, seed: Option<u64>, negative: Option<&str>) -> String {
    let mut u = format!(
        "{BASE}/image/{}?width={w}&height={h}&model={}&nologo=true",
        urlencoding::encode(prompt),
        urlencoding::encode(model)
    );
    if let Some(s) = seed {
        u.push_str(&format!("&seed={s}"));
    }
    if let Some(n) = negative.filter(|n| !n.is_empty()) {
        u.push_str(&format!("&negative_prompt={}", urlencoding::encode(n)));
    }
    u
}

/// GET URL for the legacy keyless image endpoint.
pub fn legacy_image_url(prompt: &str, w: u32, h: u32, seed: Option<u64>) -> String {
    let mut u = format!("{LEGACY_IMAGE_BASE}/prompt/{}?model={KEYLESS_MODEL}&width={w}&height={h}&nologo=true", urlencoding::encode(prompt));
    if let Some(s) = seed {
        u.push_str(&format!("&seed={s}"));
    }
    u
}

pub fn speech_url(text: &str, model: &str, voice: Option<&str>) -> String {
    let mut u = format!("{BASE}/audio/{}?model={}", urlencoding::encode(text), urlencoding::encode(model));
    if let Some(v) = voice.filter(|v| !v.is_empty()) {
        u.push_str(&format!("&voice={}", urlencoding::encode(v)));
    }
    u
}

#[async_trait::async_trait]
impl MediaProvider for Pollinations {
    fn id(&self) -> &str {
        "pollinations"
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let sq = &["512x512", "768x768", "1024x1024", "1280x720", "720x1280", "1536x1024"];
        let voices = &["alloy", "echo", "fable", "onyx", "nova", "shimmer"];
        let has_key = api_key_opt(&self.secrets).await.is_some();
        let free_key = "free key from enter.pollinations.ai";
        let mut v = vec![
            model_info("pollinations", KEYLESS_MODEL, MediaKind::Image, "Sana (no key)", true)
                .desc("Keyless: 1 image every 45 s per network, 1024px max")
                .sizes(&["512x512", "768x768", "1024x1024"])
                .price("free, no key (rate limited)")
                .done(),
            model_info("pollinations", "flux", MediaKind::Image, "FLUX.1 schnell", true).desc("Fast open FLUX model").sizes(sq).price(free_key).done(),
            model_info("pollinations", "z-image-turbo", MediaKind::Image, "Z-Image Turbo", true).desc("Sharp, fast image model (Alibaba)").sizes(sq).price(free_key).done(),
            model_info("pollinations", "flux-klein", MediaKind::Image, "FLUX.2 klein 4B", true).sizes(sq).price(free_key).done(),
            model_info("pollinations", "openmoss/moss-image", MediaKind::Image, "MOSS Image", true).sizes(sq).price(free_key).done(),
            model_info("pollinations", "kontext", MediaKind::Image, "FLUX.1 Kontext pro", true).sizes(sq).price(free_key).done(),
            model_info("pollinations", "black-forest-labs/flux.2-flex", MediaKind::Image, "FLUX.2 flex", true).sizes(sq).price(free_key).done(),
            model_info("pollinations", "microsoft/mai-image-2.7-flash", MediaKind::Image, "MAI-Image 2.7 flash", true).sizes(sq).price(free_key).done(),
            model_info("pollinations", "tts-1", MediaKind::Speech, "OpenAI TTS-1 (via Pollinations)", true).voices(voices).price(free_key).done(),
            model_info("pollinations", "tts-1-hd", MediaKind::Speech, "OpenAI TTS-1 HD (via Pollinations)", true).voices(voices).price(free_key).done(),
            model_info("pollinations", "microsoft/mai-voice-2.1", MediaKind::Speech, "MAI-Voice 2.1 (via Pollinations)", true).voices(&["en-US-Harper", "en-US-Grant", "de-DE-Harper", "de-DE-Grant"]).price(free_key).done(),
            model_info("pollinations", "whisper-1", MediaKind::Transcription, "Whisper large v3 (via Pollinations)", true).price(free_key).done(),
            model_info("pollinations", "microsoft/mai-transcribe-2.5", MediaKind::Transcription, "MAI-Transcribe 2.5 (via Pollinations)", true).price(free_key).done(),
        ];
        for m in &mut v {
            if m.model.model != KEYLESS_MODEL {
                m.needs_key = !has_key;
            }
        }
        v
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        // Optional key.
        let mut headers: Vec<(&str, String)> = vec![];
        if let Some(k) = api_key_opt(&self.secrets).await {
            headers.push(bearer(&k));
        }
        match req.kind {
            Some(MediaKind::Image) if model == KEYLESS_MODEL => {
                let (w, h) = size_or(req, (1024, 1024));
                let (w, h) = (w.min(1024), h.min(1024));
                let mut out = vec![];
                // Without a seed the service answers every identical prompt with the same (cached) image.
                let base_seed = req.seed.unwrap_or_else(|| now_ms() as u64 % 1_000_000);
                for i in 0..count(req) {
                    let seed = Some(base_seed.wrapping_add(i as u64));
                    let url = legacy_image_url(&req.prompt, w, h, seed);
                    // The anonymous tier allows one image per 45 s per network: wait and retry.
                    let mut tries = 0;
                    let bytes = loop {
                        match download(&url, &[], &cancel).await {
                            Err(ProviderError::RateLimited { retry_after_ms, .. }) if tries < 2 => {
                                tries += 1;
                                let ms = retry_after_ms.unwrap_or(45_000).clamp(1_000, 60_000) + 1_000;
                                sleep_cancel(std::time::Duration::from_millis(ms), &cancel).await?;
                            }
                            r => break r?,
                        }
                    };
                    out.push(save_bytes(out_dir, bytes, "jpg").await?);
                }
                Ok(out)
            }
            Some(MediaKind::Image) if headers.is_empty() => Err(ProviderError::Auth {
                message: "this Pollinations model needs a free API key from https://enter.pollinations.ai - or pick the keyless Sana model".into(),
            }),
            Some(MediaKind::Image) => {
                let (w, h) = size_or(req, (1024, 1024));
                let n = count(req);
                let mut out = vec![];
                for i in 0..n {
                    let seed = req.seed.map(|s| s.wrapping_add(i as u64)).or_else(|| (n > 1).then(|| 1000 + i as u64));
                    let url = image_url(&req.prompt, model, w, h, seed, req.negative_prompt.as_deref());
                    let bytes = download(&url, &headers, &cancel).await?;
                    out.push(save_bytes(out_dir, bytes, "jpg").await?);
                }
                Ok(out)
            }
            Some(MediaKind::Speech | MediaKind::Transcription) if headers.is_empty() => Err(ProviderError::Auth {
                message: "needs API key for Pollinations speech/transcription - get a free one at https://enter.pollinations.ai".into(),
            }),
            Some(MediaKind::Speech) => {
                let url = speech_url(&req.prompt, model, req.voice.as_deref());
                let bytes = download(&url, &headers, &cancel).await?;
                Ok(vec![save_bytes(out_dir, bytes, "mp3").await?])
            }
            Some(MediaKind::Transcription) => {
                let (bytes, name) = read_input(req).await?;
                let mut form = reqwest::multipart::Form::new()
                    .text("model", model.to_string())
                    .part("file", reqwest::multipart::Part::bytes(bytes).file_name(name));
                if let Some(l) = &req.language {
                    form = form.text("language", l.clone());
                }
                let mut rb = client().post(format!("{BASE}/v1/audio/transcriptions")).multipart(form);
                for (k, v) in &headers {
                    rb = rb.header(*k, v);
                }
                let v = read_json(send(rb, &cancel).await?, &cancel).await?;
                let text = v.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                Ok(vec![save_transcript(out_dir, text).await?])
            }
            _ => Err(ProviderError::unsupported("Pollinations supports image, speech and transcription")),
        }
    }
}

async fn api_key_opt(s: &Arc<dyn SecretStore>) -> Option<String> {
    s.get("pollinations", "default")
        .await
        .or_else(|| std::env::var("POLLINATIONS_API_KEY").ok())
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls() {
        let u = image_url("a red cat", "flux", 512, 768, Some(7), None);
        assert_eq!(u, "https://gen.pollinations.ai/image/a%20red%20cat?width=512&height=768&model=flux&nologo=true&seed=7");
        let l = legacy_image_url("a cat", 512, 512, None);
        assert_eq!(l, "https://image.pollinations.ai/prompt/a%20cat?model=sana&width=512&height=512&nologo=true");
        let s = speech_url("hi there", "tts-1", Some("nova"));
        assert!(s.ends_with("/audio/hi%20there?model=tts-1&voice=nova"));
    }
}
