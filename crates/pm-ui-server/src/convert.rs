//! Pure conversions between Polymind types and OpenClaw wire shapes.

use base64::Engine as _;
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

/// OpenClaw permissionMode -> (AgentMode, the chat's own auto-approve rules). Every mode carries its rules: a chat
/// without rules of its own follows the global ones, so "guarded" would run everything while YOLO is on there. Also
/// for "read-only": the switch out of Plan mode asks, and the chat is guarded after it.
pub fn parse_permission_mode(s: &str) -> Option<(AgentMode, AutoApprove)> {
    let asks = AutoApprove::default();
    match s {
        "read-only" => Some((AgentMode::Plan, asks)),
        "guarded" => Some((AgentMode::Act, asks)),
        "workspace" => Some((AgentMode::Act, AutoApprove { read_project: true, edit_project: true, execute_safe: true, ..asks })),
        "full" => Some((AgentMode::Act, AutoApprove { yolo: true, ..asks })),
        _ => None,
    }
}

// ------------------------------------------------------------ messages

/// Largest image (base64 characters) sent back with the history: a 3 MB screenshot (4 MB as base64) must still be
/// visible after a reload.
const MAX_INLINE_IMAGE_B64: usize = 12_000_000;
/// All images of one message together: the reply frame stays well under the 25 MB socket limit.
const MAX_INLINE_IMAGES_TOTAL_B64: usize = 16_000_000;
const MAX_FILE_TEXT: usize = 8_000;

fn clip(s: &str, max: usize, turkish: bool) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let t: String = s.chars().take(max).collect();
    format!("{t}\n{}", if turkish { "[kısaltıldı]" } else { "[truncated]" })
}

fn image_omitted(media_type: &str, turkish: bool) -> String {
    if turkish {
        format!("[görsel gösterilmiyor: {media_type}, geçmiş için çok büyük]")
    } else {
        format!("[image omitted: {media_type}, too large for history]")
    }
}

/// Whether [`convert_message`] adds a note to a user message (a cut file, an image left out), so that the result differs
/// between the two languages.
pub(crate) fn has_cut_parts(m: &Message) -> bool {
    let images = || m.parts.iter().filter_map(|p| if let ContentPart::Image { data_base64, .. } = p { Some(data_base64.len()) } else { None });
    m.role == Role::User
        && (images().any(|n| n > MAX_INLINE_IMAGE_B64)
            || images().sum::<usize>() > MAX_INLINE_IMAGES_TOTAL_B64
            || m.parts.iter().any(|p| matches!(p, ContentPart::File { text, .. } if text.chars().count() > MAX_FILE_TEXT)))
}

fn basename(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// `/init`, `/review` and `/deep-planning` expand into long prompts for the model. The user's bubble shows
/// the command they typed instead of text they did not write.
pub fn command_display(text: &str) -> Option<String> {
    let args = |rest: Option<&str>| rest.map(str::trim).filter(|a| !a.is_empty()).map(|a| format!(" {a}")).unwrap_or_default();
    if text.starts_with("Explore this codebase and create an `AGENTS.md` file") {
        return Some(format!("/init{}", args(text.split("\n\nExtra instructions:").nth(1))));
    }
    if text.starts_with("Review the uncommitted changes in this repository.") {
        return Some(format!("/review{}", args(text.split("\n\nFocus:").nth(1))));
    }
    if text.starts_with("Do deep planning for the following task.") {
        return Some(format!("/deep-planning{}", args(text.split("\nTask:").nth(1))));
    }
    None
}

fn mime_for_name(name: &str) -> &'static str {
    match name.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
        Some("md" | "markdown") => "text/markdown",
        Some("json") => "application/json",
        Some("csv") => "text/csv",
        Some("html" | "htm") => "text/html",
        Some("xml") => "application/xml",
        Some("yaml" | "yml") => "application/yaml",
        _ => "text/plain",
    }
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
    /// Stored facts of the message (`pm_engine::msgmeta`): `{stop?, route?}`.
    pub meta: Option<Value>,
    /// Texts meant for the user (the fallback reason, "[truncated]") in Turkish.
    pub turkish: bool,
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
            let mut image_bytes = 0usize;
            for p in &m.parts {
                match p {
                    ContentPart::Text { text } => blocks.push(text_block(&command_display(text).unwrap_or_else(|| text.clone()))),
                    ContentPart::Image { media_type, data_base64 } => {
                        if data_base64.len() > MAX_INLINE_IMAGE_B64 || image_bytes + data_base64.len() > MAX_INLINE_IMAGES_TOTAL_B64 {
                            blocks.push(text_block(&image_omitted(media_type, o.turkish)));
                        } else {
                            image_bytes += data_base64.len();
                            blocks.push(json!({ "type": "image", "data": data_base64, "mimeType": media_type }));
                        }
                    }
                    ContentPart::File { path, text } => {
                        // a file chip (name, type, readable preview) instead of the text pasted into the bubble
                        let name = basename(path);
                        let mime = mime_for_name(name);
                        let preview = clip(text, MAX_FILE_TEXT, o.turkish);
                        let url = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(preview.as_bytes()));
                        blocks.push(json!({
                            "type": "attachment",
                            "attachment": { "url": url, "kind": "document", "label": name, "mimeType": mime, "origin": "file", "sizeBytes": text.len() },
                        }));
                    }
                    _ => {}
                }
            }
            if blocks.is_empty() {
                blocks.push(text_block(""));
            }
            let mut v = json!({
                "role": "user",
                "content": blocks,
                "timestamp": m.created_at,
                "__openclaw": openclaw_meta(&m.id, o.seq_start.max(1), o, true),
            });
            // S1-33: the user stopped the run before any answer was stored (pm_engine::msgmeta::UNANSWERED); the chat
            // shows "Stopped before an answer" with a Retry under this message, also after a reload
            if let Some(why) = o.meta.as_ref().and_then(|m| m[pm_engine::msgmeta::UNANSWERED].as_str()) {
                v["polymindUnanswered"] = json!(why);
            }
            vec![v]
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
            // A partial answer the user stopped is stored as it was; it must not read as a finished answer.
            let stopped = o.meta.as_ref().is_some_and(|m| m["stop"].as_str() == Some("aborted"));
            let mut v = json!({
                "role": "assistant",
                "content": blocks,
                "stopReason": if stopped { "aborted" } else if has_calls { "toolUse" } else { "stop" },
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
            if stopped {
                let mut abort = json!({ "aborted": true });
                if let Some(r) = &o.run_id {
                    abort["runId"] = json!(r);
                }
                v["openclawAbort"] = abort;
            }
            if let Some(route) = o.meta.as_ref().and_then(|m| route_wire(&m["route"], o.turkish)) {
                v["polymindRoute"] = route;
            }
            if let Some((usage, stats)) = o.meta.as_ref().and_then(|m| stats_wire(&m["stats"])) {
                v["usage"] = usage;
                v["polymindStats"] = stats;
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
                        Some(max) => clip(content, max, o.turkish),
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
                    if let Some(oc) = crate::translate::tool_outcome(content, *is_error) {
                        v["details"] = json!({ "polymindOutcome": oc });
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

// ------------------------------------------------------------ model fallback

/// Why the model asked for did not answer, as a stable code. `raw` is the router's attempt error or skip note
/// (English, may carry provider text, which is never shown as is).
pub fn fallback_reason_code(raw: &str) -> &'static str {
    let l = raw.to_lowercase();
    if needs_payment(&l) {
        "payment_required"
    } else if l.starts_with("context too long") || l.contains("http 413") {
        "context_too_long"
    } else if l.contains("cooling down") {
        "cooling_down"
    } else if l.contains("no usable key") || l.contains("key secret missing") || l.contains("no key") {
        "no_key"
    } else if l.starts_with("authentication failed") || l.contains("unauthorized") || l.contains("401") {
        "auth"
    } else if l.starts_with("rate limited") || l.starts_with("quota exhausted") || l.contains("rate limit") || l.contains("429") {
        "rate_limit"
    } else if l.starts_with("model not found") {
        "model_unavailable"
    } else if l.starts_with("network error") || l.contains("timed out") || l.contains("timeout") {
        "network"
    } else if l.starts_with("server error") {
        "server_error"
    } else if l.starts_with("unsupported") {
        "unsupported"
    } else {
        "unavailable"
    }
}

/// The reason of a fallback code, as the end of "... was skipped because ...".
pub fn fallback_reason_text(code: &str, tr: bool) -> &'static str {
    match (code, tr) {
        ("rate_limit", false) => "it hit a rate limit or its quota",
        ("rate_limit", true) => "hız sınırına ya da kotasına takıldı",
        ("cooling_down", false) => "it is paused for a while after an earlier rate limit",
        ("cooling_down", true) => "önceki bir hız sınırı yüzünden bir süre bekletiliyor",
        ("no_key", false) => "it has no usable key",
        ("no_key", true) => "kullanılabilir bir anahtarı yok",
        ("auth", false) => "its key was refused",
        ("auth", true) => "anahtarı reddedildi",
        ("model_unavailable", false) => "the provider does not offer it right now",
        ("model_unavailable", true) => "sağlayıcı bu modeli şu an sunmuyor",
        ("network", false) => "it could not be reached in time",
        ("network", true) => "zamanında ulaşılamadı",
        ("server_error", false) => "its provider returned a server error",
        ("server_error", true) => "sağlayıcısı bir sunucu hatası verdi",
        ("unsupported", false) => "it cannot handle this request",
        ("unsupported", true) => "bu isteği işleyemiyor",
        ("payment_required", false) => "it is not free on this account",
        ("payment_required", true) => "bu hesapta ücretsiz değil",
        ("context_too_long", false) => "the conversation is too long for it",
        ("context_too_long", true) => "sohbet bu model için fazla uzun",
        (_, false) => "it was not available",
        (_, true) => "kullanılamıyordu",
    }
}

/// One line for the user: which model answered and why the first choice was skipped.
pub fn fallback_notice(from: &str, to: &str, code: &str, tr: bool) -> String {
    let why = fallback_reason_text(code, tr);
    if tr {
        format!("Yanıtı {to} veriyor: {from} atlandı, çünkü {why}.")
    } else {
        format!("{to} is answering: {from} was skipped because {why}.")
    }
}

/// `polymindRoute` of a message or run: the model asked for, the one that answered, and why (code + text).
/// `stored` is `{from, to, reasonCode}`; anything else gives `None`.
/// `hops` (each switch with its own reason, oldest first) and `fallbacks` (their count) are added; a fact stored
/// before hops existed counts as one switch.
pub fn route_wire(stored: &Value, tr: bool) -> Option<Value> {
    let from = stored["from"].as_str().filter(|s| !s.is_empty())?;
    let to = stored["to"].as_str().filter(|s| !s.is_empty())?;
    let code = stored["reasonCode"].as_str().unwrap_or("unavailable");
    let mut hops: Vec<(String, String, String)> = stored["hops"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|h| {
                    let f = h["from"].as_str().filter(|s| !s.is_empty())?;
                    let t = h["to"].as_str().filter(|s| !s.is_empty())?;
                    Some((f.to_string(), t.to_string(), h["reasonCode"].as_str().unwrap_or("unavailable").to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    if hops.is_empty() {
        hops.push((from.to_string(), to.to_string(), code.to_string()));
    }
    let message = if hops.len() > 1 { fallback_chain_notice(to, &hops, tr) } else { fallback_notice(from, to, code, tr) };
    let hops_wire: Vec<Value> = hops
        .iter()
        .map(|(f, t, c)| json!({ "from": f, "to": t, "reasonCode": c, "reason": fallback_reason_text(c, tr) }))
        .collect();
    Some(json!({
        "requested": from,
        "answered": to,
        "reasonCode": code,
        "reason": fallback_reason_text(code, tr),
        "message": message,
        "fallbacks": hops.len(),
        "summary": answered_after_text(to, hops.len(), tr),
        "hops": hops_wire,
    }))
}

/// "Answered by c/z after 2 fallbacks" (one switch: "Answered by c/z after 1 fallback").
pub fn answered_after_text(to: &str, n: usize, tr: bool) -> String {
    match (tr, n) {
        (true, _) => format!("Yanıtı {to} verdi ({n} model atlandı)"),
        (false, 1) => format!("Answered by {to} after 1 fallback"),
        (false, _) => format!("Answered by {to} after {n} fallbacks"),
    }
}

/// Several switches: who answers, how many models were skipped, and each one's own reason.
pub fn fallback_chain_notice(to: &str, hops: &[(String, String, String)], tr: bool) -> String {
    let parts: Vec<String> = hops
        .iter()
        .map(|(f, _, c)| {
            let why = fallback_reason_text(c, tr);
            if tr {
                format!("{f} atlandı, çünkü {why}")
            } else {
                format!("{f} was skipped because {why}")
            }
        })
        .collect();
    if tr {
        format!("Yanıtı {to} veriyor, {} model atlandı: {}.", hops.len(), parts.join("; "))
    } else {
        format!("{to} is answering after {} fallbacks: {}.", hops.len(), parts.join("; "))
    }
}

/// A 402 (Payment Required) answer: the model is not usable for free on this account. `l` is lowercase.
pub(crate) fn needs_payment(l: &str) -> bool {
    // one provider answers an empty account with a plain 400 (pm-providers http.rs)
    l.contains("http 402") || l.contains("payment required") || l.contains("payment_required") || l.contains("credit balance is too low")
}

/// Map an engine error string to a `chat.error` kind. A 402 is `payment_required` (the model is not free on this
/// account: waiting does not help), not `rate_limit`.
pub fn error_kind(msg: &str) -> &'static str {
    let l = msg.to_lowercase();
    if l.starts_with("rate limited: ") {
        // the last model tried is only busy, whatever an earlier one of the same run answered: waiting helps
        "rate_limit"
    } else if needs_payment(&l) {
        "payment_required"
    } else if l.contains("rate limit") || l.contains("rate-limit") || l.contains("429") || l.contains("quota") {
        "rate_limit"
    } else if (l.contains("context") && (l.contains("long") || l.contains("length") || l.contains("window"))) || l.contains("http 413") {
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

/// `usage` and `polymindStats` (`{ttftMs?, durationMs, tokensPerSecond?}`) of an answer from its stored stats.
/// Tokens per second count the output after the first token arrived.
pub fn stats_wire(stored: &Value) -> Option<(Value, Value)> {
    let input = stored["inputTokens"].as_u64()?;
    let output = stored["outputTokens"].as_u64().unwrap_or(0);
    let duration = stored["durationMs"].as_u64().unwrap_or(0);
    let ttft = stored["ttftMs"].as_u64();
    let usage = usage_json(&Usage { input_tokens: input, output_tokens: output, ..Default::default() });
    let mut stats = json!({ "durationMs": duration });
    if let Some(t) = ttft {
        stats["ttftMs"] = json!(t);
    }
    let gen_ms = duration.saturating_sub(ttft.unwrap_or(0));
    if output > 0 && gen_ms > 0 {
        let tps = output as f64 * 1000.0 / gen_ms as f64;
        stats["tokensPerSecond"] = json!((tps * 10.0).round() / 10.0);
    }
    Some((usage, stats))
}

pub fn usage_json(u: &Usage) -> Value {
    json!({
        "input": u.input_tokens,
        "output": u.output_tokens,
        "cacheRead": u.cached_input_tokens,
        "cacheWrite": 0,
        // provider-reported counts: a bogus huge value must not panic (debug) or wrap
        "totalTokens": u.input_tokens.saturating_add(u.output_tokens),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_carries_its_usage_and_speed() {
        let (usage, stats) = stats_wire(&json!({ "inputTokens": 1200, "outputTokens": 300, "ttftMs": 500, "durationMs": 3500 })).unwrap();
        assert_eq!(usage["totalTokens"], 1500);
        assert_eq!(stats["ttftMs"], 500);
        assert_eq!(stats["tokensPerSecond"], 100.0);
        assert!(stats_wire(&Value::Null).is_none());
        let mut m = Message::assistant_text("hi");
        m.model = Some("p/m".parse().unwrap());
        let o = ConvertOpts { meta: Some(json!({ "stats": { "inputTokens": 10, "outputTokens": 0, "durationMs": 20 } })), ..Default::default() };
        let v = &convert_message(&m, &o)[0];
        assert_eq!((v["provider"].as_str(), v["usage"]["input"].as_u64()), (Some("p"), Some(10)));
        assert!(v["polymindStats"].get("tokensPerSecond").is_none(), "no output, no speed");
    }

    #[test]
    fn a_large_screenshot_survives_a_reload() {
        let three_mb = "A".repeat(4_000_000); // a 3 MB PNG as base64
        let mut m = Message::new(Role::User, vec![ContentPart::Image { media_type: "image/png".into(), data_base64: three_mb.clone() }]);
        let out = convert_message(&m, &ConvertOpts::default());
        assert_eq!(out[0]["content"][0]["type"], "image", "a 3 MB image is kept");
        // several big images in one message: the first ones are kept, the rest are named, the frame stays small
        m.parts = (0..6).map(|_| ContentPart::Image { media_type: "image/png".into(), data_base64: three_mb.clone() }).collect();
        let out = convert_message(&m, &ConvertOpts::default());
        let kinds: Vec<&str> = out[0]["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds.iter().filter(|k| **k == "image").count(), 4, "{kinds:?}");
        assert!(out[0].to_string().len() < 20_000_000);
    }

    #[test]
    fn a_route_with_two_switches_counts_them_and_keeps_each_reason() {
        let stored = json!({ "from": "a/x", "to": "c/z", "reasonCode": "rate_limit", "hops": [
            { "from": "a/x", "to": "b/y", "reasonCode": "rate_limit" },
            { "from": "b/y", "to": "c/z", "reasonCode": "server_error" },
        ] });
        let en = route_wire(&stored, false).unwrap();
        assert_eq!(en["fallbacks"], 2);
        assert_eq!(en["summary"], "Answered by c/z after 2 fallbacks");
        assert_eq!(en["hops"][1]["reason"], "its provider returned a server error");
        let m = en["message"].as_str().unwrap();
        assert!(m.starts_with("c/z is answering after 2 fallbacks: a/x was skipped") && m.contains("b/y was skipped because its provider"), "{m}");
        let tr = route_wire(&stored, true).unwrap();
        assert_eq!(tr["summary"], "Yanıtı c/z verdi (2 model atlandı)");
        let m = tr["message"].as_str().unwrap();
        assert!(m.contains("2 model atlandı") && !m.contains("skipped") && !m.contains("fallback"), "{m}");
        // a fact stored before hops existed is one switch
        let old = route_wire(&json!({ "from": "a/x", "to": "b/y", "reasonCode": "no_key" }), false).unwrap();
        assert_eq!((old["fallbacks"].as_u64(), old["summary"].as_str()), (Some(1), Some("Answered by b/y after 1 fallback")));
        assert_eq!(old["message"], "b/y is answering: a/x was skipped because it has no usable key.");
    }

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
        assert!(aa.edit_project);
        assert!(parse_permission_mode("bogus").is_none());
    }

    #[test]
    fn a_permission_mode_of_a_chat_wins_over_the_global_rules() {
        let v = json!({ "id": "s", "title": "t", "kind": SessionKind::Chat, "target": RouteTarget::Auto { tags: vec![] }, "createdAt": 1, "updatedAt": 1 });
        let mut meta: SessionMeta = serde_json::from_value(v).unwrap();
        let open = AutoApprove { yolo: true, mcp: true, network: true, mcp_tool_allowlist: vec!["mcp__a__b".into()], ..AutoApprove::default() };
        for global in [open, AutoApprove::default()] {
            for mode in ["read-only", "guarded", "workspace", "full"] {
                let (m, aa) = parse_permission_mode(mode).unwrap();
                (meta.mode, meta.auto_approve) = (m, Some(aa));
                assert_eq!(permission_mode(&meta, &global), mode, "the row shows what was chosen");
                let eff = effective_auto_approve(&meta, &global);
                assert_eq!(eff.yolo, mode == "full");
                assert!(!eff.mcp && !eff.network && eff.mcp_tool_allowlist.is_empty(), "{mode}");
            }
        }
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
    fn a_reloaded_tool_result_keeps_its_stopped_or_timed_out_outcome() {
        let r = |id: &str, content: &str| ContentPart::ToolResult { call_id: id.into(), name: "bash".into(), content: content.into(), is_error: true };
        let m = Message::new(
            Role::Tool,
            vec![
                r("a", "The user denied permission to run `bash`. Reason: run cancelled"),
                r("b", "The user denied permission to run `bash`. Reason: approval expired"),
                r("c", "The user denied permission to run `bash`."),
                r("d", "exit 1"),
            ],
        );
        let out = convert_message(&m, &ConvertOpts::default());
        assert_eq!(out[0]["details"]["polymindOutcome"], "stopped");
        assert_eq!(out[1]["details"]["polymindOutcome"], "timed-out");
        assert_eq!(out[2]["details"]["polymindOutcome"], "denied");
        assert!(out[3].get("details").is_none());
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
    fn expanded_commands_show_what_the_user_typed() {
        assert_eq!(command_display("Explore this codebase and create an `AGENTS.md` file at the project root that ...").as_deref(), Some("/init"));
        assert_eq!(command_display("Explore this codebase and create an `AGENTS.md` file at the root.\n\nExtra instructions: keep it short").as_deref(), Some("/init keep it short"));
        assert_eq!(command_display("Review the uncommitted changes in this repository. Run `git status`...\n\nFocus: auth").as_deref(), Some("/review auth"));
        assert_eq!(command_display("Do deep planning for the following task. Work in these steps ...\n\nTask:\nadd caching").as_deref(), Some("/deep-planning add caching"));
        assert!(command_display("hello").is_none());
    }

    #[test]
    fn text_files_become_a_chip() {
        let m = Message::new(Role::User, vec![ContentPart::File { path: "/tmp/x/note.txt".into(), text: "hello".into() }]);
        let v = convert_message(&m, &ConvertOpts::default());
        let b = &v[0]["content"][0];
        assert_eq!(b["type"], "attachment");
        assert_eq!(b["attachment"]["label"], "note.txt");
        assert_eq!(b["attachment"]["kind"], "document");
        assert!(b["attachment"]["url"].as_str().unwrap().starts_with("data:text/plain;base64,"));
        assert!(!v[0].to_string().contains("[file:"));
    }

    #[test]
    fn stopped_answer_is_not_a_finished_one() {
        let m = Message::assistant_text("half an ans");
        let done = &convert_message(&m, &ConvertOpts::default())[0];
        assert_eq!(done["stopReason"], "stop");
        assert!(done.get("openclawAbort").is_none());
        let meta = json!({ "stop": "aborted" });
        let o = ConvertOpts { meta: Some(meta), run_id: Some("R".into()), ..Default::default() };
        let v = &convert_message(&m, &o)[0];
        assert_eq!(v["stopReason"], "aborted");
        assert_eq!(v["openclawAbort"]["aborted"], true);
        assert_eq!(v["openclawAbort"]["runId"], "R");
        assert_eq!(v["content"][0]["text"], "half an ans");
        // a stopped turn that had started a tool call is still a stopped answer
        let mut c = Message::assistant_text("x");
        c.parts.push(ContentPart::ToolCall { id: "c".into(), name: "bash".into(), arguments: json!({}) });
        assert_eq!(convert_message(&c, &ConvertOpts { meta: Some(json!({ "stop": "aborted" })), ..Default::default() })[0]["stopReason"], "aborted");
    }

    #[test]
    fn a_question_stopped_before_its_answer_says_so_after_a_reload() {
        // S1-33: pm-engine stores `unanswered: "stopped"` on the user message when Stop came before any answer
        let q = Message::new(Role::User, vec![ContentPart::Text { text: "why?".into() }]);
        assert_eq!(pm_engine::msgmeta::UNANSWERED, "unanswered");
        let meta = json!({ "unanswered": "stopped" });
        let v = &convert_message(&q, &ConvertOpts { meta: Some(meta), ..Default::default() })[0];
        assert_eq!(v["role"], "user");
        assert_eq!(v["polymindUnanswered"], "stopped");
        assert_eq!(v["content"][0]["text"], "why?");
        // an answered question carries no marker
        assert!(convert_message(&q, &ConvertOpts::default())[0].get("polymindUnanswered").is_none());
    }

    #[test]
    fn fallback_is_reported_with_a_reason() {
        assert_eq!(fallback_reason_code("rate limited: slow down"), "rate_limit");
        assert_eq!(fallback_reason_code("quota exhausted: x"), "rate_limit");
        assert_eq!(fallback_reason_code("authentication failed: bad key"), "auth");
        assert_eq!(fallback_reason_code("model not found: gone"), "model_unavailable");
        assert_eq!(fallback_reason_code("network error: timed out waiting for the first token"), "network");
        assert_eq!(fallback_reason_code("server error (503): busy"), "server_error");
        assert_eq!(fallback_reason_code("a/b: cooling down after a rate limit"), "cooling_down");
        assert_eq!(fallback_reason_code("router fallback"), "unavailable");
        let mut m = Message::assistant_text("hi");
        m.model = Some(ModelRef::new("b", "y"));
        let meta = json!({ "route": { "from": "a/x", "to": "b/y", "reasonCode": "rate_limit" } });
        let v = &convert_message(&m, &ConvertOpts { meta: Some(meta.clone()), ..Default::default() })[0];
        assert_eq!(v["polymindRoute"]["requested"], "a/x");
        assert_eq!(v["polymindRoute"]["answered"], "b/y");
        assert_eq!(v["polymindRoute"]["reasonCode"], "rate_limit");
        assert_eq!(v["stopReason"], "stop");
        let t = &convert_message(&m, &ConvertOpts { meta: Some(meta), turkish: true, ..Default::default() })[0];
        let msg = t["polymindRoute"]["message"].as_str().unwrap();
        assert!(msg.starts_with("Yanıtı b/y veriyor") && msg.contains("hız sınırına"), "{msg}");
        // the provider's own error text never reaches the notice
        let raw = "rate limited: {\"error\":\"secret account detail\"}";
        assert!(!fallback_notice("a/x", "b/y", fallback_reason_code(raw), false).contains("secret"));
        assert!(route_wire(&json!({ "from": "", "to": "b/y" }), false).is_none());
    }

    #[test]
    fn notes_about_cut_parts_follow_the_window() {
        let convert = |m: &Message, turkish: bool| convert_message(m, &ConvertOpts { turkish, tool_result_max_chars: Some(3), ..Default::default() }).remove(0);
        let image = |n: usize| ContentPart::Image { media_type: "image/png".into(), data_base64: "A".repeat(n) };
        let file = |n: usize| ContentPart::File { path: "/x/a.txt".into(), text: "a".repeat(n) };

        let m = Message::new(Role::User, vec![image(MAX_INLINE_IMAGE_B64 + 1)]);
        assert!(has_cut_parts(&m));
        assert_eq!(convert(&m, false)["content"][0]["text"], "[image omitted: image/png, too large for history]");
        assert_eq!(convert(&m, true)["content"][0]["text"], "[görsel gösterilmiyor: image/png, geçmiş için çok büyük]");

        let m = Message::new(Role::User, vec![file(MAX_FILE_TEXT + 1)]);
        assert!(has_cut_parts(&m));
        for (turkish, end) in [(false, "a\n[truncated]"), (true, "a\n[kısaltıldı]")] {
            let v = convert(&m, turkish);
            let url = v["content"][0]["attachment"]["url"].as_str().unwrap();
            let raw = base64::engine::general_purpose::STANDARD.decode(url.rsplit(',').next().unwrap()).unwrap();
            assert!(String::from_utf8(raw).unwrap().ends_with(end), "{end}");
        }

        let r = ContentPart::ToolResult { call_id: "a".into(), name: "bash".into(), content: "abcdef".into(), is_error: false };
        let m = Message::new(Role::Tool, vec![r]);
        assert_eq!(convert(&m, false)["content"][0]["text"], "abc\n[truncated]");
        assert_eq!(convert(&m, true)["content"][0]["text"], "abc\n[kısaltıldı]");

        let m = Message::new(Role::User, vec![image(10), file(MAX_FILE_TEXT)]);
        assert!(!has_cut_parts(&m));
        assert_eq!(convert(&m, true)["content"], convert(&m, false)["content"]);
    }

    #[test]
    fn error_kinds() {
        assert_eq!(error_kind("rate limited: slow down"), "rate_limit");
        assert_eq!(error_kind("context too long"), "context_length");
        assert_eq!(error_kind("boom"), "unknown");
        // a 402 is "not free on this account", never a rate limit (the router wraps it as a quota error)
        assert_eq!(error_kind("quota exhausted: 1 attempt: a/x: quota exhausted: HTTP 402: Payment Required"), "payment_required");
        assert_eq!(error_kind("quota exhausted: insufficient_quota"), "rate_limit");
        assert_eq!(error_kind("quota exhausted: HTTP 400: Your credit balance is too low"), "payment_required");
        // a run that tried a 402 model first and a busy one last: waiting helps
        assert_eq!(error_kind("rate limited: all 2 attempt(s) failed: a/x: quota exhausted: HTTP 402: x; b/y: rate limited: HTTP 429: x"), "rate_limit");
        assert_eq!(error_kind("server error (413): HTTP 413: Request too large"), "context_length");
        assert_eq!(fallback_reason_code("quota exhausted: HTTP 402: x"), "payment_required");
        assert_eq!(fallback_reason_code("context too long: HTTP 413: x"), "context_too_long");
        assert!(fallback_notice("a/x", "b/y", "payment_required", true).contains("ücretsiz değil"));
    }

    #[test]
    fn huge_usage_does_not_overflow() {
        let u = Usage { input_tokens: u64::MAX, output_tokens: 5, ..Default::default() };
        assert_eq!(usage_json(&u)["totalTokens"], u64::MAX);
    }
}
