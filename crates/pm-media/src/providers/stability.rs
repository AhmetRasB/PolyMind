//! Stability AI REST (v2beta stable-image).

use std::path::Path;
use std::sync::Arc;

use pm_types::*;

use crate::util::*;

pub struct Stability {
    secrets: Arc<dyn SecretStore>,
}

impl Stability {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

/// (endpoint, optional `model` form field)
pub fn endpoint(model: &str) -> (String, Option<String>) {
    let base = "https://api.stability.ai/v2beta/stable-image/generate";
    match model {
        "core" => (format!("{base}/core"), None),
        "ultra" => (format!("{base}/ultra"), None),
        m => (format!("{base}/sd3"), Some(m.to_string())),
    }
}

#[async_trait::async_trait]
impl MediaProvider for Stability {
    fn id(&self) -> &str {
        "stability"
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        let sz = &["1024x1024", "1344x768", "768x1344"];
        vec![
            model_info("stability", "core", MediaKind::Image, "Stable Image Core", false).sizes(sz).price("pay per use").done(),
            model_info("stability", "ultra", MediaKind::Image, "Stable Image Ultra", false).sizes(sz).price("pay per use").done(),
            model_info("stability", "sd3.5-large-turbo", MediaKind::Image, "SD 3.5 Large Turbo", false).sizes(sz).price("pay per use").done(),
        ]
    }

    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        if req.kind != Some(MediaKind::Image) {
            return Err(ProviderError::unsupported("Stability: image only"));
        }
        let key = require_key(&self.secrets, "stability").await?;
        let (url, m) = endpoint(model);
        let mut out = vec![];
        for i in 0..count(req) {
            let mut form = reqwest::multipart::Form::new().text("prompt", req.prompt.clone()).text("output_format", "png");
            if let Some((w, h)) = req.size.as_deref().and_then(parse_size) {
                form = form.text("aspect_ratio", aspect_ratio(w, h).to_string());
            }
            if let Some(s) = req.seed {
                form = form.text("seed", ((s + i as u64) % 4_294_967_295).to_string());
            }
            if let Some(n) = req.negative_prompt.as_deref().filter(|n| !n.is_empty()) {
                form = form.text("negative_prompt", n.to_string());
            }
            if let Some(m) = &m {
                form = form.text("model", m.clone());
            }
            let rb = client().post(&url).header("Authorization", format!("Bearer {key}")).header("Accept", "image/*").multipart(form);
            let r = send(rb, &cancel).await?;
            out.push(save_bytes(out_dir, read_bytes(r, &cancel).await?, "png").await?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eps() {
        assert!(endpoint("core").0.ends_with("/core"));
        assert_eq!(endpoint("sd3.5-large-turbo").1.as_deref(), Some("sd3.5-large-turbo"));
    }
}
