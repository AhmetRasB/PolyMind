//! Hugging Face Inference Providers (router). Needs an HF token with credits (no free credits since 2026).

use std::path::Path;
use std::sync::Arc;

use pm_types::*;

use crate::util::*;

pub const ID: &str = "huggingface";

pub struct HuggingFace {
    secrets: Arc<dyn SecretStore>,
}

impl HuggingFace {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

pub fn model_url(model: &str) -> String {
    format!("https://router.huggingface.co/hf-inference/models/{model}")
}

pub fn image_body(prompt: &str, negative: Option<&str>, size: Option<(u32, u32)>, seed: Option<u64>) -> serde_json::Value {
    let mut params = serde_json::Map::new();
    if let Some(n) = negative.filter(|n| !n.is_empty()) {
        params.insert("negative_prompt".into(), n.into());
    }
    if let Some((w, h)) = size {
        params.insert("width".into(), w.into());
        params.insert("height".into(), h.into());
    }
    if let Some(s) = seed {
        params.insert("seed".into(), s.into());
    }
    serde_json::json!({ "inputs": prompt, "parameters": params })
}

#[async_trait::async_trait]
impl MediaProvider for HuggingFace {
    fn id(&self) -> &str {
        ID
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        // Hugging Face no longer gives free users inference credits (Dec 2026): everything here
        // needs purchased credits or PRO. Only models actually served today are listed.
        let p = "needs HF credits / PRO";
        vec![
            model_info(ID, "stabilityai/stable-diffusion-3-medium-diffusers", MediaKind::Image, "Stable Diffusion 3 Medium", false).sizes(&["512x512", "768x768", "1024x1024"]).price(p).done(),
            model_info(ID, "hexgrad/Kokoro-82M", MediaKind::Speech, "Kokoro 82M", false).voices(&["af_heart", "af_bella", "am_adam", "bf_emma"]).price(p).done(),
            model_info(ID, "openai/whisper-large-v3-turbo", MediaKind::Transcription, "Whisper large v3 turbo", false).price(p).done(),
            model_info(ID, "openai/whisper-large-v3", MediaKind::Transcription, "Whisper large v3", false).price(p).done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, ID).await?;
        let url = model_url(model);
        let h = [bearer(&key)];
        match req.kind {
            Some(MediaKind::Image) => {
                let size = req.size.as_deref().and_then(parse_size);
                let mut out = vec![];
                for i in 0..count(req) {
                    let body = image_body(&req.prompt, req.negative_prompt.as_deref(), size, req.seed.map(|s| s.wrapping_add(i as u64)));
                    let mut hh = h.to_vec();
                    hh.push(("Accept", "image/png".into()));
                    let r = post_json(&url, &hh, &body, &cancel).await?;
                    out.push(save_bytes(out_dir, read_bytes(r, &cancel).await?, "png").await?);
                }
                Ok(out)
            }
            Some(MediaKind::Speech) => {
                // OpenAI-compatible speech endpoint of the router.
                let body = serde_json::json!({
                    "model": model, "input": req.prompt,
                    "voice": req.voice.as_deref().filter(|v| !v.is_empty()).unwrap_or("af_heart"),
                    "response_format": "mp3"
                });
                let r = post_json("https://router.huggingface.co/v1/audio/speech", &h, &body, &cancel).await?;
                Ok(vec![save_bytes(out_dir, read_bytes(r, &cancel).await?, "mp3").await?])
            }
            Some(MediaKind::Transcription) => {
                let (bytes, name) = read_input(req).await?;
                let ct = mime_for_ext(&audio_ext_from_name(&name));
                let rb = client().post(&url).header("Authorization", &h[0].1).header("Content-Type", ct).body(bytes);
                let v = read_json(send(rb, &cancel).await?, &cancel).await?;
                let text = v.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                Ok(vec![save_transcript(out_dir, text).await?])
            }
            _ => Err(ProviderError::unsupported("Hugging Face: image, speech and transcription only")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builds() {
        assert_eq!(model_url("a/b"), "https://router.huggingface.co/hf-inference/models/a/b");
        let b = image_body("x", Some("blur"), Some((512, 512)), Some(1));
        assert_eq!(b["inputs"], "x");
        assert_eq!(b["parameters"]["width"], 512);
        assert_eq!(b["parameters"]["negative_prompt"], "blur");
    }
}
