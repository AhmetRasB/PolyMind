//! ElevenLabs: TTS, Scribe speech-to-text, music (free tier available).

use std::path::Path;
use std::sync::Arc;

use pm_types::*;

use crate::util::*;

pub const ID: &str = "elevenlabs";
const BASE: &str = "https://api.elevenlabs.io/v1";

pub struct ElevenLabs {
    secrets: Arc<dyn SecretStore>,
}

impl ElevenLabs {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

const VOICE_IDS: &[(&str, &str)] = &[
    ("Rachel", "21m00Tcm4TlvDq8ikWAM"),
    ("Adam", "pNInz6obpgDQGcFmaJgB"),
    ("Antoni", "ErXwobaYiN019PkySvjV"),
    ("Bella", "EXAVITQu4vr4xnSDxMaL"),
    ("Josh", "TxGEqnHWrfWFTfGW9XjX"),
];

/// Map a friendly voice name to its id; unknown 20-char strings are treated as ids.
pub fn voice_id(v: Option<&str>) -> String {
    let v = v.map(str::trim).filter(|v| !v.is_empty()).unwrap_or("Rachel");
    VOICE_IDS.iter().find(|(n, _)| n.eq_ignore_ascii_case(v)).map(|(_, id)| id.to_string()).unwrap_or_else(|| v.to_string())
}

pub fn tts_url(voice: &str) -> String {
    format!("{BASE}/text-to-speech/{voice}?output_format=mp3_44100_128")
}

#[async_trait::async_trait]
impl MediaProvider for ElevenLabs {
    fn id(&self) -> &str {
        ID
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let names: Vec<&str> = VOICE_IDS.iter().map(|v| v.0).collect();
        vec![
            model_info(ID, "eleven_v4", MediaKind::Speech, "Eleven v4", true).voices(&names).price("free tier (monthly credits)").done(),
            model_info(ID, "eleven_flash_v2_5", MediaKind::Speech, "Eleven Flash v2.5", true).voices(&names).price("free tier (monthly credits)").done(),
            model_info(ID, "eleven_multilingual_v2", MediaKind::Speech, "Eleven Multilingual v2", true).voices(&names).price("free tier (monthly credits)").done(),
            model_info(ID, "eleven_v3", MediaKind::Speech, "Eleven v3", true).voices(&names).price("free tier (monthly credits)").done(),
            model_info(ID, "scribe_v3", MediaKind::Transcription, "Scribe v3 (speech to text)", true).price("free tier (monthly credits)").done(),
            model_info(ID, "scribe_v2", MediaKind::Transcription, "Scribe v2 (speech to text)", true).price("free tier (monthly credits)").done(),
            model_info(ID, "music_v2_5", MediaKind::Music, "Eleven Music v2.5", false).desc("Up to 10 minutes; API needs a paid plan").price("paid plans").done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, ID).await?;
        let h = [("xi-api-key", key)];
        match req.kind {
            Some(MediaKind::Speech) => {
                let url = tts_url(&voice_id(req.voice.as_deref()));
                let mut body = serde_json::json!({ "text": req.prompt, "model_id": model });
                // eleven_multilingual_v2 rejects language_code.
                if let Some(l) = req.language.as_ref().filter(|_| model != "eleven_multilingual_v2") {
                    body["language_code"] = l.split(['-', '_']).next().unwrap_or("en").into();
                }
                let r = post_json(&url, &h, &body, &cancel).await?;
                Ok(vec![save_bytes(out_dir, read_bytes(r, &cancel).await?, "mp3").await?])
            }
            Some(MediaKind::Transcription) => {
                let (bytes, name) = read_input(req).await?;
                let mut form = reqwest::multipart::Form::new()
                    .text("model_id", model.to_string())
                    .part("file", reqwest::multipart::Part::bytes(bytes).file_name(name));
                if let Some(l) = &req.language {
                    form = form.text("language_code", l.split(['-', '_']).next().unwrap_or("en").to_string());
                }
                let rb = client().post(format!("{BASE}/speech-to-text")).header("xi-api-key", &h[0].1).multipart(form);
                let v = read_json(send(rb, &cancel).await?, &cancel).await?;
                Ok(vec![save_transcript(out_dir, v.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string()).await?])
            }
            Some(MediaKind::Music) => {
                let ms = (req.duration_secs.unwrap_or(30.0).clamp(3.0, 600.0) * 1000.0) as u64;
                let body = serde_json::json!({ "prompt": req.prompt, "music_length_ms": ms, "model_id": model });
                let r = post_json(&format!("{BASE}/music"), &h, &body, &cancel).await?;
                Ok(vec![save_bytes(out_dir, read_bytes(r, &cancel).await?, "mp3").await?])
            }
            _ => Err(ProviderError::unsupported("ElevenLabs: speech, transcription and music only")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids() {
        assert_eq!(voice_id(Some("rachel")), "21m00Tcm4TlvDq8ikWAM");
        assert_eq!(voice_id(Some("abcDEF")), "abcDEF");
        assert_eq!(voice_id(Some("")), "21m00Tcm4TlvDq8ikWAM");
        assert_eq!(voice_id(None), "21m00Tcm4TlvDq8ikWAM");
        assert!(tts_url("v").starts_with("https://api.elevenlabs.io/v1/text-to-speech/v?"));
    }
}
