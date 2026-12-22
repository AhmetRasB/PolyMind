//! Cloudflare Workers AI REST API (free daily allowance).
//! Needs an API token (label "default") and the account id (label "account_id").

use std::path::Path;
use std::sync::Arc;

use pm_types::*;

use crate::util::*;

pub const ID: &str = "cloudflare";

pub struct Cloudflare {
    secrets: Arc<dyn SecretStore>,
}

impl Cloudflare {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

pub fn run_url(account: &str, model: &str) -> String {
    format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/run/{model}")
}

pub fn image_body(model: &str, prompt: &str, negative: Option<&str>, size: Option<(u32, u32)>, seed: Option<u64>) -> serde_json::Value {
    let mut b = serde_json::json!({ "prompt": prompt });
    if model.contains("flux") {
        b["steps"] = 6.into();
    } else {
        if let Some(n) = negative.filter(|n| !n.is_empty()) {
            b["negative_prompt"] = n.into();
        }
        if let Some((w, h)) = size {
            b["width"] = w.into();
            b["height"] = h.into();
        }
    }
    if let Some(s) = seed {
        b["seed"] = s.into();
    }
    b
}

fn lang_code(l: Option<&str>) -> String {
    l.map(|l| l.split(['-', '_']).next().unwrap_or("en").to_lowercase()).unwrap_or_else(|| "en".into())
}

#[async_trait::async_trait]
impl MediaProvider for Cloudflare {
    fn id(&self) -> &str {
        ID
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let p = "free daily allowance";
        vec![
            model_info(ID, "@cf/black-forest-labs/flux-1-schnell", MediaKind::Image, "FLUX.1 schnell", true).sizes(&["1024x1024"]).price(p).done(),
            model_info(ID, "@cf/deepgram/aura-1", MediaKind::Speech, "Deepgram Aura 1", true).voices(&["angus", "asteria", "arcas", "orion", "orpheus", "athena", "luna", "zeus", "perseus", "helios", "hera", "stella"]).desc("English").price(p).done(),
            model_info(ID, "@cf/openai/whisper-large-v3-turbo", MediaKind::Transcription, "Whisper large v3 turbo", true).price(p).done(),
            model_info(ID, "@cf/openai/whisper", MediaKind::Transcription, "Whisper", true).price(p).done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, ID).await?;
        let account = extra_secret(&self.secrets, ID, "account_id").await.ok_or_else(|| ProviderError::Auth {
            message: "Cloudflare needs the account id (secret label \"account_id\") - find it at https://dash.cloudflare.com".into(),
        })?;
        let url = run_url(&account, model);
        let h = [bearer(&key)];
        match req.kind {
            Some(MediaKind::Image) => {
                let size = req.size.as_deref().and_then(parse_size);
                let mut out = vec![];
                for i in 0..count(req) {
                    let body = image_body(model, &req.prompt, req.negative_prompt.as_deref(), size, req.seed.map(|s| s.wrapping_add(i as u64)));
                    let r = post_json(&url, &h, &body, &cancel).await?;
                    let is_json = r.headers().get("content-type").and_then(|v| v.to_str().ok()).map(|c| c.contains("json")).unwrap_or(false);
                    let bytes = read_bytes(r, &cancel).await?;
                    if is_json {
                        let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| ProviderError::other(e.to_string()))?;
                        let b64 = first_str(&v, &["/result/image", "/image"]).ok_or_else(|| ProviderError::other("Cloudflare returned no image"))?;
                        out.push(save_bytes(out_dir, b64_decode(b64)?, "png").await?);
                    } else {
                        out.push(save_bytes(out_dir, bytes, "png").await?);
                    }
                }
                Ok(out)
            }
            Some(MediaKind::Speech) => {
                let body = serde_json::json!({
                    "text": req.prompt,
                    "speaker": req.voice.as_deref().filter(|v| !v.is_empty()).unwrap_or("angus"),
                    "encoding": "mp3",
                });
                let r = post_json(&url, &h, &body, &cancel).await?;
                let is_json = r.headers().get("content-type").and_then(|v| v.to_str().ok()).map(|c| c.contains("json")).unwrap_or(false);
                let bytes = read_bytes(r, &cancel).await?;
                if is_json {
                    // Older audio models answer {"result":{"audio":"<base64>"}}.
                    let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| ProviderError::other(e.to_string()))?;
                    let b64 = first_str(&v, &["/result/audio", "/audio"]).ok_or_else(|| ProviderError::other("Cloudflare returned no audio"))?;
                    Ok(vec![save_bytes(out_dir, b64_decode(b64)?, "mp3").await?])
                } else {
                    Ok(vec![save_bytes(out_dir, bytes, "mp3").await?])
                }
            }
            Some(MediaKind::Transcription) => {
                let (bytes, _) = read_input(req).await?;
                let body = if model.contains("turbo") || model.contains("v3") {
                    let mut b = serde_json::json!({ "audio": b64_encode(&bytes) });
                    if let Some(l) = &req.language {
                        b["language"] = lang_code(Some(l)).into();
                    }
                    b
                } else {
                    serde_json::json!({ "audio": bytes.iter().map(|b| *b as u32).collect::<Vec<_>>() })
                };
                let v = read_json(post_json(&url, &h, &body, &cancel).await?, &cancel).await?;
                let text = first_str(&v, &["/result/text", "/text"]).unwrap_or("").to_string();
                Ok(vec![save_transcript(out_dir, text).await?])
            }
            _ => Err(ProviderError::unsupported("Cloudflare: image, speech and transcription only")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builds() {
        assert_eq!(run_url("acc", "@cf/x/y"), "https://api.cloudflare.com/client/v4/accounts/acc/ai/run/@cf/x/y");
        let b = image_body("@cf/black-forest-labs/flux-1-schnell", "p", None, None, None);
        assert_eq!(b["steps"], 6);
        let b = image_body("@cf/some/sd-model", "p", Some("n"), Some((512, 512)), Some(3));
        assert_eq!(b["width"], 512);
        assert_eq!(b["seed"], 3);
    }
}
