//! `recover_output`: the tool that hands a compacted output back, in full or in part.

use std::sync::Arc;

use async_trait::async_trait;
use pm_types::{RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use regex::RegexBuilder;
use serde_json::{json, Value};

use crate::engine::Compactor;
use crate::store::parse_handle;
use crate::tokens::estimate_tokens;

pub const RECOVER_TOOL_NAME: &str = "recover_output";
const DEFAULT_MAX_CHARS: usize = 200_000;
const HARD_MAX_CHARS: usize = 1_000_000;

pub struct RecoverOutputTool {
    pub(crate) compactor: Arc<Compactor>,
}

impl Compactor {
    /// The tool to register next to the built-ins (read-only, no side effects).
    pub fn recover_tool(self: &Arc<Self>) -> Arc<dyn Tool> {
        Arc::new(RecoverOutputTool { compactor: self.clone() })
    }
}

/// Slice of the original: `start..=end` are 1-based line numbers of the ORIGINAL output.
pub fn slice_lines(original: &str, start: Option<usize>, end: Option<usize>) -> (String, usize, usize, usize) {
    let lines: Vec<&str> = original.split('\n').collect();
    let total = lines.len();
    let s = start.unwrap_or(1).clamp(1, total);
    let e = end.unwrap_or(total).clamp(s, total);
    (lines[s - 1..e].join("\n"), s, e, total)
}

#[async_trait]
impl Tool for RecoverOutputTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: RECOVER_TOOL_NAME.into(),
            description: "Return the original, uncompacted text of a tool output that was shortened (marked `[compact:<id> ...]`). \
                Give `id` (e.g. `compact:1a2b3c4d5e6f7a8b`). Optionally `start`/`end` (1-based line numbers of the ORIGINAL, as shown in \
                `lines a-b` markers) or `grep` (regex; returns matching original lines with numbers, `context` extra lines around). Prefer a \
                range or grep over the full text."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Handle from the footer, `compact:<id>`"},
                    "start": {"type": "integer", "minimum": 1, "description": "First original line to return"},
                    "end": {"type": "integer", "minimum": 1, "description": "Last original line to return (inclusive)"},
                    "grep": {"type": "string", "description": "Regex; return only matching original lines (with line numbers)"},
                    "context": {"type": "integer", "minimum": 0, "maximum": 20, "description": "Lines of context around each grep match"},
                    "maxChars": {"type": "integer", "minimum": 1000, "description": "Cap on returned characters (default 200000)"}
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        }
    }

    fn risk(&self, _input: &Value, _cwd: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }

    fn summarize(&self, input: &Value) -> String {
        format!("Recover original output {}", input.get("id").and_then(Value::as_str).unwrap_or("?"))
    }

    async fn call(&self, input: Value, _ctx: &ToolContext) -> ToolOutput {
        let Some(raw_id) = input.get("id").and_then(Value::as_str) else {
            return ToolOutput::err("missing `id`");
        };
        let Some(id) = parse_handle(raw_id) else {
            return ToolOutput::err(format!("`{raw_id}` is not a valid compact handle (expected `compact:<hex id>`)"));
        };
        let Some(original) = self.compactor.store.get_async(&id).await else {
            return ToolOutput::err(format!("original for compact:{id} is no longer available (evicted or from another machine); re-run the original command or tool"));
        };
        let u = |k: &str| input.get(k).and_then(Value::as_u64).map(|v| v as usize);
        let max_chars = u("maxChars").unwrap_or(DEFAULT_MAX_CHARS).clamp(1000, HARD_MAX_CHARS);

        let (mut text, meta) = if let Some(pat) = input.get("grep").and_then(Value::as_str) {
            let re = RegexBuilder::new(pat).case_insensitive(true).size_limit(1 << 20).build();
            let ctx = u("context").unwrap_or(0).min(20);
            let lines: Vec<&str> = original.split('\n').collect();
            let (lo, hi) = (u("start").unwrap_or(1).max(1), u("end").unwrap_or(lines.len()).min(lines.len()));
            let is_match = |l: &str| match &re {
                Ok(r) => r.is_match(l),
                Err(_) => l.to_lowercase().contains(&pat.to_lowercase()),
            };
            let mut keep = vec![false; lines.len()];
            let mut hits = 0;
            for i in lo.saturating_sub(1)..hi {
                if is_match(lines[i]) {
                    hits += 1;
                    keep[i.saturating_sub(ctx)..=(i + ctx).min(lines.len() - 1)].iter_mut().for_each(|k| *k = true);
                }
            }
            let mut out = String::new();
            let mut prev: Option<usize> = None;
            for (i, l) in lines.iter().enumerate() {
                if !keep[i] {
                    continue;
                }
                if prev.map(|p| p + 1 != i).unwrap_or(false) {
                    out.push_str("--\n");
                }
                out.push_str(&format!("{}: {}\n", i + 1, l));
                prev = Some(i);
            }
            if out.is_empty() {
                out = format!("no lines match `{pat}` in compact:{id} ({} lines)", lines.len());
            }
            (out, json!({"id": id, "grep": pat, "matches": hits, "totalLines": lines.len()}))
        } else {
            let (t, s, e, total) = slice_lines(&original, u("start"), u("end"));
            (t, json!({"id": id, "start": s, "end": e, "totalLines": total}))
        };

        let mut truncated = false;
        if text.len() > max_chars {
            let mut cut = max_chars;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            // cut at a line boundary so `start` can resume exactly
            let whole_lines = match text[..cut].rfind('\n') {
                Some(nl) => {
                    cut = nl;
                    true
                }
                None => false, // one line longer than maxChars: it is shown cut
            };
            let shown = text[..cut].matches('\n').count() + 1;
            text.truncate(cut);
            truncated = true;
            let next = if meta.get("grep").is_some() {
                // grep output is `N: line` rows with gaps: resume after the last original line shown
                text.lines()
                    .rev()
                    .find_map(|l| l.split_once(": ").and_then(|(n, _)| n.parse::<usize>().ok()))
                    .map(|n| n + 1)
                    .unwrap_or_else(|| meta.get("start").and_then(Value::as_u64).unwrap_or(1) as usize)
            } else {
                meta.get("start").and_then(Value::as_u64).unwrap_or(1) as usize + shown
            };
            let same_grep = if meta.get("grep").is_some() { " and the same grep" } else { "" };
            if whole_lines {
                text.push_str(&format!("\n[truncated at {max_chars} chars: {shown} lines shown; continue with start={next}{same_grep}]"));
            } else {
                let line = next.saturating_sub(1).max(1);
                text.push_str(&format!(
                    "\n[truncated at {max_chars} chars: line {line} is longer than that and is shown cut; raise maxChars (up to {HARD_MAX_CHARS}) to see it whole, or continue with start={next}{same_grep}]"
                ));
            }
        }
        self.compactor.meter.record_recovery(estimate_tokens(&text));
        let mut meta = meta;
        meta["truncated"] = json!(truncated);
        ToolOutput::ok(text).with_meta(meta)
    }
}
