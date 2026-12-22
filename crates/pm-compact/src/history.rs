//! Conversation compaction: prepare the history for ONE request.
//!
//! Call it on the history copy that is about to be sent (after `build_history`); never persist the
//! result. Persisted messages keep the full outputs, so the UI is unchanged and every handle can be
//! re-created from the session itself after a restart. The rewrite is deterministic, so the
//! provider-side prompt cache keeps matching from turn to turn.

use std::collections::HashMap;

use pm_types::{ContentPart, Message, Role};

use crate::config::{CompactConfig, ToolCompaction};
use crate::engine::{Compactor, FOOTER_PREFIX};
use crate::store::fnv64;
use crate::tokens::estimate_tokens;

/// Extract the id of an existing footer (`[compact:<id> · ...]`).
fn footer_id(text: &str) -> Option<String> {
    let i = text.rfind(FOOTER_PREFIX)?;
    let rest = &text[i + FOOTER_PREFIX.len()..];
    let id: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    (id.len() >= 8).then_some(id)
}

impl Compactor {
    /// Returns the history to send: tool results of the most recent `historyKeepRecentTurns`
    /// assistant turns get the normal per-output budget, older ones the smaller `historyOutputTokens`
    /// budget, and identical old outputs are folded into a back-reference.
    pub fn prepare_history(&self, cfg: &CompactConfig, history: Vec<Message>) -> Vec<Message> {
        self.prepare_history_inner(cfg, history, 0)
    }

    fn prepare_history_inner(&self, cfg: &CompactConfig, history: Vec<Message>, terse_tokens: u64) -> Vec<Message> {
        if cfg.tool_compaction == ToolCompaction::Off && !cfg.history_compaction {
            self.meter.record_request(terse_tokens); // still one request prepared (terse-only config)
            return history;
        }
        // boundary: index of the first message of the recent window
        let mut seen = 0usize;
        let mut boundary = 0usize;
        for (i, m) in history.iter().enumerate().rev() {
            if m.role == Role::Assistant {
                seen += 1;
                if seen >= cfg.history_keep_recent_turns.max(1) {
                    boundary = i;
                    break;
                }
            }
        }
        // call id -> tool name
        let mut names: HashMap<String, String> = HashMap::new();
        for m in &history {
            for p in &m.parts {
                if let ContentPart::ToolCall { id, name, .. } = p {
                    names.insert(id.clone(), name.clone());
                }
            }
        }
        let mut first_seen: HashMap<(u64, usize), String> = HashMap::new();
        let mut out = Vec::with_capacity(history.len());
        for (i, mut m) in history.into_iter().enumerate() {
            let old = i < boundary;
            for p in m.parts.iter_mut() {
                let ContentPart::ToolResult { call_id, name, content, .. } = p else { continue };
                let tool = if name.is_empty() { names.get(call_id.as_str()).cloned().unwrap_or_default() } else { name.clone() };
                if cfg.skip_tools.contains(&tool) {
                    continue;
                }
                let before = estimate_tokens(content);
                // 1. old identical output -> back-reference
                if old && cfg.history_compaction && before >= 150 && !content.starts_with("[same output") {
                    let key = (fnv64(content.as_bytes(), 0), content.len());
                    if let Some(first) = first_seen.get(&key) {
                        let text = format!("[same output as tool call {first} above; omitted]");
                        self.meter.record("repeat", before, estimate_tokens(&text));
                        *content = text;
                        continue;
                    }
                    first_seen.insert(key, call_id.clone());
                }
                // 2. compact (older outputs with the smaller budget, always in full mode)
                let (mode, budget) = if old && cfg.history_compaction {
                    (ToolCompaction::Full, cfg.history_output_tokens.max(80))
                } else {
                    (cfg.tool_compaction, cfg.max_output_tokens)
                };
                if mode == ToolCompaction::Off {
                    continue;
                }
                // an output that already carries a footer is re-derived from its stored original (memory, or
                // the mirror on disk for handles from before a restart)
                let original: Option<String> = footer_id(content).and_then(|id| self.store.get_or_load(&id)).map(|s| s.to_string());
                let src: &str = match &original {
                    Some(o) => o,
                    None if footer_id(content).is_some() => continue, // original gone: leave as is
                    None => content,
                };
                let c = self.compact_with(cfg, &tool, src, mode, budget);
                if c.changed() && c.tokens_after < before {
                    self.meter.record(c.kind.as_str(), before, c.tokens_after);
                    *content = c.text;
                }
            }
            out.push(m);
        }
        self.meter.record_request(terse_tokens);
        out
    }

    /// Like [`prepare_history`] but also reports the per-request terse overhead so the usage page can
    /// net it out. `terse` is the fragment that was appended to the system prompt, if any.
    pub fn prepare_request_history(&self, cfg: &CompactConfig, history: Vec<Message>, terse: Option<&str>) -> Vec<Message> {
        // one request = one `record_request` (the terse cost rides along with it)
        self.prepare_history_inner(cfg, history, terse.map(estimate_tokens).unwrap_or(0))
    }
}
