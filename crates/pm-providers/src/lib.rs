//! Provider implementations for Polymind.
//!
//! - `openai_compat`: any OpenAI Chat Completions compatible endpoint
//! - `anthropic`: Anthropic Messages API (prompt caching, extended thinking)
//! - `gemini`: Google Gemini native API
//! - `ollama`: Ollama native API (+ model pull)
//! - `cli_bridge`: official CLIs the user is logged into (claude, codex, gemini);
//!   codex goes through `codex app-server` (see `codex_app`)
//!
//! Stream contract: every stream ends with exactly one `Done`. On a mid-stream
//! failure the stream yields one `Err` and ends (no `Done`).

pub mod anthropic;
pub mod cli_bridge;
pub mod cli_path;
pub mod codex_app;
pub mod gemini;
pub mod http;
pub mod models;
pub mod ollama;
pub mod openai_compat;
pub mod sse;
pub mod stream;

use std::sync::Arc;

use pm_types::{Provider, ProviderConfig, ProviderFactory, ProviderKind};

pub use cli_bridge::{detect_cli, CliInfo};
pub use ollama::ollama_pull;

/// Factory dispatching on `cfg.kind`.
pub struct DefaultProviderFactory;

impl ProviderFactory for DefaultProviderFactory {
    fn build(&self, cfg: &ProviderConfig, api_key: Option<String>) -> Arc<dyn Provider> {
        build_provider(cfg, api_key)
    }
}

pub fn build_provider(cfg: &ProviderConfig, api_key: Option<String>) -> Arc<dyn Provider> {
    let cfg = cfg.clone();
    match cfg.kind {
        ProviderKind::OpenaiCompatible => openai_compat::OpenAiCompatProvider::new(cfg, api_key),
        ProviderKind::Anthropic => anthropic::AnthropicProvider::new(cfg, api_key),
        ProviderKind::Gemini => gemini::GeminiProvider::new(cfg, api_key),
        ProviderKind::Ollama => ollama::OllamaProvider::new(cfg, api_key),
        ProviderKind::CliBridge => cli_bridge::CliBridgeProvider::new(cfg),
    }
}
