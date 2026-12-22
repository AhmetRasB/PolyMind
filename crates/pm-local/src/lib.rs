//! `pm-local`: local model management for Polymind.
//!
//! * [`hardware`]: detect CPU / RAM / GPU + VRAM / free disk (Windows, macOS, Linux; no admin rights).
//! * [`catalog`] + [`recommend`]: curated model table, memory estimates, fit classification, tiers per use case.
//! * [`runtime`]: Ollama / LM Studio detection, official install commands, start, list, delete.
//! * [`pull`]: model downloads with progress (Ollama `/api/pull`, `lms get`).

pub mod catalog;
pub mod hardware;
pub mod proc;
pub mod pull;
pub mod recommend;
pub mod runtime;
pub mod tune;
pub mod whisper;

pub use catalog::{catalog, ModelEntry, UseCase, Variant};
pub use hardware::{detect as detect_hardware, GpuInfo, GpuVendor, HardwareInfo};
pub use pull::{lms_get, ollama_pull, PullProgress};
pub use recommend::{recommend, recommend_with, Options as RecommendOptions, Fit, Recommendation, RecommendationSet, Speed};
pub use runtime::{delete_model, detect_runtimes, install_plan, list_installed, run_install, start_runtime, Endpoints, InstallPlan, InstalledModel, RuntimeInfo};

/// Errors of local model operations.
#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum LocalError {
    #[error("cancelled")]
    Cancelled,
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Failed(String),
}

impl LocalError {
    /// Stable key of the known messages, so the UI can show them in the user's language
    /// (the text stays as the English fallback). `None` for text that came from the runtime itself.
    pub fn code(&self) -> Option<&'static str> {
        let m = match self {
            LocalError::Cancelled => return Some("cancelled"),
            LocalError::Invalid(m) | LocalError::Unsupported(m) | LocalError::Failed(m) => m.as_str(),
        };
        const KEYS: &[(&str, &str)] = &[
            ("invalid model name", "invalid_model_name"),
            ("unknown runtime", "unknown_runtime"),
            ("numCtx must be", "invalid_num_ctx"),
            ("this runtime has to be installed manually", "manual_install"),
            ("unknown install method", "manual_install"),
            ("LM Studio models are deleted in the LM Studio app", "lmstudio_delete_in_app"),
            ("Ollama is not installed", "ollama_not_installed"),
            ("cannot start ollama", "ollama_start_failed"),
            ("ollama serve exited early", "ollama_start_failed"),
            ("Ollama did not answer within", "ollama_start_timeout"),
            ("the `lms` CLI is not available", "lms_cli_missing"),
            ("lms server start failed", "lmstudio_start_failed"),
            ("LM Studio's server did not answer", "lmstudio_start_timeout"),
            ("cannot reach Ollama", "ollama_unreachable"),
            ("model not found", "model_not_found"),
            ("Ollama answered", "ollama_error"),
            ("Ollama sent an unreadable answer", "ollama_error"),
            ("download stalled", "download_stalled"),
            ("the download ended before", "download_incomplete"),
            ("lms get failed", "lms_get_failed"),
            ("lms get exited with code", "lms_get_failed"),
            ("cannot start ", "process_start_failed"),
        ];
        if m.contains("runs on another machine") {
            return Some("remote_runtime");
        }
        KEYS.iter().find(|(prefix, _)| m.starts_with(prefix)).map(|(_, k)| *k)
    }
}

#[cfg(test)]
mod tests {
    use super::LocalError;

    #[test]
    fn error_codes() {
        assert_eq!(LocalError::Cancelled.code(), Some("cancelled"));
        assert_eq!(LocalError::Failed("Ollama did not answer within 25 s".into()).code(), Some("ollama_start_timeout"));
        assert_eq!(LocalError::Unsupported("Ollama at 10.0.0.2 runs on another machine; start it there".into()).code(), Some("remote_runtime"));
        assert_eq!(LocalError::Failed("download stalled (no data for 300 s)".into()).code(), Some("download_stalled"));
        assert_eq!(LocalError::Failed("cannot reach Ollama at http://x: refused".into()).code(), Some("ollama_unreachable"));
        assert_eq!(LocalError::Failed("cannot start brew: not found".into()).code(), Some("process_start_failed"));
        assert_eq!(LocalError::Invalid("invalid model name: a b".into()).code(), Some("invalid_model_name"));
        assert_eq!(LocalError::Failed("pull model manifest: file does not exist".into()).code(), None);
    }
}
