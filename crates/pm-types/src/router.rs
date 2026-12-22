//! Routing contract (OpenRouter-style provider routing, presets, fallbacks).

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::ProviderError;
use crate::model::{ModelInfo, ModelRef, ProviderConfig};
use crate::provider::{ChatRequest, ChatStream};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RouteSort {
    /// Prefer zero-cost candidates (free tiers, local, subscriptions), then cheapest.
    #[default]
    FreeFirst,
    Price,
    /// Highest measured tokens/sec.
    Throughput,
    /// Lowest measured time-to-first-token.
    Latency,
    /// Highest quality tier from catalog tags.
    Quality,
}

/// OpenRouter-like `provider` routing preferences.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutingPrefs {
    #[serde(default)]
    pub sort: RouteSort,
    /// Provider ids tried first, in order.
    #[serde(default)]
    pub order: Vec<String>,
    /// Only these providers (empty = all).
    #[serde(default)]
    pub only: Vec<String>,
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default = "yes")]
    pub allow_fallbacks: bool,
    /// Skip candidates that don't support tools/vision required by the request.
    #[serde(default = "yes")]
    pub require_capabilities: bool,
    /// Max USD per million tokens (input, output).
    #[serde(default)]
    pub max_price_input: Option<f64>,
    #[serde(default)]
    pub max_price_output: Option<f64>,
    /// Only use zero-cost candidates.
    #[serde(default)]
    pub free_only: bool,
    /// Auto may also use models of signed-in subscription CLIs (Claude, Codex, Gemini). Off by default: they run on
    /// a paid plan, so Auto only uses them when the user turns this on (or asks for the `subscription` tag).
    #[serde(default)]
    pub auto_subscriptions: bool,
    /// Auto may also use providers with a trial allowance (one-time or time-limited; it may need a payment method at
    /// the provider). Off by default.
    #[serde(default)]
    pub auto_trial: bool,
}

fn yes() -> bool {
    true
}

impl Default for RoutingPrefs {
    fn default() -> Self {
        Self {
            sort: RouteSort::default(),
            order: vec![],
            only: vec![],
            ignore: vec![],
            allow_fallbacks: true,
            require_capabilities: true,
            max_price_input: None,
            max_price_output: None,
            free_only: false,
            auto_subscriptions: false,
            auto_trial: false,
        }
    }
}

/// What the caller wants to talk to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum RouteTarget {
    /// A concrete model; router may still rotate keys and (if allowed) fall back.
    Model { model: ModelRef, #[serde(default)] fallbacks: Vec<ModelRef> },
    /// Router chooses (like `openrouter/auto` / `openrouter/free`).
    Auto { #[serde(default)] tags: Vec<String> },
    /// A saved preset (`@preset/slug`).
    Preset { slug: String },
}

/// Named, versioned routing config (OpenRouter presets).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Primary model followed by fallbacks.
    pub models: Vec<ModelRef>,
    #[serde(default)]
    pub routing: RoutingPrefs,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub version: u32,
    pub updated_at: i64,
}

/// A credential in a provider's BYOK pool.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub provider_id: String,
    pub label: String,
    /// Masked, e.g. "gsk_…a91f".
    pub masked: String,
    /// Lower = tried first.
    pub priority: i32,
    pub enabled: bool,
    #[serde(default)]
    pub cooldown_until: Option<i64>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderHealth {
    Unknown,
    Ok,
    NoKey,
    AuthError,
    RateLimited,
    Down,
    NotInstalled,
}

/// Rolling performance stats measured locally per model+provider.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelStats {
    pub model: Option<ModelRef>,
    pub requests: u64,
    pub errors: u64,
    pub p50_ttft_ms: Option<u64>,
    pub p90_ttft_ms: Option<u64>,
    pub p50_tokens_per_sec: Option<f64>,
    pub last_used: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub config: ProviderConfig,
    pub enabled: bool,
    pub health: ProviderHealth,
    pub keys: Vec<KeyInfo>,
    pub model_count: usize,
    #[serde(default)]
    pub requests_today: u64,
    #[serde(default)]
    pub tokens_today: u64,
    #[serde(default)]
    pub last_error: Option<String>,
}

/// The single entry point every caller (engine, gateway, media) uses to
/// talk to models. Implemented in `pm-router`.
#[async_trait::async_trait]
pub trait ModelRouter: Send + Sync {
    /// Resolve the target, pick a candidate, open the stream. On a fallback-able
    /// error before the first event, transparently tries the next candidate.
    /// Returns the model actually used.
    async fn chat_stream(
        &self,
        target: &RouteTarget,
        prefs: &RoutingPrefs,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<(ModelRef, ChatStream), ProviderError>;

    /// All models across enabled providers (cached; see `refresh`).
    async fn list_models(&self) -> Vec<ModelInfo>;
    async fn get_model(&self, m: &ModelRef) -> Option<ModelInfo>;
    /// Re-query providers for their model lists.
    async fn refresh(&self) -> Result<(), ProviderError>;

    /// The model `target` would try first right now for a request that needs tools when `tools` is set, so a caller
    /// can size the request for that model's window (S1-58). `None` = the router cannot tell (the default); callers
    /// then assume the largest window the target allows.
    async fn first_candidate(&self, target: &RouteTarget, prefs: &RoutingPrefs, tools: bool) -> Option<ModelRef> {
        let _ = (target, prefs, tools);
        None
    }
}
