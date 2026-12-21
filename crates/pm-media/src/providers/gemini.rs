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
    base: String,
}

impl Gemini {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets, base: BASE.into() }
    }

    /// Same provider against another server (tests use a local mock server). `base` ends with `/v1beta`.
    pub fn with_base(secrets: Arc<dyn SecretStore>, base: &str) -> Self {
        Self { secrets, base: base.trim_end_matches('/').to_string() }
    }
}

pub fn interactions_url() -> String {
    format!("{BASE}/interactions")
}

/// Largest audio sent inline (the request limit is 20 MB in total, base64 adds a third).
pub const INLINE_AUDIO_MAX: usize = 14 * 1024 * 1024;

/// Speech style directive: a first line `[[style: cheerful, in Turkish]]` is sent as `speech_metadata.style`
/// and is not spoken. Returns `(style, text to speak)`.
pub fn split_style(prompt: &str) -> (Option<String>, String) {
    let t = prompt.trim_start();
    if let Some(rest) = t.strip_prefix("[[style:") {
        if let Some(end) = rest.find("]]") {
            let style = rest[..end].trim().to_string();
            let text = rest[end + 2..].trim().to_string();
            return ((!style.is_empty()).then_some(style), text);
        }
    }
    (None, prompt.to_string())
}

/// Prompt that makes a general Gemini model return only the spoken words.
pub fn transcription_prompt(lang: Option<&str>) -> String {
    let hint = match lang.map(crate::lang::base_code).filter(|l| !l.is_empty() && l != "auto") {
        Some(l) => format!(" The speech is expected to be {}.", language_name(&l)),
        None => String::new(),
    };
    format!(
        "Transcribe this audio verbatim, in the language that is spoken (do not translate).{hint} Keep the original wording, \
         with correct punctuation and capitalisation and the language's own letters (for Turkish: ç ğ ı İ ö ş ü). \
         Output only the transcript text: no commentary, no timestamps, no speaker labels, no markdown. \
         If there is no speech, output nothing."
    )
}

pub fn language_name(code: &str) -> String {
    match code {
        "tr" => "Turkish",
        "en" => "English",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        other => other,
    }
    .to_string()
}

/// BCP 47 tag the dedicated transcription model expects (`tr` -> `tr-TR`).
pub fn bcp47(code: &str) -> String {
    let base = crate::lang::base_code(code);
    let full = match base.as_str() {
        "en" => "en-US",
        "tr" => "tr-TR",
        "de" => "de-DE",
        "fr" => "fr-FR",
        "es" => "es-ES",
        "it" => "it-IT",
        "pt" => "pt-BR",
        "nl" => "nl-NL",
        "pl" => "pl-PL",
        "ru" => "ru-RU",
        "uk" => "uk-UA",
        "ar" => "ar-SA",
        "hi" => "hi-IN",
        "ja" => "ja-JP",
        "ko" => "ko-KR",
        "zh" => "zh-CN",
        _ => return code.to_string(),
    };
    full.to_string()
}

/// MIME type Gemini accepts for an audio file (from its bytes, else its extension).
pub fn audio_mime(bytes: &[u8], name: &str) -> &'static str {
    if let Some((_, m)) = sniff(bytes) {
        return match m {
            "audio/mpeg" => "audio/mp3",
            "video/mp4" => "audio/m4a",
            "video/webm" => "audio/webm",
            other => other,
        };
    }
    match audio_ext_from_name(name).as_str() {
        "mp3" | "mpga" => "audio/mp3",
        "m4a" | "mp4" | "mov" => "audio/m4a",
        "aac" => "audio/aac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "flac" => "audio/flac",
        "aiff" | "aif" => "audio/aiff",
        "webm" => "audio/webm",
        _ => "audio/wav",
    }
}

/// Dedicated transcription models take a `transcription_config`; the others are prompted.
pub fn is_dedicated_transcriber(model: &str) -> bool {
    model.contains("transcribe")
}

/// Request for a transcription. `audio` is `{"data": b64}` or `{"uri": files-api-uri}`.
pub fn transcribe_body(model: &str, mime: &str, audio: serde_json::Value, lang: Option<&str>) -> serde_json::Value {
    let mut part = serde_json::json!({ "type": "audio", "mime_type": mime });
    if let (Some(dst), Some(src)) = (part.as_object_mut(), audio.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let lang = lang.map(str::trim).filter(|l| !l.is_empty() && *l != "auto");
    if is_dedicated_transcriber(model) {
        let mut cfg = serde_json::json!({ "mode": { "type": "verbatim" } });
        if let Some(l) = lang {
            cfg["language_codes"] = serde_json::json!([bcp47(l)]);
        }
        serde_json::json!({ "model": model, "input": [part], "generation_config": { "transcription_config": cfg } })
    } else {
        serde_json::json!({ "model": model, "input": [{ "type": "text", "text": transcription_prompt(lang) }, part] })
    }
}

/// The text of the model output (all `text` contents joined).
pub fn output_text(v: &serde_json::Value) -> String {
    contents_of(v, "text").iter().filter_map(|c| c.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("").trim().to_string()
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
    tts_body_styled(model, text, voice, None)
}

/// `style` is sustained delivery ("cheerful", "slow and calm"); the text stays the verbatim transcript.
pub fn tts_body_styled(model: &str, text: &str, voice: &str, style: Option<&str>) -> serde_json::Value {
    let mut item = serde_json::json!({ "type": "text", "text": text });
    if let Some(s) = style.map(str::trim).filter(|s| !s.is_empty()) {
        item["annotations"] = serde_json::json!([{ "type": "speech_metadata", "style": s }]);
    }
    serde_json::json!({
        "model": model,
        "input": [{ "type": "user_input", "content": [item] }],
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
            .post(format!("{}/interactions", self.base))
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
            model_info(ID, "gemini-3.8-flash-tts", MediaKind::Speech, "Gemini 3.8 Flash TTS", true).voices(VOICES).desc("Free tier with an AI Studio key; excellent Turkish. Style prompts supported.").price("free tier available").done(),
            model_info(ID, "gemini-3.8-flash-lite-tts", MediaKind::Speech, "Gemini 3.8 Flash-Lite TTS", true).voices(VOICES).desc("Free tier with an AI Studio key; good Turkish, faster and lighter.").price("free tier available").done(),
            model_info(ID, "gemini-3.1-flash-tts-preview", MediaKind::Speech, "Gemini 3.1 Flash TTS (preview)", true).voices(VOICES).desc("Older preview; the 3.8 models are better.").price("free tier available").done(),
            model_info(ID, "gemini-transcribe-1", MediaKind::Transcription, "Gemini Transcribe 1", true).desc("Free tier with an AI Studio key; excellent Turkish. Verbatim text, language detected or hinted.").price("free tier available").done(),
            model_info(ID, "gemini-3.8-flash", MediaKind::Transcription, "Gemini 3.8 Flash (audio in)", true).desc("Free tier with an AI Studio key; excellent Turkish.").price("free tier available").done(),
            model_info(ID, "gemini-3.5-flash-lite", MediaKind::Transcription, "Gemini 3.5 Flash-Lite (audio in)", true).desc("Free tier with an AI Studio key; fast.").price("free tier available").done(),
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
                let (style, text) = split_style(&req.prompt);
                if text.trim().is_empty() {
                    return Err(ProviderError::bad_request("text to speak is empty"));
                }
                let v = self.call(&key, &tts_body_styled(model, &text, voice, style.as_deref()), &cancel, Duration::from_secs(110)).await?;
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
            Some(MediaKind::Transcription) => {
                let (bytes, name) = read_input(req).await?;
                let mime = audio_mime(&bytes, &name);
                let audio = if bytes.len() <= INLINE_AUDIO_MAX {
                    serde_json::json!({ "data": b64_encode(&bytes) })
                } else {
                    serde_json::json!({ "uri": self.upload_file(&key, bytes, mime, &name, &cancel).await? })
                };
                let body = transcribe_body(model, mime, audio, req.language.as_deref());
                let v = self.call(&key, &body, &cancel, Duration::from_secs(580)).await?;
                Ok(vec![save_transcript(out_dir, output_text(&v)).await?])
            }
            _ => Err(ProviderError::unsupported("Gemini: image, speech, transcription, video and music only")),
        }
    }
}

impl Gemini {
    /// Files API (resumable upload) for audio over the inline limit; returns the file uri once it is `ACTIVE`.
    async fn upload_file(&self, key: &str, bytes: Vec<u8>, mime: &str, name: &str, cancel: &CancellationToken) -> PResult<String> {
        let root = self.base.trim_end_matches("/v1beta");
        let start = client()
            .post(format!("{root}/upload/v1beta/files"))
            .header("x-goog-api-key", key)
            .header("X-Goog-Upload-Protocol", "resumable")
            .header("X-Goog-Upload-Command", "start")
            .header("X-Goog-Upload-Header-Content-Length", bytes.len().to_string())
            .header("X-Goog-Upload-Header-Content-Type", mime)
            .timeout(Duration::from_secs(60))
            .json(&serde_json::json!({ "file": { "display_name": name } }));
        let resp = check(send(start, cancel).await?).await?;
        let url = resp.headers().get("x-goog-upload-url").and_then(|h| h.to_str().ok()).map(str::to_string).ok_or_else(|| ProviderError::other("Gemini Files API gave no upload url"))?;
        let up = client()
            .post(url)
            .header("x-goog-api-key", key)
            .header("X-Goog-Upload-Offset", "0")
            .header("X-Goog-Upload-Command", "upload, finalize")
            .timeout(Duration::from_secs(540))
            .body(bytes);
        let v = read_json(send(up, cancel).await?, cancel).await?;
        let file = v.get("file").unwrap_or(&v);
        let uri = file.get("uri").and_then(|u| u.as_str()).map(str::to_string).ok_or_else(|| ProviderError::other("Gemini Files API returned no file uri"))?;
        let id = file.get("name").and_then(|n| n.as_str()).map(|n| n.trim_start_matches("files/").to_string());
        if let Some(id) = id {
            let h = [("x-goog-api-key", key.to_string())];
            for _ in 0..60 {
                let st = read_json(get(&format!("{}/files/{id}", self.base), &h, cancel).await?, cancel).await?;
                match st.get("state").and_then(|s| s.as_str()) {
                    Some("FAILED") => return Err(ProviderError::other("Gemini could not process the uploaded audio")),
                    Some("PROCESSING") => sleep_cancel(Duration::from_secs(3), cancel).await?,
                    _ => break,
                }
            }
        }
        Ok(uri)
    }

    async fn fetch_file(&self, key: &str, uri: &str, cancel: &CancellationToken) -> PResult<Vec<u8>> {
        let id = uri.rsplit("/files/").next().unwrap_or(uri).split([':', '?']).next().unwrap_or(uri);
        let h = [("x-goog-api-key", key.to_string())];
        for _ in 0..90 {
            let v = read_json(get(&format!("{}/files/{id}", self.base), &h, cancel).await?, cancel).await?;
            match v.get("state").and_then(|s| s.as_str()) {
                Some("FAILED") => return Err(ProviderError::other("Gemini video file processing failed")),
                Some("ACTIVE") | None => break,
                _ => sleep_cancel(Duration::from_secs(5), cancel).await?,
            }
        }
        download(&format!("{}/files/{id}:download?alt=media", self.base), &h, cancel).await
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
    struct Key;
    #[async_trait::async_trait]
    impl SecretStore for Key {
        async fn get(&self, _: &str, label: &str) -> Option<String> {
            (label == "default").then(|| "test-key".to_string())
        }
        async fn set(&self, _: &str, _: &str, _: &str) -> Result<(), String> { Ok(()) }
        async fn delete(&self, _: &str, _: &str) -> Result<(), String> { Ok(()) }
    }

    fn provider(base: &str) -> Gemini {
        Gemini::with_base(Arc::new(Key), &format!("{base}/v1beta"))
    }

    fn audio_reply(bytes: &[u8]) -> crate::mockhttp::Canned {
        crate::mockhttp::Canned::json(serde_json::json!({ "steps": [{ "type": "model_output", "content": [{ "type": "audio", "data": b64_encode(bytes) }] }] }))
    }

    fn text_reply(t: &str) -> crate::mockhttp::Canned {
        crate::mockhttp::Canned::json(serde_json::json!({ "steps": [{ "type": "model_output", "content": [{ "type": "text", "text": t }] }] }))
    }

    #[test]
    fn style_directive_is_split_off() {
        let (s, t) = split_style("[[style: cheerful, in Turkish]]\nMerhaba!");
        assert_eq!(s.as_deref(), Some("cheerful, in Turkish"));
        assert_eq!(t, "Merhaba!");
        assert_eq!(split_style("plain text"), (None, "plain text".to_string()));
        let b = tts_body_styled("m", "Merhaba", "Kore", Some("slow"));
        assert_eq!(b["input"][0]["content"][0]["annotations"][0]["style"], "slow");
        assert!(tts_body("m", "x", "Kore")["input"][0]["content"][0].get("annotations").is_none());
    }

    #[test]
    fn transcription_bodies() {
        let d = transcribe_body("gemini-transcribe-1", "audio/wav", serde_json::json!({ "data": "QQ==" }), Some("tr"));
        assert_eq!(d["generation_config"]["transcription_config"]["language_codes"][0], "tr-TR");
        assert_eq!(d["input"][0]["data"], "QQ==");
        let auto = transcribe_body("gemini-transcribe-1", "audio/wav", serde_json::json!({ "uri": "u" }), Some("auto"));
        assert!(auto["generation_config"]["transcription_config"].get("language_codes").is_none());
        assert_eq!(auto["input"][0]["uri"], "u");
        let f = transcribe_body("gemini-3.8-flash", "audio/mp3", serde_json::json!({ "data": "QQ==" }), Some("tr-TR"));
        assert_eq!(f["input"][0]["type"], "text");
        assert!(f["input"][0]["text"].as_str().unwrap().contains("Turkish"));
        assert_eq!(f["input"][1]["mime_type"], "audio/mp3");
        assert_eq!(audio_mime(b"ID3....", "x.bin"), "audio/mp3");
        assert_eq!(audio_mime(b"zzzz", "clip.m4a"), "audio/m4a");
    }

    #[tokio::test]
    async fn speech_goes_to_the_interactions_endpoint_and_returns_wav() {
        let pcm = vec![1u8, 0, 2, 0, 3, 0, 4, 0];
        let (base, seen) = crate::mockhttp::serve(vec![audio_reply(&pcm)]).await;
        let dir = tempfile::tempdir().unwrap();
        let req = MediaRequest { kind: Some(MediaKind::Speech), prompt: "[[style: say cheerfully]]\nMerhaba dünya".into(), voice: Some("Puck".into()), ..Default::default() };
        let out = provider(&base).generate("gemini-3.8-flash-tts", &req, dir.path(), CancellationToken::new()).await.unwrap();
        assert_eq!(out.len(), 1);
        let wav = std::fs::read(&out[0].path).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[44..], &pcm[..]);
        let seen = seen.lock().unwrap();
        assert!(seen[0].request_line.starts_with("POST /v1beta/interactions"));
        assert_eq!(seen[0].header("x-goog-api-key"), Some("test-key"));
        let b = seen[0].json();
        assert_eq!(b["model"], "gemini-3.8-flash-tts");
        assert_eq!(b["response_format"]["type"], "audio");
        assert_eq!(b["generation_config"]["speech_config"][0]["voice"], "Puck");
        assert_eq!(b["input"][0]["content"][0]["text"], "Merhaba dünya");
        assert_eq!(b["input"][0]["content"][0]["annotations"][0]["style"], "say cheerfully");
    }

    #[tokio::test]
    async fn dedicated_transcriber_gets_the_language_hint_and_returns_text() {
        let (base, seen) = crate::mockhttp::serve(vec![text_reply("Merhaba, bugün hava çok güzel.")]).await;
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("clip.wav");
        std::fs::write(&input, pcm_to_wav(&[0u8; 400], 16000)).unwrap();
        let req = MediaRequest { kind: Some(MediaKind::Transcription), input_path: Some(input.to_string_lossy().into()), language: Some("tr".into()), ..Default::default() };
        let out = provider(&base).generate("gemini-transcribe-1", &req, dir.path(), CancellationToken::new()).await.unwrap();
        assert_eq!(out[0].text.as_deref(), Some("Merhaba, bugün hava çok güzel."));
        let b = seen.lock().unwrap()[0].json();
        assert_eq!(b["model"], "gemini-transcribe-1");
        assert_eq!(b["generation_config"]["transcription_config"]["language_codes"][0], "tr-TR");
        assert_eq!(b["input"][0]["mime_type"], "audio/wav");
    }

    #[tokio::test]
    async fn prompted_flash_model_is_asked_for_a_verbatim_transcript() {
        let (base, seen) = crate::mockhttp::serve(vec![text_reply("  Selam  ")]).await;
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("clip.mp3");
        std::fs::write(&input, b"ID3\x03\0\0\0\0\0\0 audio").unwrap();
        let req = MediaRequest { kind: Some(MediaKind::Transcription), input_path: Some(input.to_string_lossy().into()), language: Some("tr".into()), ..Default::default() };
        let out = provider(&base).generate("gemini-3.8-flash", &req, dir.path(), CancellationToken::new()).await.unwrap();
        assert_eq!(out[0].text.as_deref(), Some("Selam"));
        let b = seen.lock().unwrap()[0].json();
        assert!(b["input"][0]["text"].as_str().unwrap().contains("no commentary"));
        assert_eq!(b["input"][1]["mime_type"], "audio/mp3");
    }

    #[tokio::test]
    async fn api_errors_are_mapped() {
        let (base, _) = crate::mockhttp::serve(vec![crate::mockhttp::Canned { status: 429, headers: vec![], body: br#"{"error":{"message":"quota"}}"#.to_vec() }]).await;
        let dir = tempfile::tempdir().unwrap();
        let req = MediaRequest { kind: Some(MediaKind::Speech), prompt: "x".into(), ..Default::default() };
        let e = provider(&base).generate("gemini-3.8-flash-tts", &req, dir.path(), CancellationToken::new()).await.unwrap_err();
        assert!(e.is_retryable(), "{e}");
    }

    #[tokio::test]
    async fn models_list_gemini_speech_and_transcription_with_30_voices() {
        let ms = provider("http://127.0.0.1:1").models().await;
        let tts: Vec<_> = ms.iter().filter(|m| m.kind == MediaKind::Speech).collect();
        assert!(tts.iter().all(|m| m.voices.len() == 30 && m.free));
        let stt: Vec<_> = ms.iter().filter(|m| m.kind == MediaKind::Transcription).map(|m| m.model.model.as_str()).collect();
        assert!(stt.contains(&"gemini-transcribe-1") && stt.contains(&"gemini-3.8-flash"));
    }

    #[test]
    fn extract() {
        let v = serde_json::json!({"steps":[{"type":"user_input"},{"type":"model_output","content":[{"type":"text"},{"type":"image","data":"QQ=="}]}]});
        assert_eq!(contents_of(&v, "image").len(), 1);
    }
}
