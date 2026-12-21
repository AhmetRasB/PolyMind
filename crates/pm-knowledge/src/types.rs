//! Public data types.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: String,
    /// `None` = personal (global) memory.
    pub project_id: Option<String>,
    pub content: String,
    pub tags: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub description: String,
    pub created_at: i64,
    pub document_count: u32,
    pub chunk_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub id: String,
    pub collection_id: String,
    /// Absolute file path, or `text:<name>` for pasted text.
    pub path: String,
    pub title: String,
    pub size: u64,
    pub mtime: i64,
    pub chunk_count: u32,
    pub indexed_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeHit {
    /// Citation label without brackets, e.g. `K1`.
    pub label: String,
    pub chunk_id: i64,
    pub document_id: String,
    pub collection: String,
    pub path: String,
    pub title: String,
    pub start_line: u32,
    pub end_line: u32,
    pub start_char: u32,
    pub end_char: u32,
    pub page: Option<u32>,
    pub text: String,
    /// Fused (reciprocal-rank) score; only meaningful for ordering.
    pub score: f32,
    pub from_keyword: bool,
    pub from_vector: bool,
}

impl KnowledgeHit {
    /// Human readable source location, e.g. `docs/a.md lines 10-24` or `a.pdf p.3`.
    pub fn location(&self) -> String {
        match self.page {
            Some(p) => format!("{} p.{} (chars {}-{})", self.path, p, self.start_char, self.end_char),
            None => format!("{} lines {}-{} (chars {}-{})", self.path, self.start_line, self.end_line, self.start_char, self.end_char),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestReport {
    pub collection: String,
    pub files_seen: u32,
    pub added: u32,
    pub updated: u32,
    pub unchanged: u32,
    pub removed: u32,
    pub chunks_written: u32,
    /// Files whose chunks were stored without vectors because embedding failed.
    pub embed_failures: u32,
    pub skipped: Vec<SkippedFile>,
    pub cancelled: bool,
}

#[derive(Clone)]
pub struct IngestOptions {
    /// Target chunk size in characters.
    pub chunk_chars: usize,
    pub overlap_chars: usize,
    /// Files larger than this are skipped.
    pub max_file_bytes: u64,
    /// Max files per ingest call (safety valve for huge folders).
    pub max_files: usize,
    /// Re-index even if mtime/hash are unchanged.
    pub force: bool,
    /// Honour .gitignore / hidden-file rules while walking folders.
    pub respect_ignore: bool,
    pub cancel: Option<pm_types::CancellationToken>,
}

impl Default for IngestOptions {
    fn default() -> Self {
        Self {
            chunk_chars: 1200,
            overlap_chars: 200,
            max_file_bytes: 25 * 1024 * 1024,
            max_files: 5000,
            force: false,
            respect_ignore: true,
            cancel: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOptions {
    /// Collection ids or names; empty = all collections.
    #[serde(default)]
    pub collections: Vec<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Max chunks from the same document.
    #[serde(default = "default_per_doc")]
    pub per_document: usize,
}
fn default_limit() -> usize {
    6
}
fn default_per_doc() -> usize {
    3
}
impl Default for SearchOptions {
    fn default() -> Self {
        Self { collections: Vec::new(), limit: 6, per_document: 3 }
    }
}
