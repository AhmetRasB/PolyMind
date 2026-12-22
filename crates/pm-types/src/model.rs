use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// "provider/model", e.g. `groq/llama-3.3-70b-versatile`, `openrouter/deepseek/deepseek-r1:free`.
/// The provider id is everything before the FIRST '/'.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self { provider: provider.into(), model: model.into() }
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.provider, self.model)
    }
}

impl FromStr for ModelRef {
    type Err = String;
    /// Surrounding whitespace is ignored (a pasted " groq/llama\n" is `groq/llama`). Provider ids never contain
    /// whitespace or control characters, and model ids never contain control characters, so those are refused.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let t = s.trim();
        match t.split_once('/') {
            Some((p, m))
                if !p.is_empty()
                    && !m.is_empty()
                    && !p.chars().any(|c| c.is_whitespace() || c.is_control())
                    && !m.chars().any(char::is_control) =>
            {
                Ok(Self::new(p, m))
            }
            _ => Err(format!("invalid model ref '{}', expected provider/model", t.escape_debug())),
        }
    }
}

// Serialized as the "provider/model" string.
impl Serialize for ModelRef {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}
impl<'de> Deserialize<'de> for ModelRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    Text,
    Image,
    Audio,
    Video,
    File,
    Embedding,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub tools: bool,
    pub vision: bool,
    pub reasoning: bool,
    pub streaming: bool,
    pub json_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Pricing {
    Free,
    /// USD per million tokens.
    PerMillion { input: f64, output: f64 },
    /// Covered by a subscription the user logged into (Claude/Codex/Gemini CLI).
    Subscription,
    Local,
    Unknown,
}

impl Default for Pricing {
    fn default() -> Self {
        Pricing::Unknown
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    /// Model id as the provider knows it (without provider prefix).
    pub id: String,
    pub provider: String,
    pub display_name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub context_window: Option<u32>,
    #[serde(default)]
    pub max_output: Option<u32>,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default = "default_inputs")]
    pub input_modalities: Vec<Modality>,
    #[serde(default = "default_inputs")]
    pub output_modalities: Vec<Modality>,
    #[serde(default)]
    pub pricing: Pricing,
    /// Usable at zero cost (free tier, :free variant, local, subscription).
    #[serde(default)]
    pub free: bool,
    /// Free-form tags: "coding", "fast", "reasoning", "large-context", ...
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_inputs() -> Vec<Modality> {
    vec![Modality::Text]
}

impl ModelInfo {
    pub fn model_ref(&self) -> ModelRef {
        ModelRef::new(&self.provider, &self.id)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Any OpenAI Chat Completions compatible endpoint (NIM, Groq, OpenRouter,
    /// Cerebras, Mistral, DeepSeek, xAI, Together, GitHub Models, LM Studio...).
    OpenaiCompatible,
    Anthropic,
    /// Google Gemini native API (generativelanguage.googleapis.com).
    Gemini,
    /// Ollama native API (/api/chat, /api/tags, /api/pull).
    Ollama,
    /// Shells out to an official CLI the user is logged into
    /// (claude, codex, gemini). Uses their subscription legitimately.
    CliBridge,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    ApiKey,
    None,
    CliLogin,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderTier {
    /// Has a usable free tier / free models.
    Free,
    /// Paid API (user brings their key).
    Paid,
    /// Runs on the user's machine.
    Local,
    /// Uses an existing subscription through its official CLI.
    Subscription,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FreeTierLimits {
    pub rpm: Option<u32>,
    pub rpd: Option<u32>,
    pub tpm: Option<u32>,
    pub tpd: Option<u32>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// How a provider can be used without paying, as the catalog states it. `ProviderTier` stays the coarse grouping
/// (free / paid / local / subscription); the allowance adds the case a tier cannot express.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Allowance {
    /// A lasting free tier (or a local runtime).
    Free,
    /// A one-time or time-limited allowance. It may need a payment method at the provider. Auto skips it unless
    /// the user allows trials (`RoutingPrefs::auto_trial`).
    Trial,
    /// Needs a paid account or plan.
    Paid,
}

impl Allowance {
    /// The allowance a tier implies when the catalog does not state one.
    pub fn of_tier(tier: ProviderTier) -> Self {
        match tier {
            ProviderTier::Free | ProviderTier::Local => Allowance::Free,
            ProviderTier::Paid | ProviderTier::Subscription => Allowance::Paid,
        }
    }
}

/// Model tags the router adds so pickers can label a model (they travel in `ModelInfo::tags`).
pub mod model_label {
    /// Runs on a signed-in subscription CLI (a paid plan).
    pub const SUBSCRIPTION: &str = "subscription";
    /// Comes from a provider with a trial allowance (`Allowance::Trial`).
    pub const TRIAL: &str = "trial";
    /// An experimental CLI bridge: never used by Auto.
    pub const EXPERIMENTAL: &str = "experimental";
    /// A keyless hosted provider: anonymous limits, may change or disappear.
    pub const BEST_EFFORT: &str = "best-effort";
    /// A free model nobody has checked against the provider yet.
    pub const UNVERIFIED: &str = "unverified";
    /// Prefix of the tag that carries the date a free model was last checked: `verified:2026-12-20`.
    pub const VERIFIED_PREFIX: &str = "verified:";
}

/// Catalog fields that are not part of `ProviderConfig` (it is a shared contract built in many places, so these are
/// read from the catalog JSON next to it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogExtras {
    /// `"allowance": "free" | "trial" | "paid"`; `None` = implied by the tier.
    pub allowance: Option<Allowance>,
    /// `"experimental": true`: shown as experimental and never used by Auto.
    pub experimental: bool,
    /// `"mediaOnly": true`: only holds a key for media models.
    pub media_only: bool,
    /// Default model id -> date it was last checked (`"verified": "YYYY-MM-DD"` on a default model).
    pub verified: BTreeMap<String, String>,
}

/// Reads `CatalogExtras` per provider id from a `providers.json` text. Bad JSON gives an empty map.
pub fn catalog_extras(catalog_json: &str) -> BTreeMap<String, CatalogExtras> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(catalog_json) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for p in &list {
        let Some(id) = p.get("id").and_then(serde_json::Value::as_str) else { continue };
        let allowance = p.get("allowance").and_then(|a| serde_json::from_value::<Allowance>(a.clone()).ok());
        let verified = p
            .get("defaultModels")
            .and_then(serde_json::Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(|m| {
                        let mid = m.get("id")?.as_str()?;
                        let date = m.get("verified")?.as_str()?.trim();
                        is_iso_date(date).then(|| (mid.to_string(), date.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.insert(
            id.to_string(),
            CatalogExtras {
                allowance,
                experimental: p.get("experimental").and_then(serde_json::Value::as_bool) == Some(true),
                media_only: p.get("mediaOnly").and_then(serde_json::Value::as_bool) == Some(true),
                verified,
            },
        );
    }
    out
}

/// `YYYY-MM-DD` with plausible numbers.
fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<u32>().ok());
    matches!((num(0..4), num(5..7), num(8..10)), (Some(y), Some(m), Some(d)) if y >= 2024 && (1..=12).contains(&m) && (1..=31).contains(&d))
}

/// Static description of a provider. Built-ins come from `catalog/providers.json`;
/// users can add custom ones (any OpenAI-compatible URL).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    pub id: String,
    pub display_name: String,
    pub kind: ProviderKind,
    pub tier: ProviderTier,
    #[serde(default)]
    pub base_url: Option<String>,
    pub auth: AuthMethod,
    /// Env var checked for a key if none is stored (e.g. GROQ_API_KEY).
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub free_tier: Option<FreeTierLimits>,
    #[serde(default)]
    pub extra_headers: BTreeMap<String, String>,
    /// For CliBridge: executable name ("claude", "codex", "gemini").
    #[serde(default)]
    pub cli_command: Option<String>,
    #[serde(default)]
    pub signup_url: Option<String>,
    #[serde(default)]
    pub docs_url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Models to show even if /models listing fails or is not supported.
    #[serde(default)]
    pub default_models: Vec<ModelInfo>,
    /// Built-in from catalog (false = user-defined custom provider).
    #[serde(default)]
    pub builtin: bool,
}
