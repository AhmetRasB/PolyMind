//! Context management: history building, token estimates, summarising compaction.
//!
//! Compaction is non-destructive: the summary lives in the KV store
//! (`engine:summary:<session>`) together with the id of the last message it covers.
//! Requests then use `summary + messages after that id`.

use std::collections::HashSet;
use std::sync::Arc;

use pm_types::*;
use serde_json::json;

use crate::context::clip;
use crate::Engine;

const KEEP_TURNS: usize = 4;
/// Most transcript text one summary request carries (~60k tokens). A larger older part is summarised in steps:
/// the earliest turns now, the rest at the next compaction.
const MAX_TRANSCRIPT_CHARS: usize = 240_000;

#[derive(Debug, Clone)]
pub(crate) struct Summary {
    pub text: String,
    pub upto: String,
}

fn key(session_id: &str) -> String {
    format!("engine:summary:{session_id}")
}

pub(crate) async fn load_summary(store: &Arc<dyn Store>, session_id: &str) -> Option<Summary> {
    let v = store.kv_get(&key(session_id)).await.ok().flatten()?;
    Some(Summary { text: v.get("summary")?.as_str()?.to_string(), upto: v.get("uptoMessageId")?.as_str()?.to_string() })
}

pub(crate) async fn clear_summary(store: &Arc<dyn Store>, session_id: &str) -> PmResult<()> {
    store.kv_delete(&key(session_id)).await
}

pub(crate) fn estimate_tokens_str(s: &str) -> u64 {
    (s.chars().count() as u64).div_ceil(4)
}

pub(crate) fn estimate_message(m: &Message) -> u64 {
    let mut n = 4u64;
    for p in &m.parts {
        n += match p {
            ContentPart::Text { text } | ContentPart::Thinking { text, .. } => estimate_tokens_str(text),
            ContentPart::File { text, .. } => estimate_tokens_str(text),
            ContentPart::Image { .. } => 800,
            ContentPart::ToolCall { name, arguments, .. } => estimate_tokens_str(name) + estimate_tokens_str(&arguments.to_string()),
            ContentPart::ToolResult { content, .. } => estimate_tokens_str(content),
        };
    }
    n
}

pub(crate) fn estimate_request(system: &str, history: &[Message], tools: &[ToolSpec]) -> u64 {
    estimate_tokens_str(system)
        + history.iter().map(estimate_message).sum::<u64>()
        + tools.iter().map(|t| estimate_tokens_str(&t.description) + estimate_tokens_str(&t.input_schema.to_string()) + 8).sum::<u64>()
}

/// Messages to send to the model: after the summary cut, with tool call/result pairs repaired.
pub(crate) fn build_history(messages: &[Message], summary: Option<&Summary>) -> Vec<Message> {
    let start = summary.and_then(|s| messages.iter().position(|m| m.id == s.upto).map(|i| i + 1)).unwrap_or(0);
    sanitize(&messages[start..])
}

/// Ensure every assistant tool call has a result and every tool result has a call.
pub(crate) fn sanitize(messages: &[Message]) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::with_capacity(messages.len());
    let mut i = 0;
    while i < messages.len() {
        let m = &messages[i];
        match m.role {
            Role::Assistant => {
                let ids: Vec<String> = m.tool_calls().iter().map(|(id, _, _)| id.to_string()).collect();
                out.push(m.clone());
                if !ids.is_empty() {
                    let next = messages.get(i + 1).filter(|n| n.role == Role::Tool);
                    let mut have: HashSet<String> = HashSet::new();
                    let mut tm = match next {
                        Some(n) => {
                            i += 1;
                            n.clone()
                        }
                        None => Message::new(Role::Tool, vec![]),
                    };
                    // keep only results matching this assistant's calls
                    tm.parts.retain(|p| match p {
                        ContentPart::ToolResult { call_id, .. } => ids.contains(call_id) && have.insert(call_id.clone()),
                        _ => false,
                    });
                    for (id, name, _) in m.tool_calls() {
                        if !have.contains(id) {
                            tm.parts.push(ContentPart::ToolResult {
                                call_id: id.to_string(),
                                name: name.to_string(),
                                content: "[no result was recorded for this call]".into(),
                                is_error: true,
                            });
                        }
                    }
                    out.push(tm);
                }
            }
            Role::Tool => { /* orphan tool message: drop */ }
            Role::System => {}
            Role::User => out.push(m.clone()),
        }
        i += 1;
    }
    out
}

fn render_transcript(messages: &[Message]) -> String {
    let mut s = String::new();
    for m in messages {
        let who = match m.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            Role::Tool => "Tool results",
            Role::System => "System",
        };
        s.push_str(&format!("## {who}\n"));
        for p in &m.parts {
            match p {
                ContentPart::Text { text } => s.push_str(&clip(text, 4000)),
                ContentPart::File { path, text } => s.push_str(&format!("[file {path}]\n{}", clip(text, 1500))),
                ContentPart::Image { .. } => s.push_str("[image]"),
                ContentPart::ToolCall { name, arguments, .. } => s.push_str(&format!("[tool call {name}: {}]", clip(&arguments.to_string(), 400))),
                ContentPart::ToolResult { name, content, is_error, .. } => {
                    s.push_str(&format!("[result of {name}{}: {}]", if *is_error { " (error)" } else { "" }, clip(content, 600)))
                }
                ContentPart::Thinking { .. } => {}
            }
            s.push('\n');
        }
        s.push('\n');
    }
    s
}

/// The end (exclusive) of the part to summarise: the latest turn start in `bounds` whose transcript from `start`
/// stays within `budget` characters, else the first turn start after `start`.
pub(crate) fn summary_cut(messages: &[Message], start: usize, bounds: &[usize], budget: usize) -> usize {
    let bounds: Vec<usize> = bounds.iter().copied().filter(|&b| b > start).collect();
    let Some(&first) = bounds.first() else { return start };
    let mut size = 0usize;
    let mut at = start;
    let mut best = first;
    for &b in &bounds {
        while at < b {
            size += render_transcript(std::slice::from_ref(&messages[at])).len();
            at += 1;
        }
        if size > budget {
            break;
        }
        best = b;
    }
    best
}

impl Engine {
    /// Summarise older turns. Returns true if a new summary was stored.
    pub(crate) async fn compact(&self, session_id: &str, target: &RouteTarget, force: bool, cancel: &CancellationToken) -> PmResult<bool> {
        let messages = self.deps.store.list_messages(session_id).await?;
        let prev = load_summary(&self.deps.store, session_id).await;
        let start = prev.as_ref().and_then(|s| messages.iter().position(|m| m.id == s.upto).map(|i| i + 1)).unwrap_or(0);
        let users: Vec<usize> = (start..messages.len()).filter(|&i| messages[i].role == Role::User).collect();
        let keep = if users.len() > KEEP_TURNS {
            KEEP_TURNS
        } else if force {
            users.len().saturating_sub(1)
        } else {
            0
        };
        // under pressure with few turns, still try to keep at least the latest turn
        let keep = if keep == 0 && !force && users.len() >= 2 { 1 } else { keep };
        if keep == 0 {
            return Ok(false);
        }
        let last_cut = users[users.len() - keep];
        if last_cut <= start {
            return Ok(false);
        }
        // The summary request itself must fit the model: with a very long older part, cut at the latest turn start
        // that keeps the transcript within budget (at least the first turn, clipped if it alone is too big).
        let window = match target {
            RouteTarget::Model { model, .. } => self.deps.router.get_model(model).await.and_then(|i| i.context_window),
            _ => None,
        };
        let budget = window.map(|w| w as usize * 2).unwrap_or(MAX_TRANSCRIPT_CHARS).clamp(8_000, MAX_TRANSCRIPT_CHARS);
        let cut = summary_cut(&messages, start, &users[..=users.len() - keep], budget);
        let older = &messages[start..cut];
        let mut prompt = String::new();
        if let Some(p) = &prev {
            prompt.push_str(&format!("Existing summary of even earlier conversation:\n{}\n\n", p.text));
        }
        prompt.push_str("Conversation to summarise:\n\n");
        prompt.push_str(&clip(&render_transcript(older), budget));
        prompt.push_str(
            "\nWrite a dense summary preserving: the user's goals and constraints, decisions made, files created/edited (with paths), \
commands run and their outcomes, errors and fixes, open questions and the current state of the work. Use bullet points. \
Do not add commentary. The summary replaces these messages in the model's context.",
        );
        let system = Some("You compress long agent conversations into faithful, compact summaries.".to_string());
        let msgs = vec![Message::user_text(prompt)];
        let r = match self.one_shot(target, system.clone(), msgs.clone(), cancel, "chat", Some(session_id)).await {
            Ok(r) if !r.text.trim().is_empty() => r,
            _ => {
                let fallback = self.config().title_model.unwrap_or(RouteTarget::Auto { tags: vec!["free".into()] });
                self.one_shot(&fallback, system, msgs, cancel, "chat", Some(session_id)).await?
            }
        };
        if r.text.trim().is_empty() {
            return Ok(false);
        }
        if cancel.is_cancelled() {
            return Err(PmError::Provider(ProviderError::Cancelled));
        }
        let upto = messages[cut - 1].id.clone();
        self.deps.store.kv_set(&key(session_id), &json!({ "summary": r.text.trim(), "uptoMessageId": upto, "createdAt": now_ms() })).await?;
        Ok(true)
    }
}
