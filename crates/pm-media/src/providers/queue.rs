//! Async job APIs: fal.ai (queue), Replicate (predictions), Runway (tasks).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use pm_types::*;
use serde_json::{json, Value};

use crate::util::*;

// ======================= fal.ai =======================

pub struct Fal {
    secrets: Arc<dyn SecretStore>,
}

impl Fal {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

pub fn fal_submit_url(model: &str) -> String {
    format!("https://queue.fal.run/{model}")
}

/// Per-model video parameter spec for fal: (allowed durations, "Ns" format, allowed aspect ratios).
struct FalVideoSpec {
    durations: &'static [u32],
    suffix_s: bool,
    ratios: &'static [&'static str],
}

fn fal_video_spec(model: &str) -> FalVideoSpec {
    if model.contains("veo3") {
        FalVideoSpec { durations: &[4, 6, 8], suffix_s: true, ratios: &["16:9", "9:16"] }
    } else if model.contains("kling-video") {
        FalVideoSpec { durations: &[3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15], suffix_s: false, ratios: &["16:9", "9:16", "1:1"] }
    } else if model.contains("/wan/") {
        FalVideoSpec { durations: &[2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15], suffix_s: false, ratios: &["16:9", "9:16", "1:1", "4:3", "3:4"] }
    } else if model.contains("hailuo") {
        FalVideoSpec { durations: &[6, 10], suffix_s: false, ratios: &[] }
    } else if model.contains("ltx-2") {
        FalVideoSpec { durations: &[6, 8, 10, 12, 14, 16, 18, 20], suffix_s: false, ratios: &["16:9", "9:16"] }
    } else {
        FalVideoSpec { durations: &[], suffix_s: false, ratios: &[] }
    }
}

fn snap_u32(v: f32, allowed: &[u32]) -> Option<u32> {
    allowed.iter().copied().min_by(|a, b| (*a as f32 - v).abs().partial_cmp(&(*b as f32 - v).abs()).unwrap_or(std::cmp::Ordering::Equal))
}

/// Nearest of the allowed "W:H" ratios.
pub fn snap_ratio(w: u32, h: u32, allowed: &[&'static str]) -> Option<&'static str> {
    let r = w as f64 / h as f64;
    allowed
        .iter()
        .copied()
        .min_by(|a, b| {
            let f = |s: &str| s.split_once(':').and_then(|(x, y)| Some(x.parse::<f64>().ok()? / y.parse::<f64>().ok()?)).unwrap_or(1.0);
            ((f(a)).ln() - r.ln()).abs().partial_cmp(&((f(b)).ln() - r.ln()).abs()).unwrap_or(std::cmp::Ordering::Equal)
        })
}

/// Endpoint id for image-to-video given a text-to-video endpoint id.
pub fn fal_i2v_endpoint(model: &str) -> String {
    if model.contains("text-to-video") {
        model.replace("text-to-video", "image-to-video")
    } else if model.ends_with("/image-to-video") {
        model.to_string()
    } else {
        format!("{model}/image-to-video")
    }
}

pub fn fal_input(model: &str, req: &MediaRequest, image: Option<String>) -> Value {
    let mut b = json!({ "prompt": req.prompt });
    match req.kind {
        Some(MediaKind::Image) => {
            if let Some((w, h)) = req.size.as_deref().and_then(parse_size) {
                b["image_size"] = json!({ "width": w, "height": h });
            }
            b["num_images"] = count(req).into();
            if let Some(s) = req.seed {
                b["seed"] = s.into();
            }
            // FLUX endpoints on fal declare no negative_prompt.
            if !model.contains("flux") {
                if let Some(n) = req.negative_prompt.as_deref().filter(|n| !n.is_empty()) {
                    b["negative_prompt"] = n.into();
                }
            }
            if model.contains("schnell") {
                b["num_inference_steps"] = 4.into();
            }
        }
        Some(MediaKind::Video) => {
            let spec = fal_video_spec(model);
            if let Some(n) = req.duration_secs.and_then(|d| snap_u32(d, spec.durations)) {
                b["duration"] = if spec.suffix_s { format!("{n}s") } else { n.to_string() }.into();
            }
            if let Some((w, h)) = req.size.as_deref().and_then(parse_size) {
                if let Some(r) = snap_ratio(w, h, spec.ratios) {
                    b["aspect_ratio"] = r.into();
                }
            }
            if let Some(s) = req.seed {
                b["seed"] = s.into();
            }
            if !spec.durations.is_empty() {
                if let Some(n) = req.negative_prompt.as_deref().filter(|n| !n.is_empty()) {
                    b["negative_prompt"] = n.into();
                }
            }
            if let Some(i) = image {
                b["image_url"] = i.into();
            }
        }
        Some(MediaKind::Music) => {
            if let Some(d) = req.duration_secs {
                b["duration"] = (d.round() as u32).into();
            }
        }
        _ => {}
    }
    b
}

/// Collect output file urls from a fal / replicate style result.
pub fn find_urls(v: &Value) -> Vec<String> {
    let mut out = vec![];
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(u) = m.get("url").and_then(|u| u.as_str()) {
                    if u.starts_with("http") || u.starts_with("data:") {
                        out.push(u.to_string());
                        return;
                    }
                }
                for (k, x) in m {
                    if matches!(k.as_str(), "images" | "image" | "video" | "videos" | "audio" | "audio_file" | "output" | "outputs" | "audios") {
                        walk(x, out);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::String(s) if s.starts_with("http") || s.starts_with("data:") => out.push(s.clone()),
            _ => {}
        }
    }
    walk(v, &mut out);
    out
}

async fn save_urls(urls: Vec<String>, hint: &str, out_dir: &Path, cancel: &CancellationToken) -> PResult<Vec<MediaAsset>> {
    if urls.is_empty() {
        return Err(ProviderError::other("job finished but returned no files"));
    }
    let mut out = vec![];
    for u in urls {
        let bytes = if let Some(rest) = u.strip_prefix("data:") {
            b64_decode(rest.split_once(',').map(|x| x.1).unwrap_or(rest))?
        } else {
            download(&u, &[], cancel).await?
        };
        out.push(save_bytes(out_dir, bytes, hint).await?);
    }
    Ok(out)
}

fn hint_for(kind: Option<MediaKind>) -> &'static str {
    match kind {
        Some(MediaKind::Video) => "mp4",
        Some(MediaKind::Image) => "png",
        _ => "mp3",
    }
}

#[async_trait::async_trait]
impl MediaProvider for Fal {
    fn id(&self) -> &str {
        "fal"
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let id = "fal";
        let v = &["1280x720", "720x1280", "1024x1024"];
        vec![
            model_info(id, "fal-ai/flux/schnell", MediaKind::Image, "FLUX.1 schnell", false).sizes(&["1024x1024", "1344x768", "768x1344"]).price("pay per use (cheap)").done(),
            model_info(id, "fal-ai/flux/dev", MediaKind::Image, "FLUX.1 dev", false).sizes(&["1024x1024", "1344x768", "768x1344"]).price("pay per use").done(),
            model_info(id, "fal-ai/flux-pro/v1.1", MediaKind::Image, "FLUX1.1 pro", false).sizes(&["1024x1024", "1344x768", "768x1344"]).price("pay per use").done(),
            model_info(id, "fal-ai/flux-2/klein/4b", MediaKind::Image, "FLUX.2 klein 4B", false).sizes(&["1024x1024", "1344x768", "768x1344"]).price("pay per use (cheap)").done(),
            model_info(id, "fal-ai/kling-video/v3/standard/text-to-video", MediaKind::Video, "Kling 3 Standard", false).sizes(v).desc("Image-to-video is used automatically when an input image is given").price("pay per use").done(),
            model_info(id, "fal-ai/wan/v2.7/text-to-video", MediaKind::Video, "Wan 2.7", false).sizes(v).price("pay per use").done(),
            model_info(id, "fal-ai/minimax/hailuo-2.3/standard/text-to-video", MediaKind::Video, "Hailuo 2.3 Standard", false).sizes(v).price("pay per use").done(),
            model_info(id, "fal-ai/ltx-2.3/text-to-video/fast", MediaKind::Video, "LTX 2.3 Fast", false).sizes(v).price("pay per use (cheap)").done(),
            model_info(id, "fal-ai/veo3.1", MediaKind::Video, "Veo 3.1", false).sizes(v).price("pay per use (premium)").done(),
            model_info(id, "fal-ai/veo3.1/fast", MediaKind::Video, "Veo 3.1 Fast", false).sizes(v).price("pay per use").done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, "fal").await?;
        let h = [("Authorization", format!("Key {key}"))];
        let (mut model, mut image) = (model.to_string(), None);
        if req.kind == Some(MediaKind::Video) && req.input_path.is_some() {
            let (b, n) = read_input(req).await?;
            image = Some(input_data_uri(&b, &n));
            model = fal_i2v_endpoint(&model);
        }
        let body = fal_input(&model, req, image);
        let sub = read_json(post_json(&fal_submit_url(&model), &h, &body, &cancel).await?, &cancel).await?;
        let status_url = sub.get("status_url").and_then(|s| s.as_str()).map(String::from);
        let result_url = sub.get("response_url").and_then(|s| s.as_str()).map(String::from);
        let rid = sub.get("request_id").and_then(|s| s.as_str()).unwrap_or("");
        // Queue URLs drop the sub-path of the endpoint id (owner/app); prefer the returned ones.
        let (status_url, result_url) = match (status_url, result_url) {
            (Some(s), Some(r)) => (s, r),
            _ => {
                let base = format!("https://queue.fal.run/{}/requests/{rid}", model.split('/').take(2).collect::<Vec<_>>().join("/"));
                (format!("{base}/status"), base)
            }
        };
        loop {
            sleep_cancel(Duration::from_secs(3), &cancel).await?;
            let s = read_json(get(&status_url, &h, &cancel).await?, &cancel).await?;
            match s.get("status").and_then(|x| x.as_str()) {
                Some("COMPLETED") => break,
                Some("FAILED") | Some("ERROR") => return Err(ProviderError::other(format!("fal job failed: {}", error_message(&s.to_string())))),
                _ => {}
            }
        }
        let r = read_json(get(&result_url, &h, &cancel).await?, &cancel).await?;
        let mut urls = find_urls(&r);
        urls.dedup();
        save_urls(urls, hint_for(req.kind), out_dir, &cancel).await
    }
}

// ======================= Replicate =======================

pub struct Replicate {
    secrets: Arc<dyn SecretStore>,
}

impl Replicate {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

pub fn replicate_url(model: &str) -> String {
    match model.split_once(':') {
        Some(_) => "https://api.replicate.com/v1/predictions".into(),
        None => format!("https://api.replicate.com/v1/models/{model}/predictions"),
    }
}

pub fn replicate_body(model: &str, req: &MediaRequest, image: Option<String>) -> Value {
    let mut input = json!({ "prompt": req.prompt });
    let name = model.split(':').next().unwrap_or(model);
    match req.kind {
        Some(MediaKind::Image) => {
            input["num_outputs"] = count(req).min(4).into();
            input["output_format"] = "png".into();
            if let Some((w, h)) = req.size.as_deref().and_then(parse_size) {
                input["aspect_ratio"] = aspect_ratio(w, h).into();
            }
            if let Some(s) = req.seed {
                input["seed"] = s.into();
            }
        }
        Some(MediaKind::Video) if name.starts_with("google/veo-3.1") => {
            input["duration"] = snap_u32(req.duration_secs.unwrap_or(6.0), &[4, 6, 8]).unwrap_or(6).into();
            if let Some((w, h)) = req.size.as_deref().and_then(parse_size) {
                input["aspect_ratio"] = if h > w { "9:16" } else { "16:9" }.into();
            }
            if let Some(s) = req.seed {
                input["seed"] = s.into();
            }
            if let Some(n) = req.negative_prompt.as_deref().filter(|n| !n.is_empty()) {
                input["negative_prompt"] = n.into();
            }
            if let Some(i) = image {
                input["image"] = i.into();
            }
        }
        Some(MediaKind::Video) if name == "minimax/video-01" => {
            // video-01 takes only prompt (+ first_frame_image); no duration field.
            if let Some(i) = image {
                input["first_frame_image"] = i.into();
            }
        }
        Some(MediaKind::Video) => {
            if let Some(d) = req.duration_secs {
                input["duration"] = (d.round() as u32).into();
            }
            if let Some(i) = image {
                input["image"] = i.into();
            }
        }
        Some(MediaKind::Music) if name == "google/lyria-2" => {
            // fixed-length clip: prompt, negative_prompt, seed only
            if let Some(n) = req.negative_prompt.as_deref().filter(|n| !n.is_empty()) {
                input["negative_prompt"] = n.into();
            }
            if let Some(s) = req.seed {
                input["seed"] = s.into();
            }
        }
        Some(MediaKind::Music) => {
            if let Some(d) = req.duration_secs {
                input["duration"] = (d.round().clamp(1.0, 190.0) as u32).into();
            }
        }
        _ => {}
    }
    match model.split_once(':') {
        Some((_, ver)) => json!({ "version": ver, "input": input }),
        None => json!({ "input": input }),
    }
}

#[async_trait::async_trait]
impl MediaProvider for Replicate {
    fn id(&self) -> &str {
        "replicate"
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let id = "replicate";
        vec![
            model_info(id, "black-forest-labs/flux-schnell", MediaKind::Image, "FLUX.1 schnell", false).sizes(&["1024x1024", "1344x768", "768x1344"]).price("pay per use (cheap)").done(),
            model_info(id, "black-forest-labs/flux-dev", MediaKind::Image, "FLUX.1 dev", false).sizes(&["1024x1024", "1344x768", "768x1344"]).price("pay per use").done(),
            model_info(id, "google/veo-3.1-fast", MediaKind::Video, "Veo 3.1 Fast", false).sizes(&["1280x720", "720x1280"]).price("pay per use").done(),
            model_info(id, "minimax/video-01", MediaKind::Video, "MiniMax Video-01 (Hailuo)", false).price("pay per use").done(),
            model_info(id, "google/lyria-2", MediaKind::Music, "Lyria 2 (music)", false).desc("Fixed-length clip").price("pay per use").done(),
            model_info(id, "stability-ai/stable-audio-2.5", MediaKind::Music, "Stable Audio 2.5", false).desc("Up to ~3 minutes").price("pay per use").done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, "replicate").await?;
        let h = [bearer(&key)];
        let image = match (req.kind, &req.input_path) {
            (Some(MediaKind::Video), Some(_)) => {
                let (b, n) = read_input(req).await?;
                Some(input_data_uri(&b, &n))
            }
            _ => None,
        };
        let body = replicate_body(model, req, image);
        let p = read_json(post_json(&replicate_url(model), &h, &body, &cancel).await?, &cancel).await?;
        let get_url = p.pointer("/urls/get").and_then(|u| u.as_str()).ok_or_else(|| ProviderError::other("Replicate returned no poll url"))?.to_string();
        let mut cur = p;
        loop {
            match cur.get("status").and_then(|s| s.as_str()) {
                Some("succeeded") => break,
                Some("failed") => return Err(ProviderError::other(format!("Replicate prediction failed: {}", cur.get("error").and_then(|e| e.as_str()).unwrap_or("unknown error")))),
                Some("canceled") => return Err(ProviderError::Cancelled),
                _ => {}
            }
            sleep_cancel(Duration::from_secs(3), &cancel).await?;
            cur = read_json(get(&get_url, &h, &cancel).await?, &cancel).await?;
        }
        let out = cur.get("output").cloned().unwrap_or(Value::Null);
        save_urls(find_urls(&json!({ "output": out })), hint_for(req.kind), out_dir, &cancel).await
    }
}

// ======================= Runway =======================

pub struct Runway {
    secrets: Arc<dyn SecretStore>,
}

impl Runway {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

const RUNWAY: &str = "https://api.dev.runwayml.com/v1";
const RUNWAY_VERSION: &str = "2024-11-06";

pub fn runway_body(model: &str, req: &MediaRequest, image: String) -> Value {
    let ratio = match req.size.as_deref().and_then(parse_size) {
        Some((w, h)) if h > w => "720:1280",
        _ => "1280:720",
    };
    json!({
        "model": model, "promptImage": image, "promptText": req.prompt, "ratio": ratio,
        "duration": if req.duration_secs.unwrap_or(5.0) > 7.0 { 10 } else { 5 }
    })
}

#[async_trait::async_trait]
impl MediaProvider for Runway {
    fn id(&self) -> &str {
        "runway"
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        vec![
            model_info("runway", "gen4_turbo", MediaKind::Video, "Runway Gen-4 Turbo (image to video)", false)
                .desc("Needs an input image")
                .sizes(&["1280x720", "720x1280"])
                .price("pay per use")
                .done(),
            model_info("runway", "gen4.5", MediaKind::Video, "Runway Gen-4.5 (image to video)", false)
                .desc("Needs an input image")
                .sizes(&["1280x720", "720x1280"])
                .price("pay per use")
                .done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        let key = require_key(&self.secrets, "runway").await?;
        if req.input_path.is_none() {
            return Err(ProviderError::bad_request("Runway models need an input image (image-to-video)"));
        }
        let (b, n) = read_input(req).await?;
        let h = [bearer(&key), ("X-Runway-Version", RUNWAY_VERSION.to_string())];
        let body = runway_body(model, req, input_data_uri(&b, &n));
        let t = read_json(post_json(&format!("{RUNWAY}/image_to_video"), &h, &body, &cancel).await?, &cancel).await?;
        let id = t.get("id").and_then(|i| i.as_str()).ok_or_else(|| ProviderError::other("Runway returned no task id"))?;
        loop {
            sleep_cancel(Duration::from_secs(5), &cancel).await?;
            let s = read_json(get(&format!("{RUNWAY}/tasks/{id}"), &h, &cancel).await?, &cancel).await?;
            match s.get("status").and_then(|x| x.as_str()) {
                Some("SUCCEEDED") => {
                    let urls = s.get("output").and_then(|o| o.as_array()).map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_default();
                    return save_urls(urls, "mp4", out_dir, &cancel).await;
                }
                Some("FAILED") | Some("CANCELLED") => {
                    return Err(ProviderError::other(format!("Runway task failed: {}", s.get("failure").and_then(|f| f.as_str()).unwrap_or("unknown"))))
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fal() {
        let req = MediaRequest { kind: Some(MediaKind::Image), prompt: "p".into(), size: Some("1024x768".into()), count: Some(2), ..Default::default() };
        let b = fal_input("fal-ai/flux/schnell", &req, None);
        assert_eq!(b["image_size"]["width"], 1024);
        assert_eq!(b["num_inference_steps"], 4);
        assert_eq!(fal_submit_url("fal-ai/flux/schnell"), "https://queue.fal.run/fal-ai/flux/schnell");
        let r = json!({"images":[{"url":"https://a/1.png"},{"url":"https://a/2.png"}], "seed": 1});
        assert_eq!(find_urls(&r).len(), 2);
        assert_eq!(find_urls(&json!({"video":{"url":"https://v/x.mp4"}})), vec!["https://v/x.mp4"]);
    }
    #[test]
    fn replicate() {
        assert_eq!(replicate_url("a/b"), "https://api.replicate.com/v1/models/a/b/predictions");
        assert_eq!(replicate_url("a/b:abc"), "https://api.replicate.com/v1/predictions");
        let req = MediaRequest { kind: Some(MediaKind::Image), prompt: "p".into(), ..Default::default() };
        assert_eq!(replicate_body("a/b:abc", &req, None)["version"], "abc");
        assert_eq!(find_urls(&json!({"output":["https://x/1.webp"]})), vec!["https://x/1.webp"]);
    }
    #[test]
    fn fal_video_shapes() {
        let req = MediaRequest { kind: Some(MediaKind::Video), prompt: "p".into(), duration_secs: Some(5.0), size: Some("1024x1024".into()), ..Default::default() };
        let b = fal_input("fal-ai/veo3.1", &req, None);
        assert_eq!(b["duration"], "4s");
        assert_eq!(b["aspect_ratio"], "16:9");
        let b = fal_input("fal-ai/minimax/hailuo-2.3/standard/text-to-video", &req, None);
        assert_eq!(b["duration"], "6");
        assert!(b.get("aspect_ratio").is_none());
        assert_eq!(fal_i2v_endpoint("fal-ai/veo3.1/fast"), "fal-ai/veo3.1/fast/image-to-video");
        assert_eq!(fal_i2v_endpoint("fal-ai/kling-video/v3/standard/text-to-video"), "fal-ai/kling-video/v3/standard/image-to-video");
        let r = replicate_body("google/veo-3.1-fast", &req, Some("data:x".into()));
        assert_eq!(r["input"]["duration"], 4);
        assert_eq!(r["input"]["image"], "data:x");
        let r = replicate_body("minimax/video-01", &req, Some("data:x".into()));
        assert!(r["input"].get("duration").is_none());
        assert_eq!(r["input"]["first_frame_image"], "data:x");
    }
    #[test]
    fn runway() {
        let req = MediaRequest { prompt: "p".into(), duration_secs: Some(10.0), size: Some("720x1280".into()), ..Default::default() };
        let b = runway_body("gen4_turbo", &req, "data:x".into());
        assert_eq!(b["ratio"], "720:1280");
        assert_eq!(b["duration"], 10);
    }
}
