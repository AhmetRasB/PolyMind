//! Local servers: whisper.cpp (STT), Kokoro-FastAPI (TTS), ComfyUI (txt2img).
//! Models are listed only when the server answers on its default port.

use std::path::Path;
use std::time::Duration;

use pm_types::*;
use serde_json::{json, Value};

use crate::util::*;

pub const WHISPER: &str = "http://127.0.0.1:8080";
pub const KOKORO: &str = "http://127.0.0.1:8880";
pub const COMFY: &str = "http://127.0.0.1:8188";

pub struct Local {
    whisper: String,
    kokoro: String,
    comfy: String,
}

impl Default for Local {
    fn default() -> Self {
        Self { whisper: WHISPER.into(), kokoro: KOKORO.into(), comfy: COMFY.into() }
    }
}

impl Local {
    pub fn new() -> Self {
        Self::default()
    }
}

pub fn comfy_workflow(ckpt: &str, prompt: &str, negative: &str, w: u32, h: u32, seed: u64, batch: u32) -> Value {
    json!({
        "3": { "class_type": "KSampler", "inputs": { "seed": seed, "steps": 20, "cfg": 7.0, "sampler_name": "euler", "scheduler": "normal",
               "denoise": 1.0, "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0] } },
        "4": { "class_type": "CheckpointLoaderSimple", "inputs": { "ckpt_name": ckpt } },
        "5": { "class_type": "EmptyLatentImage", "inputs": { "width": w, "height": h, "batch_size": batch } },
        "6": { "class_type": "CLIPTextEncode", "inputs": { "text": prompt, "clip": ["4", 1] } },
        "7": { "class_type": "CLIPTextEncode", "inputs": { "text": negative, "clip": ["4", 1] } },
        "8": { "class_type": "VAEDecode", "inputs": { "samples": ["3", 0], "vae": ["4", 2] } },
        "9": { "class_type": "SaveImage", "inputs": { "filename_prefix": "polymind", "images": ["8", 0] } }
    })
}

async fn probe(url: &str) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_millis(600), client().get(url).send()).await,
        Ok(Ok(_))
    )
}

async fn comfy_checkpoints(base: &str) -> Vec<String> {
    let r = tokio::time::timeout(Duration::from_millis(1500), client().get(format!("{base}/object_info/CheckpointLoaderSimple")).send()).await;
    let Ok(Ok(r)) = r else { return vec![] };
    let Ok(v) = r.json::<Value>().await else { return vec![] };
    v.pointer("/CheckpointLoaderSimple/input/required/ckpt_name/0")
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

#[async_trait::async_trait]
impl MediaProvider for Local {
    fn id(&self) -> &str {
        "local"
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let kurl = format!("{}/v1/models", self.kokoro);
        let (w, k, c) = tokio::join!(probe(&self.whisper), probe(&kurl), comfy_checkpoints(&self.comfy));
        let mut v = vec![];
        if w {
            v.push(model_info("local", "whisper.cpp", MediaKind::Transcription, "whisper.cpp server (local)", true).local().price("local").done());
        }
        if k {
            v.push(
                model_info("local", "kokoro", MediaKind::Speech, "Kokoro (local)", true)
                    .voices(&["af_heart", "af_bella", "af_nicole", "af_sky", "am_adam", "am_michael", "bf_emma", "bm_george"])
                    .local()
                    .price("local")
                    .done(),
            );
        }
        for ck in c {
            v.push(model_info("local", &format!("comfyui/{ck}"), MediaKind::Image, &format!("ComfyUI: {ck}"), true).sizes(&["512x512", "768x768", "1024x1024"]).local().price("local").done());
        }
        v
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let down = |what: &str, url: &str| ProviderError::Network { message: format!("{what} is not running at {url} - start it and retry") };
        match req.kind {
            Some(MediaKind::Transcription) => {
                let (bytes, name) = read_input(req).await?;
                let mut form = reqwest::multipart::Form::new()
                    .text("response_format", "json")
                    .text("temperature", "0.0")
                    .part("file", reqwest::multipart::Part::bytes(bytes).file_name(name));
                if let Some(l) = &req.language {
                    form = form.text("language", l.split(['-', '_']).next().unwrap_or("auto").to_string());
                }
                let rb = client().post(format!("{}/inference", self.whisper)).multipart(form);
                let r = send(rb, &cancel).await.map_err(|e| if matches!(e, ProviderError::Network { .. }) { down("whisper.cpp server", &self.whisper) } else { e })?;
                let v = read_json(r, &cancel).await?;
                Ok(vec![save_transcript(out_dir, v.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string()).await?])
            }
            Some(MediaKind::Speech) => {
                let body = json!({ "model": "kokoro", "input": req.prompt, "voice": req.voice.clone().unwrap_or_else(|| "af_heart".into()), "response_format": "mp3" });
                let r = post_json(&format!("{}/v1/audio/speech", self.kokoro), &[], &body, &cancel)
                    .await
                    .map_err(|e| if matches!(e, ProviderError::Network { .. }) { down("Kokoro-FastAPI", &self.kokoro) } else { e })?;
                Ok(vec![save_bytes(out_dir, read_bytes(r, &cancel).await?, "mp3").await?])
            }
            Some(MediaKind::Image) => {
                let ckpt = model.strip_prefix("comfyui/").unwrap_or(model);
                let (w, h) = size_or(req, (512, 512));
                let seed = req.seed.unwrap_or_else(|| (now_ms() as u64) % 1_000_000_000);
                let wf = comfy_workflow(ckpt, &req.prompt, req.negative_prompt.as_deref().unwrap_or(""), w, h, seed, count(req));
                let body = json!({ "prompt": wf, "client_id": new_id() });
                let r = post_json(&format!("{}/prompt", self.comfy), &[], &body, &cancel)
                    .await
                    .map_err(|e| if matches!(e, ProviderError::Network { .. }) { down("ComfyUI", &self.comfy) } else { e })?;
                let pid = read_json(r, &cancel).await?.get("prompt_id").and_then(|p| p.as_str()).map(String::from).ok_or_else(|| ProviderError::other("ComfyUI returned no prompt_id"))?;
                loop {
                    sleep_cancel(Duration::from_millis(1500), &cancel).await?;
                    let hist = read_json(get(&format!("{}/history/{pid}", self.comfy), &[], &cancel).await?, &cancel).await?;
                    let Some(entry) = hist.get(&pid) else { continue };
                    if entry.pointer("/status/status_str").and_then(|s| s.as_str()) == Some("error") {
                        return Err(ProviderError::other("ComfyUI reported an error (check the checkpoint and ComfyUI console)"));
                    }
                    let Some(imgs) = entry.pointer("/outputs/9/images").and_then(|i| i.as_array()) else { continue };
                    let mut out = vec![];
                    for im in imgs {
                        let f = im.get("filename").and_then(|x| x.as_str()).unwrap_or("");
                        let sub = im.get("subfolder").and_then(|x| x.as_str()).unwrap_or("");
                        let ty = im.get("type").and_then(|x| x.as_str()).unwrap_or("output");
                        let url = format!("{}/view?filename={}&subfolder={}&type={}", self.comfy, urlencoding::encode(f), urlencoding::encode(sub), ty);
                        out.push(save_bytes(out_dir, download(&url, &[], &cancel).await?, "png").await?);
                    }
                    return Ok(out);
                }
            }
            _ => Err(ProviderError::unsupported("local: image, speech and transcription only")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workflow() {
        let w = comfy_workflow("sd.safetensors", "cat", "bad", 512, 768, 5, 2);
        assert_eq!(w["4"]["inputs"]["ckpt_name"], "sd.safetensors");
        assert_eq!(w["5"]["inputs"]["height"], 768);
        assert_eq!(w["3"]["inputs"]["seed"], 5);
    }
}
