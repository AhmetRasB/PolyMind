//! The compactor: detects what a tool printed, shrinks it, stores the original, reports savings.

use std::sync::Arc;

use pm_types::ToolOutput;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{CompactConfig, TerseLevel, ToolCompaction};
use crate::html;
use crate::json as jsonc;
use crate::lines::{self, Item, Profile};
use crate::report::{SavingsMeter, SavingsReport};
use crate::search;
use crate::store::{handle_for, OriginalStore};
use crate::terse;
use crate::tokens::estimate_tokens;

/// Prefix of the one-line footer appended to every compacted output.
pub const FOOTER_PREFIX: &str = "[compact:";

/// Largest body (bytes) sent before the footer. The engine clips every tool output at 100 000 bytes;
/// a longer body would lose its footer, and with it the handle that makes the cut part recoverable.
/// Larger bodies are cut here at a line boundary instead, with a note and the footer kept.
pub const MAX_BODY_BYTES: usize = 96_000;

/// Mirrored originals older than this are deleted when a compactor is built from a config.
pub const PERSIST_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Json,
    Html,
    SearchResults,
    Listing,
    /// Command / build / test / server output.
    Log,
    /// Free text or JSON-lines.
    Text,
    /// File contents: lines are kept byte-exact, only the middle of huge files is elided.
    Verbatim,
}

impl ContentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Html => "html",
            Self::SearchResults => "search_results",
            Self::Listing => "listing",
            Self::Log => "log",
            Self::Text => "text",
            Self::Verbatim => "verbatim",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Compacted {
    /// What to send to the model (equals the input when `handle` is `None`).
    pub text: String,
    pub kind: ContentKind,
    /// `compact:<id>` when the text was rewritten; the original is in the store.
    pub handle: Option<String>,
    pub tokens_before: u64,
    pub tokens_after: u64,
}

impl Compacted {
    pub fn changed(&self) -> bool {
        self.handle.is_some()
    }
    pub fn tokens_saved(&self) -> u64 {
        self.tokens_before.saturating_sub(self.tokens_after)
    }
}

/// Is this tool's output a file's contents (must stay byte-exact where kept)?
fn is_file_read(tool: &str) -> bool {
    let t = tool.to_ascii_lowercase();
    t == "read_file" || t == "read" || t.ends_with("__read_file") || t.ends_with("__read_text_file") || t == "cat" || t == "view"
}

fn is_command(tool: &str) -> bool {
    let t = tool.to_ascii_lowercase();
    ["bash", "shell", "exec", "run", "test", "build", "terminal", "command"].iter().any(|k| t.contains(k))
}

fn detect(tool: &str, text: &str) -> ContentKind {
    if is_file_read(tool) {
        return ContentKind::Verbatim;
    }
    if jsonc::parse(text).is_some() {
        return ContentKind::Json;
    }
    if html::looks_like_html(text) {
        return ContentKind::Html;
    }
    if search::parse_hits(text).is_some() {
        return ContentKind::SearchResults;
    }
    if search::looks_like_listing(text) {
        return ContentKind::Listing;
    }
    if is_command(tool) || text.contains('\u{1b}') {
        return ContentKind::Log;
    }
    let important = text.lines().take(400).filter(|l| lines::is_important(l)).count();
    if important >= 3 {
        ContentKind::Log
    } else {
        ContentKind::Text
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Cut a body longer than [`MAX_BODY_BYTES`] to its head (about two thirds) and tail, at line breaks
/// where possible, with a note in between. `exact` = the body is the original itself, so the note can
/// name the original lines that were left out. `None` when the body already fits.
pub(crate) fn cut_body(body: &str, exact: bool) -> Option<String> {
    if body.len() <= MAX_BODY_BYTES {
        return None;
    }
    let room = MAX_BODY_BYTES - 240; // the note
    let head_max = room * 2 / 3;
    let tail_max = room - head_max;
    let mut h = floor_boundary(body, head_max);
    if let Some(nl) = body[..h].rfind('\n') {
        if nl >= h / 2 {
            h = nl;
        }
    }
    let mut t = ceil_boundary(body, body.len() - tail_max);
    if let Some(nl) = body[t..].find('\n') {
        if nl < tail_max / 2 {
            t += nl + 1;
        }
    }
    let (head, tail) = (&body[..h], &body[t..]);
    let left_out = t - h;
    let note = if exact {
        let head_aligned = body.as_bytes().get(h) == Some(&b'\n');
        let tail_aligned = body.as_bytes()[t - 1] == b'\n';
        let a = head.matches('\n').count() + 1 + usize::from(head_aligned);
        let first_tail = body[..t].matches('\n').count() + 1;
        let b = if tail_aligned { first_tail - 1 } else { first_tail };
        format!("… original lines {a}-{b} not shown ({left_out} bytes); recover_output start={a} end={b} …")
    } else {
        format!("… {left_out} bytes not shown here; the full original is kept: recover_output with grep, or start/end …")
    };
    Some(format!("{head}\n{note}\n{tail}"))
}

pub struct Compactor {
    pub(crate) store: Arc<OriginalStore>,
    pub(crate) meter: Arc<SavingsMeter>,
}

impl Compactor {
    pub fn new(store: Arc<OriginalStore>) -> Arc<Self> {
        Arc::new(Self { store, meter: Arc::new(SavingsMeter::default()) })
    }

    /// Memory-only store sized from the config (and mirrored to `persistDir` when set). Mirrored
    /// originals older than [`PERSIST_MAX_AGE`] are pruned on a background thread, so the directory
    /// does not grow without bound.
    pub fn from_config(cfg: &CompactConfig) -> Arc<Self> {
        let dir = cfg.persist_dir.as_ref().map(std::path::PathBuf::from);
        if let Some(d) = dir.clone() {
            let _ = std::thread::Builder::new().name("pm-compact-prune".into()).spawn(move || OriginalStore::prune_dir(&d, PERSIST_MAX_AGE));
        }
        Self::new(OriginalStore::new(cfg.store_max_bytes, dir))
    }

    pub fn store(&self) -> &Arc<OriginalStore> {
        &self.store
    }
    pub fn meter(&self) -> &Arc<SavingsMeter> {
        &self.meter
    }
    /// Snapshot for the usage page.
    pub fn report(&self) -> SavingsReport {
        self.meter.snapshot()
    }

    // ---- terse answers -------------------------------------------------------------------------

    /// The terse-mode fragment to append to the system prompt (`None` = off). `user_sample` is the
    /// user's latest message; it selects Turkish vs English when the language is `auto`.
    pub fn terse_fragment(&self, cfg: &CompactConfig, user_sample: &str) -> Option<&'static str> {
        if cfg.terse == TerseLevel::Off {
            return None;
        }
        terse::terse_fragment_for(cfg.terse, cfg.terse_lang, user_sample)
    }

    /// `system` + the terse fragment (appended last so the static prefix stays cache-friendly).
    pub fn system_with_terse(&self, cfg: &CompactConfig, system: &str, user_sample: &str) -> String {
        match self.terse_fragment(cfg, user_sample) {
            Some(f) => format!("{system}\n\n{f}"),
            None => system.to_string(),
        }
    }

    // ---- tool output ---------------------------------------------------------------------------

    /// Compact one tool output. Fail-closed: if the rewrite is not clearly smaller, or the config
    /// forbids it, the input comes back unchanged with `handle == None`.
    pub fn compact_text(&self, cfg: &CompactConfig, tool: &str, text: &str) -> Compacted {
        self.compact_with(cfg, tool, text, cfg.tool_compaction, cfg.max_output_tokens)
    }

    pub(crate) fn compact_with(&self, cfg: &CompactConfig, tool: &str, text: &str, mode: ToolCompaction, max_tokens: u64) -> Compacted {
        let before = estimate_tokens(text);
        let pass = |kind| Compacted { text: text.to_string(), kind, handle: None, tokens_before: before, tokens_after: before };
        if mode == ToolCompaction::Off || cfg.skip_tools.iter().any(|t| t == tool) || before < cfg.min_output_tokens {
            return pass(ContentKind::Text);
        }
        if text.starts_with(FOOTER_PREFIX) || text.contains("\n[compact:") {
            return pass(ContentKind::Text); // already compacted
        }
        let kind = detect(tool, text);
        let full = mode == ToolCompaction::Full;
        let body = match kind {
            ContentKind::Verbatim => {
                if !full {
                    // lite never edits file contents; only a body the engine would clip anyway is cut (below)
                    if text.len() <= MAX_BODY_BYTES {
                        return pass(kind);
                    }
                    text.to_string()
                } else {
                let items: Vec<Item> = text
                    .split('\n')
                    .enumerate()
                    .map(|(i, l)| Item { no: i + 1, to: i + 1, text: l.to_string(), marker: false })
                    .collect();
                lines::render(&lines::budget(items, max_tokens.saturating_mul(2), Profile::TEXT))
                }
            }
            ContentKind::Json => match jsonc::parse(text) {
                Some(v) => jsonc::compact(text, &v, full, max_tokens),
                None => return pass(kind),
            },
            // extracted text lines are not the original's lines: markers must not cite numbers
            ContentKind::Html => lines::compact_lines(&html::to_text(text), full, max_tokens, Profile::TEXT.unnumbered()),
            ContentKind::SearchResults => match search::parse_hits(text) {
                Some((other, hits)) => search::compact_hits(&other, &hits, full, max_tokens),
                None => return pass(kind),
            },
            ContentKind::Listing => search::compact_listing(text, full),
            ContentKind::Log => lines::compact_lines(text, full, max_tokens, Profile::LOG),
            ContentKind::Text => lines::compact_lines(text, full, max_tokens, Profile::TEXT),
        };
        // second pass: a search/listing/html rewrite can still exceed the budget. Logs and text already
        // enforce the budget with exact line numbers, file contents must stay byte-exact and JSON must
        // stay valid, so only the regrouped kinds get it, with plain (unnumbered) markers since the
        // body's lines are not the original's.
        let regrouped = matches!(kind, ContentKind::Html | ContentKind::SearchResults | ContentKind::Listing);
        let body = if full && regrouped && estimate_tokens(&body) > max_tokens.saturating_mul(2) {
            lines::compact_lines(&body, true, max_tokens, Profile::TEXT.unnumbered())
        } else {
            body
        };
        // a body over the engine's clip limit is cut here, keeping the footer (and so the handle)
        let (body, cut) = match cut_body(&body, body == text) {
            Some(b) => (b, true),
            None => (body, false),
        };
        let body_tokens = estimate_tokens(&body);
        let footer_est = 28;
        let after = body_tokens + footer_est;
        let saved = before.saturating_sub(after);
        // a cut body skips the savings thresholds: sending it as it was would lose the end without a handle
        let too_small = saved < cfg.min_savings_tokens || (saved as f32) < cfg.min_savings_ratio * before as f32;
        if after >= before || (too_small && !cut) || body == text {
            return pass(kind);
        }
        let id = self.store.put(text);
        let handle = handle_for(&id);
        let footer = format!("{FOOTER_PREFIX}{id} · ~{before}→~{} tok · full original: recover_output {{\"id\":\"{handle}\",\"start\":N,\"end\":M,\"grep\":\"re\"}}]", body_tokens);
        let out = format!("{body}\n{footer}");
        let tokens_after = estimate_tokens(&out);
        Compacted { text: out, kind, handle: Some(handle), tokens_before: before, tokens_after }
    }

    /// Compact a [`ToolOutput`] (creation-time wiring). Adds `metadata.compact` for the UI and keeps
    /// existing metadata. Errors are compacted like any other output.
    pub fn compact_tool_output(&self, cfg: &CompactConfig, tool: &str, out: ToolOutput) -> ToolOutput {
        let c = self.compact_text(cfg, tool, &out.content);
        if !c.changed() {
            return out;
        }
        self.meter.record(c.kind.as_str(), c.tokens_before, c.tokens_after);
        let info = json!({ "handle": c.handle, "kind": c.kind.as_str(), "tokensBefore": c.tokens_before, "tokensAfter": c.tokens_after });
        let mut meta = match out.metadata {
            Some(serde_json::Value::Object(m)) => m,
            Some(other) => {
                let mut m = serde_json::Map::new();
                m.insert("tool".into(), other);
                m
            }
            None => serde_json::Map::new(),
        };
        meta.insert("compact".into(), info);
        ToolOutput { content: c.text, is_error: out.is_error, metadata: Some(serde_json::Value::Object(meta)) }
    }
}
