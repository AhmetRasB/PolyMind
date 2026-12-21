//! Google Gemini API via the Interactions endpoint: image (Nano Banana), TTS, video (Omni).
//! Docs: https://aistudio.google.com/docs/image-generation, /speech-generation, /omni

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use pm_types::*;

use crate::util::*;

pub const ID: &str = "gemini";
const BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
const REVISION: &str = "2026-05-20";

pub struct Gemini {
    secrets: Arc<dyn SecretStore>,
}

impl Gemini {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

pub fn interactions_url() -> String {
    format!("{BASE}/interactions")
}

pub fn image_body(model: &str, prompt: &str, size: Option<(u32, u32)>) -> serde_json::Value {
    let mut rf = serde_json::json!({ "type": "image", "mime_type": "image/png" });
    if let Some((w, h)) = size {
        rf["aspect_ratio"] = crate::providers::queue::snap_ratio(w, h, &["1:1", "3:2", "2:3", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9"]).unwrap_or("1:1").into();
    }
    serde_json::json!({ "model": model, "input": prompt, "response_format": rf })
}

pub fn music_body(model: &str, prompt: &str) -> serde_json::Value {
    serde_json::json!({ "model": model, "input": prompt, "response_format": { "type": "audio" } })
}

pub fn tts_body(model: &str, text: &str, voice: &str) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "input": [{ "type": "user_input", "content": [{ "type": "text", "text": text }] }],
        "response_format": { "type": "audio" },
        "generation_config": { "speech_config": [{ "voice": voice }] }
    })
}

pub fn video_body(model: &str, prompt: &str, duration: Option<f32>, size: Option<(u32, u32)>) -> serde_json::Value {
    let mut rf = serde_json::json!({ "type": "video", "delivery": "uri" });
    if let Some(d) = duration {
        rf["duration"] = format!("{}s", d.round().clamp(3.0, 15.0) as u32).into();
    }
    if let Some((w, h)) = size {
        rf["aspect_ratio"] = if h > w { "9:16" } else { "16:9" }.into();
    }
    serde_json::json!({ "model": model, "input": prompt, "response_format": rf })
}

/// All `steps[].content[]` items of a given type.
pub fn contents_of<'a>(v: &'a serde_json::Value, ty: &str) -> Vec<&'a serde_json::Value> {
    v.get("steps")
        .and_then(|s| s.as_array())
        .into_iter()
        .flatten()
        .filter(|s| s.get("type").and_then(|t| t.as_str()) == Some("model_output"))
        .flat_map(|s| s.get("content").and_then(|c| c.as_array()).into_iter().flatten())
        .filter(|c| c.get("type").and_then(|t| t.as_str()) == Some(ty))
        .collect()
}

const VOICES: &[&str] = &[
    "Zephyr", "Puck", "Charon", "Kore", "Fenrir", "Leda", "Orus", "Aoede", "Callirrhoe", "Autonoe", "Enceladus", "Iapetus",
    "Umbriel", "Algieba", "Despina", "Erinome", "Algenib", "Rasalgethi", "Laomedeia", "Achernar", "Alnilam", "Schedar",
    "Gacrux", "Pulcherrima", "Achird", "Zubenelgenubi", "Vindemiatrix", "Sadachbia", "Sadaltager", "Sulafat",
];

impl Gemini {
    async fn call(&self, key: &str, body: &serde_json::Value, cancel: &CancellationToken, timeout: Duration) -> PResult<serde_json::Value> {
        let rb = client()
            .post(interactions_url())
            .header("x-goog-api-key", key)
            .header("Api-Revision", REVISION)
            .timeout(timeout)
            .json(body);
        read_json(send(rb, cancel).await?, cancel).await
    }
}

#[async_trait::async_trait]
impl MediaProvider for Gemini {
    fn id(&self) -> &str {
        ID
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let sz = &["1024x1024", "1344x768", "768x1344"];
        vec![
            model_info(ID, "gemini-nano-banana-3", MediaKind::Image, "Nano Banana 3", false).sizes(sz).price("paid").done(),
            model_info(ID, "gemini-3.1-flash-image", MediaKind::Image, "Gemini 3.1 Flash Image (Nano Banana 2)", false).sizes(sz).price("paid").done(),
            model_info(ID, "gemini-3.1-flash-lite-image", MediaKind::Image, "Gemini 3.1 Flash-Lite Image", false).sizes(&["1024x1024"]).price("paid (cheapest)").done(),
            model_info(ID, "gemini-3-pro-image", MediaKind::Image, "Gemini 3 Pro Image (Nano Banana Pro)", false).sizes(sz).price("paid").done(),
            model_info(ID, "gemini-2.5-flash-image", MediaKind::Image, "Gemini 2.5 Flash Image (Nano Banana)", false).sizes(sz).price("paid").done(),
            model_info(ID, "gemini-3.8-flash-tts", MediaKind::Speech, "Gemini 3.8 Flash TTS", true).voices(VOICES).price("free tier available").done(),
            model_info(ID, "gemini-3.8-flash-lite-tts", MediaKind::Speech, "Gemini 3.8 Flash-Lite TTS", true).voices(VOICES).price("free tier available").done(),
            model_info(ID, "gemini-3.1-flash-tts-preview", MediaKind::Speech, "Gemini 3.1 Flash TTS (preview)", true).voices(VOICES).price("free tier available").done(),
            model_info(ID, "gemini-omni-1.2-flash", MediaKind::Video, "Gemini Omni 1.2 Flash (video + audio)", false).sizes(&["1280x720", "720x1280"]).desc("3-15 s videos with native audio").price("paid").done(),
            model_info(ID, "lyria-4", MediaKind::Music, "Lyria 4", false).desc("Full songs, 48 kHz stereo").price("paid (~$0.10 per song)").done(),
            model_info(ID, "lyria-3-clip-preview", MediaKind::Music, "Lyria 3 Clip (preview)", false).desc("30 s clips").price("paid (~$0.04 per clip)").done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, ID).await?;
        match req.kind {
            Some(MediaKind::Image) => {
                let size = req.size.as_deref().and_then(parse_size);
                let mut out = vec![];
                for _ in 0..count(req) {
                    let v = self.call(&key, &image_body(model, &req.prompt, size), &cancel, Duration::from_secs(150)).await?;
                    let imgs = contents_of(&v, "image");
                    if imgs.is_empty() {
                        return Err(ProviderError::other("Gemini returned no image (the prompt may have been blocked)"));
                    }
                    for c in imgs {
                        if let Some(d) = c.get("data").and_then(|d| d.as_str()) {
                            out.push(save_bytes(out_dir, b64_decode(d)?, "png").await?);
                        }
                    }
                }
                Ok(out)
            }
            Some(MediaKind::Speech) => {
                let voice = req.voice.as_deref().filter(|v| !v.is_empty()).unwrap_or("Kore");
                let v = self.call(&key, &tts_body(model, &req.prompt, voice), &cancel, Duration::from_secs(110)).await?;
                let a = contents_of(&v, "audio");
                let d = a.last().and_then(|c| c.get("data")).and_then(|d| d.as_str()).ok_or_else(|| ProviderError::other("Gemini returned no audio"))?;
                let mut bytes = b64_decode(d)?;
                if sniff(&bytes).is_none() {
                    bytes = pcm_to_wav(&bytes, 24000);
                }
                Ok(vec![save_bytes(out_dir, bytes, "wav").await?])
            }
            Some(MediaKind::Video) => {
                let size = req.size.as_deref().and_then(parse_size);
                let v = self.call(&key, &video_body(model, &req.prompt, req.duration_secs, size), &cancel, Duration::from_secs(900)).await?;
                let vids = contents_of(&v, "video");
                let c = vids.last().ok_or_else(|| ProviderError::other("Gemini returned no video"))?;
                let bytes = if let Some(d) = c.get("data").and_then(|d| d.as_str()) {
                    b64_decode(d)?
                } else if let Some(uri) = c.get("uri").and_then(|u| u.as_str()) {
                    self.fetch_file(&key, uri, &cancel).await?
                } else {
                    return Err(ProviderError::other("Gemini video response had neither data nor uri"));
                };
                Ok(vec![save_bytes(out_dir, bytes, "mp4").await?])
            }
            Some(MediaKind::Music) => {
                let v = self.call(&key, &music_body(model, &req.prompt), &cancel, Duration::from_secs(600)).await?;
                let a = contents_of(&v, "audio");
                let d = a.last().and_then(|c| c.get("data")).and_then(|d| d.as_str()).ok_or_else(|| ProviderError::other("Gemini returned no audio"))?;
                Ok(vec![save_bytes(out_dir, b64_decode(d)?, "mp3").await?])
            }
            _ => Err(ProviderError::unsupported("Gemini: image, speech, video and music only")),
        }
    }
}

impl Gemini {
    async fn fetch_file(&self, key: &str, uri: &str, cancel: &CancellationToken) -> PResult<Vec<u8>> {
        let id = uri.rsplit("/files/").next().unwrap_or(uri).split([':', '?']).next().unwrap_or(uri);
        let h = [("x-goog-api-key", key.to_string())];
        for _ in 0..90 {
            let v = read_json(get(&format!("{BASE}/files/{id}"), &h, cancel).await?, cancel).await?;
            match v.get("state").and_then(|s| s.as_str()) {
                Some("FAILED") => return Err(ProviderError::other("Gemini video file processing failed")),
                Some("ACTIVE") | None => break,
                _ => sleep_cancel(Duration::from_secs(5), cancel).await?,
            }
        }
        download(&format!("{BASE}/files/{id}:download?alt=media"), &h, cancel).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bodies() {
        let b = image_body("gemini-2.5-flash-image", "cat", Some((1920, 1080)));
        assert_eq!(b["response_format"]["aspect_ratio"], "16:9");
        let t = tts_body("m", "hi", "Kore");
        assert_eq!(t["generation_config"]["speech_config"][0]["voice"], "Kore");
        let v = video_body("m", "p", Some(20.0), Some((720, 1280)));
        assert_eq!(v["response_format"]["duration"], "15s");
        assert_eq!(v["response_format"]["aspect_ratio"], "9:16");
    }
    #[test]
    fn extract() {
        let v = serde_json::json!({"steps":[{"type":"user_input"},{"type":"model_output","content":[{"type":"text"},{"type":"image","data":"QQ=="}]}]});
        assert_eq!(contents_of(&v, "image").len(), 1);
    }
}
