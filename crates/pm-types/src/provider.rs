use std::pin::Pin;

use futures::Stream;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::ProviderError;
use crate::message::Message;
use crate::model::{ModelInfo, ProviderConfig};
use crate::tool::ToolSpec;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatRequest {
    /// Provider-local model id (no provider prefix).
    pub model: String,
    #[serde(default)]
    pub system: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub top_p: Option<f32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub reasoning: Option<ReasoningEffort>,
    #[serde(default)]
    pub stop: Vec<String>,
    /// Ask for a JSON object response when supported.
    #[serde(default)]
    pub json_mode: bool,
}

/// Missing counts read as 0, so a partial usage object (older rows, a provider that only reports output) loads.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
}

impl Usage {
    pub fn add(&mut self, o: &Usage) {
        // Saturating: counts come from provider responses, a bogus huge value must not panic (debug) or wrap.
        self.input_tokens = self.input_tokens.saturating_add(o.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(o.output_tokens);
        self.cached_input_tokens = self.cached_input_tokens.saturating_add(o.cached_input_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(o.reasoning_tokens);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    StopSequence,
    Cancelled,
    Error,
}

/// One streamed event from a provider. Providers must emit, per tool call:
/// `ToolCallStart` -> zero or more `ToolCallDelta` -> `ToolCallEnd` (with the
/// fully parsed arguments). `Done` is always last.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum StreamEvent {
    TextDelta { text: String },
    ThinkingDelta { text: String, #[serde(default)] signature: Option<String> },
    ToolCallStart { id: String, name: String },
    ToolCallDelta { id: String, arguments_delta: String },
    ToolCallEnd { id: String, name: String, arguments: serde_json::Value },
    Usage { usage: Usage },
    Done { stop_reason: StopReason },
}

pub type ChatStream = Pin<Box<dyn Stream<Item = Result<StreamEvent, ProviderError>> + Send>>;

/// A configured, authenticated connection to ONE provider with ONE credential.
/// Implementations live in `pm-providers`.
#[async_trait::async_trait]
pub trait Provider: Send + Sync {
    fn config(&self) -> &ProviderConfig;
    fn id(&self) -> &str {
        &self.config().id
    }
    /// Models this provider currently offers (live listing, falling back to
    /// `config().default_models`).
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError>;
    /// Start a streamed chat completion. Must honour `cancel`.
    async fn chat_stream(&self, req: ChatRequest, cancel: CancellationToken) -> Result<ChatStream, ProviderError>;
    /// Cheap credential/connectivity check.
    async fn health(&self) -> Result<(), ProviderError> {
        self.list_models().await.map(|_| ())
    }
}

/// Secret storage (OS keychain in production). Keys are addressed by
/// provider id + key label so a provider can have several keys (BYOK pool).
#[async_trait::async_trait]
pub trait SecretStore: Send + Sync {
    async fn get(&self, provider_id: &str, label: &str) -> Option<String>;
    async fn set(&self, provider_id: &str, label: &str, secret: &str) -> Result<(), String>;
    async fn delete(&self, provider_id: &str, label: &str) -> Result<(), String>;
}

/// Builds a `Provider` for a config + credential. Implemented by
/// `pm-providers::DefaultProviderFactory`; consumed by `pm-router`.
pub trait ProviderFactory: Send + Sync {
    fn build(&self, cfg: &ProviderConfig, api_key: Option<String>) -> std::sync::Arc<dyn Provider>;
}
