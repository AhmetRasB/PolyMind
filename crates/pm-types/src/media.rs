//! Media generation contract (image / video / speech / transcription / music),
//! with multi-model selection: one request can fan out to several models.

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::ProviderError;
use crate::model::ModelRef;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    /// Text-to-speech.
    Speech,
    /// Speech-to-text.
    Transcription,
    Music,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaModelInfo {
    pub model: ModelRef,
    pub kind: MediaKind,
    pub display_name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub free: bool,
    /// Needs an API key that is not configured yet.
    #[serde(default)]
    pub needs_key: bool,
    #[serde(default)]
    pub local: bool,
    /// For speech: available voices.
    #[serde(default)]
    pub voices: Vec<String>,
    /// e.g. ["1024x1024","1792x1024"] / ["5s","10s"].
    #[serde(default)]
    pub sizes: Vec<String>,
    #[serde(default)]
    pub price_hint: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaRequest {
    pub kind: Option<MediaKind>,
    /// Prompt (image/video/music) or text to speak (speech).
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub negative_prompt: Option<String>,
    /// Fan out to all of these models (multi-select).
    pub models: Vec<ModelRef>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub duration_secs: Option<f32>,
    #[serde(default)]
    pub seed: Option<u64>,
    /// Input file for image-to-video, image edit, or transcription audio.
    #[serde(default)]
    pub input_path: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaJobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaAsset {
    /// Absolute local path of the saved file.
    pub path: String,
    pub mime: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub duration_secs: Option<f32>,
    /// Transcription text.
    #[serde(default)]
    pub text: Option<String>,
}

/// One job per (request x model).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaJob {
    pub id: String,
    pub batch_id: String,
    pub kind: MediaKind,
    pub model: ModelRef,
    pub prompt: String,
    pub status: MediaJobStatus,
    #[serde(default)]
    pub progress: Option<f32>,
    #[serde(default)]
    pub assets: Vec<MediaAsset>,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: i64,
    #[serde(default)]
    pub finished_at: Option<i64>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

/// One media backend (Pollinations, Gemini/Imagen, HF Inference, Cloudflare,
/// Together, fal, Replicate, OpenAI, ElevenLabs, Edge TTS, local whisper...).
#[async_trait::async_trait]
pub trait MediaProvider: Send + Sync {
    fn id(&self) -> &str;
    async fn models(&self) -> Vec<MediaModelInfo>;
    /// Run one generation for one model. Implementations save outputs under
    /// `out_dir` and return the assets.
    async fn generate(
        &self,
        model: &str,
        req: &MediaRequest,
        out_dir: &std::path::Path,
        cancel: CancellationToken,
    ) -> Result<Vec<MediaAsset>, ProviderError>;
}
