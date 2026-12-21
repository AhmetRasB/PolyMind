//! Pure conversions between Polymind types and OpenClaw wire shapes.

use pm_types::*;
use serde_json::{json, Value};

pub const MAIN_AGENT: &str = "main";
pub const AUTO_PROVIDER: &str = "polymind";
pub const AUTO_MODEL: &str = "auto";

// ------------------------------------------------------------------ ids

/// 32-hex session id -> dashed uuid (lossless); anything else is returned unchanged.
pub fn to_dashed(id: &str) -> String {
    match uuid::Uuid::parse_str(id) {
        Ok(u) => u.hyphenated().to_string(),
        Err(_) => id.to_string(),
    }
}

/// Dashed (or simple) uuid -> 32-hex; anything else is returned unchanged.
pub fn from_dashed(s: &str) -> String {
    match uuid::Uuid::parse_str(s) {
        Ok(u) => u.simple().to_string(),
        Err(_) => s.to_string(),
    }
}

/// Lower-case `[a-z0-9_-]` agent id.
pub fn sanitize_agent_id(handle: &str) -> String {
    let s: String = handle
        .trim()
        .trim_start_matches('@')
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        MAIN_AGENT.to_string()
    } else {
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKey {
    pub agent: Option<String>,
    pub rest: String,
}

/// `agent:<id>:<rest>` -> (Some(id), rest); anything else -> (None, key).
pub fn parse_key(key: &str) -> ParsedKey {
    let k = key.trim();
    if let Some(r) = k.strip_prefix("agent:") {
        if let Some((a, rest)) = r.split_once(':') {
            if !a.is_empty() && !rest.is_empty() {
                return ParsedKey { agent: Some(a.to_lowercase()), rest: rest.to_string() };
            }
        }
    }
    ParsedKey { agent: None, rest: k.to_string() }
}

pub fn main_key(agent: &str) -> String {
    format!("agent:{agent}:main")
}

pub fn session_key_for(meta: &SessionMeta, agent: &str, is_main: bool) -> String {
    if is_main {
        return main_key(agent);
    }
    let kind = if meta.kind == SessionKind::SubAgent { "subagent" } else { "dashboard" };
    format!("agent:{agent}:{kind}:{}", to_dashed(&meta.id))
}

/// Session id encoded in a key's `rest` (None for main/global).
pub fn id_from_rest(rest: &str) -> Option<String> {
    let r = rest.trim();
    if r.is_empty() || r == "main" || r == "global" {
        return None;
    }
    for prefix in ["dashboard:", "subagent:"] {
        if let Some(x) = r.strip_prefix(prefix) {
            return Some(from_dashed(x));
        }
    }
    Some(from_dashed(r))
}

// ------------------------------------------------------------ model refs

pub fn target_to_ref(t: &RouteTarget) -> (String, String) {
    match t {
        RouteTarget::Model { model, .. } => (model.provider.clone(), model.model.clone()),
        RouteTarget::Auto { .. } => (AUTO_PROVIDER.into(), AUTO_MODEL.into()),
        RouteTarget::Preset { slug } => ("preset".into(), slug.clone()),
    }
}

pub fn target_to_string(t: &RouteTarget) -> String {
    let (p, m) = target_to_ref(t);
    format!("{p}/{m}")
}

pub fn target_fallbacks(t: &RouteTarget) -> Vec<String> {
    match t {
        RouteTarget::Model { fallbacks, .. } => fallbacks.iter().map(|m| m.to_string()).collect(),
        _ => vec![],
    }
}

/// `provider/id` | `polymind/auto` | `preset/<slug>` -> RouteTarget.
pub fn parse_target(s: &str) -> Option<RouteTarget> {
    let s = s.trim();
    // "<model>@<authProfileId>" is an account selection we do not model.
    let s = s.split('@').next().unwrap_or(s);
    if s.is_empty() {
        return None;
    }
    if s == "auto" || s == "polymind/auto" {
        return Some(RouteTarget::Auto { tags: vec![] });
    }
    if s == "polymind/free" {
        return Some(RouteTarget::Auto { tags: vec!["free".into()] });
    }
    if let Some(slug) = s.strip_prefix("preset/") {
        return Some(RouteTarget::Preset { slug: slug.to_string() });
    }
    s.parse::<ModelRef>().ok().map(|m| RouteTarget::Model { model: m, fallbacks: vec![] })
}

// ---------------------------------------------------------- permissionMode

pub fn effective_auto_approve(meta: &SessionMeta, global: &AutoApprove) -> AutoApprove {
    meta.auto_approve.clone().unwrap_or_else(|| global.clone())
}

pub fn permission_mode(meta: &SessionMeta, global: &AutoApprove) -> &'static str {
    if meta.mode == AgentMode::Plan {
        return "read-only";
    }
    let aa = effective_auto_approve(meta, global);
    if aa.yolo {
        "full"
    } else if aa.edit_project && aa.execute_safe {
        "workspace"
    } else {
        "guarded"
    }
}

/// OpenClaw permissionMode -> (AgentMode, session auto-approve override).
pub fn parse_permission_mode(s: &str) -> Option<(AgentMode, Option<AutoApprove>)> {
    match s {
        "read-only" => Some((AgentMode::Plan, None)),
        "guarded" => Some((AgentMode::Act, None)),
        "workspace" => Some((
            AgentMode::Act,
            Some(AutoApprove { read_project: true, edit_project: true, execute_safe: true, ..AutoApprove::default() }),
        )),
        "full" => Some((AgentMode::Act, Some(AutoApprove { yolo: true, ..AutoApprove::default() }))),
        _ => None,
    }
}

// ------------------------------------------------------------ messages

const MAX_INLINE_IMAGE_B64: usize = 2_000_000;
const MAX_FILE_TEXT: usize = 8_000;

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let t: String = s.chars().take(max).collect();
    format!("{t}\n[truncated]")
}

fn basename(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

fn text_block(t: &str) -> Value {
    json!({ "type": "text", "text": t })
}

/// Options for [`convert_message`].
#[derive(Debug, Clone, Default)]
pub struct ConvertOpts {
    /// First transcript seq (1-based) for the first produced message.
    pub seq_start: u64,
    /// Run that produced/owns the message (`__openclaw.runId`).
    pub run_id: Option<String>,
    /// `chat.send` idempotency key for user echoes (`<key>:user`).
    pub idempotency_key: Option<String>,
    /// Truncate tool result text to this many chars.
    pub tool_result_max_chars: Option<usize>,
}

fn openclaw_meta(id: &str, seq: u64, o: &ConvertOpts, user: bool) -> Value {
    let mut m = json!({ "id": id, "seq": seq });
    if let Some(r) = &o.run_id {
        m["runId"] = json!(r);
    }
    if user {
        if let Some(k) = &o.idempotency_key {
            m["idempotencyKey"] = json!(format!("{k}:user"));
        }
    }
    m
}

/// Convert one Polymind message into 0..N OpenClaw transcript messages
/// (a `Role::Tool` message with N results becomes N `toolResult` messages).
pub fn convert_message(m: &Message, o: &ConvertOpts) -> Vec<Value> {
    match m.role {
        Role::System => vec![],
        Role::User => {
            let mut blocks = Vec::new();
            for p in &m.parts {
                match p {
                    ContentPart::Text { text } => blocks.push(text_block(text)),
                    ContentPart::Image { media_type, data_base64 } => {
                        if data_base64.len() > MAX_INLINE_IMAGE_B64 {
                            blocks.push(text_block(&format!("[image omitted: {media_type}, too large for history]")));
                        } else {
                            blocks.push(json!({ "type": "image", "data": data_base64, "mimeType": media_type }));
                        }
                    }
                    ContentPart::File { path, text } => {
                        blocks.push(text_block(&format!("[file: {}]\n{}", basename(path), clip(text, MAX_FILE_TEXT))));
                    }
                    _ => {}
                }
            }
            if blocks.is_empty() {
                blocks.push(text_block(""));
            }
            vec![json!({
                "role": "user",
                "content": blocks,
                "timestamp": m.created_at,
                "__openclaw": openclaw_meta(&m.id, o.seq_start.max(1), o, true),
            })]
        }
        Role::Assistant => {
            let mut blocks = Vec::new();
            let mut has_calls = false;
            for p in &m.parts {
                match p {
                    ContentPart::Thinking { text, .. } => blocks.push(json!({ "type": "thinking", "thinking": text })),
                    ContentPart::Text { text } => blocks.push(text_block(text)),
                    ContentPart::ToolCall { id, name, arguments } => {
                        has_calls = true;
                        blocks.push(json!({ "type": "toolCall", "id": id, "name": name, "arguments": arguments }));
                    }
                    _ => {}
                }
            }
            if blocks.is_empty() {
                blocks.push(text_block(""));
            }
            let mut v = json!({
                "role": "assistant",
                "content": blocks,
                "stopReason": if has_calls { "toolUse" } else { "stop" },
                "timestamp": m.created_at,
                "__openclaw": openclaw_meta(&m.id, o.seq_start.max(1), o, false),
            });
            if let Some(model) = &m.model {
                v["provider"] = json!(model.provider);
                v["model"] = json!(model.model);
            }
            if let Some(a) = &m.agent {
                v["agent"] = json!(a);
            }
            vec![v]
        }
        Role::Tool => {
            let results: Vec<&ContentPart> = m.parts.iter().filter(|p| matches!(p, ContentPart::ToolResult { .. })).collect();
            let n = results.len();
            results
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let ContentPart::ToolResult { call_id, name, content, is_error } = p else { unreachable!() };
                    let text = match o.tool_result_max_chars {
                        Some(max) => clip(content, max),
                        None => content.clone(),
                    };
                    let id = if n == 1 { m.id.clone() } else { format!("{}:{}", m.id, i) };
                    let mut v = json!({
                        "role": "toolResult",
                        "toolCallId": call_id,
                        "toolName": name,
                        "content": [text_block(&text)],
                        "isError": is_error,
                        "timestamp": m.created_at,
                        "__openclaw": openclaw_meta(&id, o.seq_start.max(1) + i as u64, o, false),
                    });
                    // Why the tool did not run, same field the live `tool` result event carries.
                    if *is_error {
                        let outcome = if content.starts_with("The user denied permission") {
                            Some("denied")
                        } else if content.starts_with("Plan mode is active") {
                            Some("plan-blocked")
                        } else {
                            None
                        };
                        if let Some(oc) = outcome {
                            v["details"] = json!({ "polymindOutcome": oc });
                        }
                    }
                    v
                })
                .collect()
        }
    }
}

/// How many OpenClaw messages a Polymind message expands to.
pub fn converted_count(m: &Message) -> usize {
    match m.role {
        Role::System => 0,
        Role::Tool => m.parts.iter().filter(|p| matches!(p, ContentPart::ToolResult { .. })).count(),
        _ => 1,
    }
}

/// Assistant message carrying only the text blocks (live `chat` messages).
pub fn live_assistant(text: &str, ts: i64) -> Value {
    json!({ "role": "assistant", "content": [text_block(text)], "timestamp": ts })
}

/// Map an engine error string to a `chat.error` kind.
pub fn error_kind(msg: &str) -> &'static str {
    let l = msg.to_lowercase();
    if l.contains("rate limit") || l.contains("rate-limit") || l.contains("429") || l.contains("quota") {
        "rate_limit"
    } else if l.contains("context") && (l.contains("long") || l.contains("length") || l.contains("window")) {
        "context_length"
    } else if l.contains("timed out") || l.contains("timeout") {
        "timeout"
    } else if l.contains("refus") || l.contains("content policy") {
        "refusal"
    } else {
        "unknown"
    }
}

pub fn stop_reason_wire(r: StopReason) -> &'static str {
    match r {
        StopReason::MaxTokens => "max_tokens",
        StopReason::Cancelled => "aborted",
        StopReason::Error => "error",
        _ => "end_turn",
    }
}

pub fn usage_json(u: &Usage) -> Value {
    json!({
        "input": u.input_tokens,
        "output": u.output_tokens,
        "cacheRead": u.cached_input_tokens,
        "cacheWrite": 0,
        "totalTokens": u.input_tokens + u.output_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashed_roundtrip() {
        let id = new_id();
        assert_eq!(from_dashed(&to_dashed(&id)), id);
        assert_eq!(to_dashed(&id).len(), 36);
        assert_eq!(to_dashed("not-a-uuid"), "not-a-uuid");
    }

    #[test]
    fn key_parsing() {
        let p = parse_key("agent:Main:dashboard:7b1c5c2e-1a3f-4c0e-9d57-0a1b2c3d4e5f");
        assert_eq!(p.agent.as_deref(), Some("main"));
        assert_eq!(id_from_rest(&p.rest).unwrap(), "7b1c5c2e1a3f4c0e9d570a1b2c3d4e5f");
        assert_eq!(parse_key("main"), ParsedKey { agent: None, rest: "main".into() });
        assert!(id_from_rest("main").is_none());
        assert_eq!(sanitize_agent_id("@Code Reviewer"), "code-reviewer");
        assert_eq!(sanitize_agent_id("@@"), "main");
    }

    #[test]
    fn target_strings() {
        assert_eq!(parse_target("polymind/auto"), Some(RouteTarget::Auto { tags: vec![] }));
        assert_eq!(
            parse_target("openrouter/deepseek/r1:free"),
            Some(RouteTarget::Model { model: ModelRef::new("openrouter", "deepseek/r1:free"), fallbacks: vec![] })
        );
        assert_eq!(target_to_string(&RouteTarget::Preset { slug: "x".into() }), "preset/x");
        assert!(parse_target("nonsense").is_none());
    }

    #[test]
    fn permission_modes() {
        let (m, aa) = parse_permission_mode("workspace").unwrap();
        assert_eq!(m, AgentMode::Act);
        assert!(aa.unwrap().edit_project);
        assert!(parse_permission_mode("bogus").is_none());
    }

    #[test]
    fn tool_message_expands() {
        let m = Message::new(
            Role::Tool,
            vec![
                ContentPart::ToolResult { call_id: "a".into(), name: "x".into(), content: "1".into(), is_error: false },
                ContentPart::ToolResult { call_id: "b".into(), name: "y".into(), content: "2".into(), is_error: true },
            ],
        );
        let out = convert_message(&m, &ConvertOpts { seq_start: 5, ..Default::default() });
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["__openclaw"]["seq"], 6);
        assert_eq!(out[1]["isError"], true);
        assert_eq!(converted_count(&m), 2);
    }

    #[test]
    fn assistant_blocks() {
        let mut m = Message::new(
            Role::Assistant,
            vec![
                ContentPart::Thinking { text: "hm".into(), signature: None },
                ContentPart::text("hi"),
                ContentPart::ToolCall { id: "c1".into(), name: "bash".into(), arguments: json!({"command":"ls"}) },
            ],
        );
        m.model = Some(ModelRef::new("p", "m"));
        let v = &convert_message(&m, &ConvertOpts { seq_start: 2, run_id: Some("R".into()), ..Default::default() })[0];
        assert_eq!(v["content"][2]["type"], "toolCall");
        assert_eq!(v["stopReason"], "toolUse");
        assert_eq!(v["model"], "m");
        assert_eq!(v["__openclaw"]["runId"], "R");
    }

    #[test]
    fn user_echo_idempotency() {
        let m = Message::user_text("yo");
        let v = &convert_message(&m, &ConvertOpts { seq_start: 1, run_id: Some("R".into()), idempotency_key: Some("R".into()), ..Default::default() })[0];
        assert_eq!(v["__openclaw"]["idempotencyKey"], "R:user");
        assert_eq!(v["content"][0]["text"], "yo");
    }

    #[test]
    fn error_kinds() {
        assert_eq!(error_kind("rate limited: slow down"), "rate_limit");
        assert_eq!(error_kind("context too long"), "context_length");
        assert_eq!(error_kind("boom"), "unknown");
    }
}
