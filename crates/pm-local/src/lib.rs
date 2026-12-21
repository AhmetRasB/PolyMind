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
