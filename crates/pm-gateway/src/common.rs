//! Shared helpers: stream aggregation, SSE items, message splitting, errors.

use pm_types::{ProviderError, StopReason, StreamEvent, Usage};
use serde_json::{json, Value};

/// One server-sent event before it hits the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct SseItem {
    pub event: Option<&'static str>,
    pub data: String,
}

impl SseItem {
    pub fn data(v: &Value) -> Self {
        Self { event: None, data: v.to_string() }
    }
    pub fn named(event: &'static str, v: &Value) -> Self {
        Self { event: Some(event), data: v.to_string() }
    }
    pub fn done() -> Self {
        Self { event: None, data: "[DONE]".into() }
    }
    /// Exact wire representation (what axum's Sse writes).
    #[cfg(test)]
    pub fn to_wire(&self) -> String {
        match self.event {
            Some(e) => format!("event: {e}\ndata: {}\n\n", self.data),
            None => format!("data: {}\n\n", self.data),
        }
    }
}

/// Incremental encoder from provider stream events to a wire protocol.
pub trait Encoder: Send {
    fn push(&mut self, ev: &StreamEvent) -> Vec<SseItem>;
    /// Called when the upstream ended (normally or not) to close the stream.
    fn finish(&mut self) -> Vec<SseItem>;
    fn error(&mut self, e: &ProviderError) -> Vec<SseItem>;
}

#[derive(Debug, Clone, Default)]
pub struct ToolAgg {
    pub id: String,
    pub name: String,
    pub args: String,
}

/// Collects a whole stream into one response.
#[derive(Debug, Default)]
pub struct Aggregate {
    pub text: String,
    pub thinking: String,
    pub tools: Vec<ToolAgg>,
    pub usage: Usage,
    pub stop: Option<StopReason>,
}

impl Aggregate {
    pub fn push(&mut self, ev: &StreamEvent) {
        match ev {
            StreamEvent::TextDelta { text } => self.text.push_str(text),
            StreamEvent::ThinkingDelta { text, .. } => self.thinking.push_str(text),
            StreamEvent::ToolCallStart { id, name } => {
                if !self.tools.iter().any(|t| &t.id == id) {
                    self.tools.push(ToolAgg { id: id.clone(), name: name.clone(), args: String::new() });
                }
            }
            StreamEvent::ToolCallDelta { id, arguments_delta } => {
                if let Some(t) = self.tools.iter_mut().find(|t| &t.id == id) {
                    t.args.push_str(arguments_delta);
                }
            }
            StreamEvent::ToolCallEnd { id, name, arguments } => {
                let args = if arguments.is_null() { None } else { Some(arguments.to_string()) };
                match self.tools.iter_mut().find(|t| &t.id == id) {
                    Some(t) => {
                        if t.name.is_empty() {
                            t.name = name.clone();
                        }
                        if let Some(a) = args {
                            t.args = a;
                        }
                    }
                    None => self.tools.push(ToolAgg {
                        id: id.clone(),
                        name: name.clone(),
                        args: args.unwrap_or_default(),
                    }),
                }
            }
            StreamEvent::Usage { usage } => self.usage = *usage,
            StreamEvent::Done { stop_reason } => self.stop = Some(*stop_reason),
        }
    }

    pub fn args_json(t: &ToolAgg) -> Value {
        if t.args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&t.args).unwrap_or_else(|_| json!({}))
        }
    }
}

/// Split text into chunks of at most `max` UTF-16 code units, preferring newline/space boundaries.
/// Telegram and Discord count message length in UTF-16 units: for most text that is the char count, but an emoji
/// or other astral char counts 2, so a char-based split could still exceed the platform limit and be refused.
pub fn split_message(text: &str, max: usize) -> Vec<String> {
    let max = max.max(2); // a surrogate pair must always fit, or no progress is possible
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        // byte index where `max` UTF-16 units end (one pass over the chunk, so long texts stay linear)
        let mut units = 0;
        let mut hard = rest.len();
        for (i, c) in rest.char_indices() {
            if units + c.len_utf16() > max {
                hard = i;
                break;
            }
            units += c.len_utf16();
        }
        if hard == rest.len() {
            break;
        }
        let window = &rest[..hard];
        let cut = window
            .rfind('\n')
            .filter(|&i| i > hard / 2)
            .or_else(|| window.rfind(' ').filter(|&i| i > hard / 2))
            .unwrap_or(hard);
        let (head, tail) = rest.split_at(cut);
        if !head.trim().is_empty() {
            out.push(head.trim_end().to_string());
        }
        rest = tail.trim_start_matches(['\n', ' ']);
    }
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

pub fn usage_json_openai(u: &Usage) -> Value {
    json!({
        "prompt_tokens": u.input_tokens,
        "completion_tokens": u.output_tokens,
        "total_tokens": u.input_tokens + u.output_tokens,
        "prompt_tokens_details": {"cached_tokens": u.cached_input_tokens},
        "completion_tokens_details": {"reasoning_tokens": u.reasoning_tokens},
    })
}

/// HTTP status + short type for a provider error.
pub fn error_status(e: &ProviderError) -> (u16, &'static str) {
    match e {
        ProviderError::Auth { .. } => (401, "authentication_error"),
        ProviderError::RateLimited { .. } | ProviderError::QuotaExhausted { .. } => (429, "rate_limit_error"),
        ProviderError::ContextTooLong { .. } | ProviderError::BadRequest { .. } | ProviderError::Unsupported { .. } => {
            (400, "invalid_request_error")
        }
        ProviderError::ModelNotFound { .. } => (404, "not_found_error"),
        ProviderError::Network { .. } | ProviderError::Server { .. } => (502, "api_error"),
        ProviderError::Cancelled => (499, "cancelled"),
        ProviderError::Other { .. } => (500, "api_error"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_long_text() {
        let t = "aaaa bbbb cccc dddd";
        let parts = split_message(t, 9);
        assert_eq!(parts, vec!["aaaa bbbb", "cccc dddd"]);
        assert!(split_message("   ", 10).is_empty());
        let long = "x".repeat(25);
        let p = split_message(&long, 10);
        assert_eq!(p.len(), 3);
        assert!(p.iter().all(|s| s.chars().count() <= 10));
    }

    #[test]
    fn splits_by_utf16_units_for_emoji() {
        let t = "\u{1F600}".repeat(5000); // 10000 UTF-16 units, 5000 chars
        let p = split_message(&t, 4096);
        assert_eq!(p.len(), 3);
        assert!(p.iter().all(|s| s.encode_utf16().count() <= 4096), "{:?}", p.iter().map(|s| s.encode_utf16().count()).collect::<Vec<_>>());
        assert_eq!(p.concat(), t);
        // a limit below one surrogate pair still makes progress
        assert_eq!(split_message("\u{1F600}\u{1F600}", 1).len(), 2);
        // exactly at the limit: one part
        assert_eq!(split_message(&"a".repeat(10), 10).len(), 1);
    }

    #[test]
    fn splits_multibyte_safely() {
        let t = "ğüşiöç".repeat(10);
        let p = split_message(&t, 7);
        assert!(p.iter().all(|s| s.chars().count() <= 7));
        assert_eq!(p.concat(), t);
    }
}
