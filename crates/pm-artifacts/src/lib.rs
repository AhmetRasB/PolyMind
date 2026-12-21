//! Artifact studio: render real office documents from structured JSON specs.
//!
//! The model writes a spec (`DocumentSpec`, `WorkbookSpec`, `PresentationSpec`, ...), Rust renders
//! DOCX / XLSX / PPTX / PDF / ICS / EML. See `README.md` for the specs and examples.

pub mod docx;
pub mod eml;
pub mod ics;
pub mod markdown;
pub mod pdf;
pub mod pptx;
pub mod spec;
pub mod tools;
pub mod util;
pub mod xlsx;

pub use spec::*;
pub use tools::{artifact_tools, ArtifactTools};

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ArtifactError {
    #[error("invalid spec: {0}")]
    Invalid(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("render error: {0}")]
    Render(String),
}

pub type Result<T> = std::result::Result<T, ArtifactError>;

/// Rendering options.
#[derive(Debug, Clone, Default)]
pub struct RenderOptions {
    /// Directory image / attachment `path`s are resolved against (and may not escape).
    /// `None` rejects path-based sources (base64 only).
    pub base_dir: Option<PathBuf>,
}

impl RenderOptions {
    pub fn with_base(dir: impl Into<PathBuf>) -> Self {
        Self { base_dir: Some(dir.into()) }
    }
}

/// Document produced by a renderer.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub bytes: Vec<u8>,
    /// File extension without dot.
    pub ext: &'static str,
    /// One-line human summary (counts of pages / sheets / slides ...).
    pub summary: String,
}
