//! Anthropic Messages API provider.

use std::sync::Arc;

use pm_types::*;
use serde_json::{json, Value};

use crate::http::{build_client, get_json, map_http_error, send_checked, with_extra_headers};
use crate::models::*;
use crate::stream::{cancelled_stream, drive, parse_tool_args, Decoder, Frame, Framing};

pub struct AnthropicProvider {
    cfg: ProviderConfig,
    key: Option<String>,
    client: reqwest::Client,
}

impl AnthropicProvider {
    pub fn new(cfg: ProviderConfig, key: Option<String>) -> Arc<Self> {
        Arc::new(Self { cfg, key: key.filter(|k| !k.trim().is_empty()), client: build_client() })
    }

    fn root(&self) -> String {
        let b = self.cfg.base_url.clone().unwrap_or_else(|| "https://api.anthropic.com".into());
        let b = b.trim_end_matches('/');
        b.strip_suffix("/v1").unwrap_or(b).to_string()
    }

    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut rb = rb.header("anthropic-version", "2023-06-01");
        if let Some(k) = &self.key {
            // `Authorization: Bearer` is the primary scheme (works for API keys, OAuth/proxy tokens).
            // Console API keys additionally get the legacy `x-api-key` header (verified live: the
            // API accepts either, and evaluates x-api-key first when both are present).
            rb = rb.bearer_auth(k);
            if k.starts_with("sk-ant-api") {
                rb = rb.header("x-api-key", k.as_str());
            }
        }
        with_extra_headers(rb, &self.cfg.extra_headers)
    }
}

fn thinking_budget(r: ReasoningEffort) -> u32 {
    match r {
        ReasoningEffort::Low => 2_000,
        ReasoningEffort::Medium => 8_000,
        ReasoningEffort::High => 24_000,
    }
}

fn nonempty_tool_result(s: &str) -> &str {
    if s.is_empty() {
        "(no output)"
    } else {
        s
    }
}

/// Map messages. Consecutive messages of the same API role are merged.
pub fn map_messages(messages: &[Message]) -> Vec<Value> {
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for m in messages {
        let role = match m.role {
            Role::Assistant => "assistant",
            Role::System => continue,
            _ => "user",
        };
        let mut tool_results = Vec::new();
        let mut blocks = Vec::new();
        for p in &m.parts {
            match p {
                ContentPart::Text { text } if !text.trim().is_empty() => blocks.push(json!({"type": "text", "text": text})),
                ContentPart::File { path, text } => blocks.push(json!({"type": "text", "text": format!("<file path=\"{path}\">\n{text}\n</file>")})),
                ContentPart::Image { media_type, data_base64 } => {
                    blocks.push(json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data_base64}}))
                }
                ContentPart::Thinking { text, signature: Some(sig) } if role == "assistant" => {
                    blocks.push(json!({"type": "thinking", "thinking": text, "signature": sig}))
                }
                ContentPart::ToolCall { id, name, arguments } if role == "assistant" => {
                    let input = if arguments.is_object() { arguments.clone() } else { json!({}) };
                    blocks.push(json!({"type": "tool_use", "id": id, "name": name, "input": input}))
                }
                ContentPart::ToolResult { call_id, content, is_error, .. } => {
                    let mut b = json!({"type": "tool_result", "tool_use_id": call_id, "content": nonempty_tool_result(content)});
                    if *is_error {
                        b["is_error"] = json!(true);
                    }
                    tool_results.push(b);
                }
                _ => {}
            }
        }
        // tool_result blocks must come first in the user turn
        let mut all = tool_results;
        all.extend(blocks);
        if all.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some((r, v)) if r == role => v.extend(all),
            _ => out.push((role.to_string(), all)),
        }
    }
    out.into_iter().map(|(r, c)| json!({"role": r, "content": c})).collect()
}

pub fn build_body(req: &ChatRequest) -> Value {
    let thinking = req.reasoning.map(thinking_budget);
    let mut max_tokens = req.max_tokens.unwrap_or(8192);
    if let Some(b) = thinking {
        if max_tokens <= b {
            max_tokens = b + 4096;
        }
    }
    let mut body = json!({
        "model": req.model,
        "max_tokens": max_tokens,
        "messages": map_messages(&req.messages),
        "stream": true,
    });
    let mut system = req.system.clone().unwrap_or_default();
    if req.json_mode {
        if !system.is_empty() {
            system.push_str("\n\n");
        }
        system.push_str("Respond with a single valid JSON object and nothing else.");
    }
    if !system.trim().is_empty() {
        body["system"] = json!([{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}]);
    }
    if !req.tools.is_empty() {
        let n = req.tools.len();
        let tools: Vec<Value> = req
            .tools
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut v = json!({"name": t.name, "description": t.description, "input_schema": t.input_schema});
                if i + 1 == n {
                    v["cache_control"] = json!({"type": "ephemeral"});
                }
                v
            })
            .collect();
        body["tools"] = Value::Array(tools);
    }
    if let Some(b) = thinking {
        body["thinking"] = json!({"type": "enabled", "budget_tokens": b});
    } else {
        // Current Claude models reject requests that set both `temperature` and `top_p`;
        // temperature is the more common knob, so it wins when both are given.
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        } else if let Some(t) = req.top_p {
            body["top_p"] = json!(t);
        }
    }
    if !req.stop.is_empty() {
        body["stop_sequences"] = json!(req.stop);
    }
    body
}

#[derive(Default)]
struct Block {
    kind: String,
    id: String,
    name: String,
    args: String,
}

#[derive(Default)]
pub struct AnthropicDecoder {
    blocks: std::collections::HashMap<u64, Block>,
    usage: Usage,
    stop: Option<String>,
    done: bool,
}

impl AnthropicDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn absorb_usage(&mut self, u: &Value, start: bool) {
        let g = |k: &str| u.get(k).and_then(|x| x.as_u64());
        let cache_read = g("cache_read_input_tokens");
        let cache_create = g("cache_creation_input_tokens");
        if start {
            let input = g("input_tokens").unwrap_or(0);
            self.usage.cached_input_tokens = cache_read.unwrap_or(0);
            self.usage.input_tokens = input + cache_read.unwrap_or(0) + cache_create.unwrap_or(0);
        } else if let Some(i) = g("input_tokens") {
            let total = i + cache_read.unwrap_or(self.usage.cached_input_tokens) + cache_create.unwrap_or(0);
            if total > self.usage.input_tokens {
                self.usage.input_tokens = total;
            }
        }
        if let Some(o) = g("output_tokens") {
            self.usage.output_tokens = o;
        }
    }

    fn finish_events(&mut self) -> Vec<StreamEvent> {
        self.done = true;
        let reason = match self.stop.as_deref() {
            Some("tool_use") => StopReason::ToolUse,
            // the window filled up before `max_tokens`: the answer is cut off the same way
            Some("max_tokens" | "model_context_window_exceeded") => StopReason::MaxTokens,
            Some("stop_sequence") => StopReason::StopSequence,
            // the model declined (streaming classifiers): not a normal end of turn, same as
            // OpenAI `content_filter` and Gemini `SAFETY`
            Some("refusal") => StopReason::Error,
            _ => StopReason::EndTurn,
        };
        let mut out = Vec::new();
        if self.usage.input_tokens > 0 || self.usage.output_tokens > 0 {
            out.push(StreamEvent::Usage { usage: self.usage });
        }
        out.push(StreamEvent::Done { stop_reason: reason });
        out
    }
}

pub fn map_error_event(v: &Value) -> ProviderError {
    let e = v.get("error").unwrap_or(v);
    let ty = e.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let msg = e.get("message").and_then(|m| m.as_str()).unwrap_or("anthropic error").to_string();
    let status = match ty {
        "authentication_error" => 401,
        "permission_error" => 403,
        "not_found_error" => 404,
        "request_too_large" => 413,
        "rate_limit_error" => 429,
        "overloaded_error" => 529,
        "api_error" => 500,
        "invalid_request_error" => 400,
        _ => 0,
    };
    let body = json!({"error": {"message": msg}}).to_string();
    if status == 0 {
        ProviderError::Other { message: msg }
    } else {
        map_http_error(status, &Default::default(), &body)
    }
}

impl Decoder for AnthropicDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let Ok(v) = serde_json::from_str::<Value>(f.data.trim()) else { return Ok(vec![]) };
        let ty = v.get("type").and_then(|t| t.as_str()).or(f.event.as_deref()).unwrap_or("");
        let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0);
        let mut out = Vec::new();
        match ty {
            "message_start" => {
                if let Some(u) = v.pointer("/message/usage") {
                    self.absorb_usage(u, true);
                }
            }
            "content_block_start" => {
                let cb = v.get("content_block").cloned().unwrap_or(Value::Null);
                let kind = cb.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let mut b = Block { kind: kind.clone(), ..Default::default() };
                if kind == "tool_use" {
                    b.id = cb.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
                    b.name = cb.get("name").and_then(|i| i.as_str()).unwrap_or("").to_string();
                    out.push(StreamEvent::ToolCallStart { id: b.id.clone(), name: b.name.clone() });
                } else if kind == "text" {
                    if let Some(t) = cb.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                        out.push(StreamEvent::TextDelta { text: t.to_string() });
                    }
                }
                self.blocks.insert(idx, b);
            }
            "content_block_delta" => {
                let d = v.get("delta").cloned().unwrap_or(Value::Null);
                match d.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = d.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                            out.push(StreamEvent::TextDelta { text: t.to_string() });
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = d.get("thinking").and_then(|t| t.as_str()) {
                            out.push(StreamEvent::ThinkingDelta { text: t.to_string(), signature: None });
                        }
                    }
                    "signature_delta" => {
                        if let Some(s) = d.get("signature").and_then(|t| t.as_str()) {
                            out.push(StreamEvent::ThinkingDelta { text: String::new(), signature: Some(s.to_string()) });
                        }
                    }
                    "input_json_delta" => {
                        let piece = d.get("partial_json").and_then(|t| t.as_str()).unwrap_or("");
                        if let Some(b) = self.blocks.get_mut(&idx) {
                            if b.kind == "tool_use" {
                                b.args.push_str(piece);
                                if !piece.is_empty() {
                                    out.push(StreamEvent::ToolCallDelta { id: b.id.clone(), arguments_delta: piece.to_string() });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let Some(b) = self.blocks.remove(&idx) {
                    if b.kind == "tool_use" {
                        out.push(StreamEvent::ToolCallEnd { id: b.id, name: b.name, arguments: parse_tool_args(&b.args) });
                    }
                }
            }
            "message_delta" => {
                if let Some(s) = v.pointer("/delta/stop_reason").and_then(|s| s.as_str()) {
                    self.stop = Some(s.to_string());
                }
                if let Some(u) = v.get("usage") {
                    self.absorb_usage(u, false);
                }
            }
            "message_stop" => out.extend(self.finish_events()),
            "error" => return Err(map_error_event(&v)),
            _ => {}
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            return vec![];
        }
        let mut out = Vec::new();
        let mut rest: Vec<_> = std::mem::take(&mut self.blocks).into_iter().collect();
        rest.sort_by_key(|(i, _)| *i);
        for (_, b) in rest {
            if b.kind == "tool_use" {
                out.push(StreamEvent::ToolCallEnd { id: b.id, name: b.name, arguments: parse_tool_args(&b.args) });
            }
        }
        out.extend(self.finish_events());
        out
    }
}

pub fn parse_models(cfg: &ProviderConfig, v: &Value) -> Vec<ModelInfo> {
    let Some(arr) = v.get("data").and_then(|d| d.as_array()) else { return vec![] };
    arr.iter()
        .filter_map(|e| {
            let id = e.get("id").and_then(|i| i.as_str())?;
            let mut m = base_info(&cfg.id, id);
            if let Some(n) = e.get("display_name").and_then(|n| n.as_str()) {
                m.display_name = n.to_string();
            }
            m.context_window = Some(200_000);
            m.capabilities = Capabilities { tools: true, vision: true, reasoning: !id.contains("haiku-3"), streaming: true, json_mode: false };
            m.input_modalities = vec![Modality::Text, Modality::Image, Modality::File];
            derive_tags(&mut m);
            Some(m)
        })
        .collect()
}

#[async_trait::async_trait]
impl Provider for AnthropicProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let url = format!("{}/v1/models?limit=1000", self.root());
        match get_json(self.auth(self.client.get(url))).await {
            Ok(v) => {
                let merged = merge_with_defaults(parse_models(&self.cfg, &v), &self.cfg);
                if merged.is_empty() {
                    Err(ProviderError::other("provider returned no models"))
                } else {
                    Ok(merged)
                }
            }
            Err(e @ ProviderError::Auth { .. }) => Err(e),
            Err(e) => {
                let d = defaults_only(&self.cfg);
                if d.is_empty() {
                    Err(e)
                } else {
                    Ok(d)
                }
            }
        }
    }

    async fn chat_stream(&self, req: ChatRequest, cancel: CancellationToken) -> Result<ChatStream, ProviderError> {
        let url = format!("{}/v1/messages", self.root());
        let rb = self.auth(self.client.post(url)).header("accept", "text/event-stream").json(&build_body(&req));
        match send_checked(rb, &cancel).await? {
            None => Ok(cancelled_stream()),
            Some(resp) => Ok(drive(resp, Framing::Sse, AnthropicDecoder::new(), cancel)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::replay;

    fn ev(name: &str, data: Value) -> String {
        format!("event: {name}\ndata: {data}\n\n")
    }

    fn fixture() -> String {
        [
            ev("message_start", json!({"type":"message_start","message":{"usage":{"input_tokens":12,"cache_read_input_tokens":100,"output_tokens":1}}})),
            ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}})),
            ev("ping", json!({"type":"ping"})),
            ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}})),
            ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"SIG"}})),
            ev("content_block_stop", json!({"type":"content_block_stop","index":0})),
            ev("content_block_start", json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}})),
            ev("content_block_delta", json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hi"}})),
            ev("content_block_stop", json!({"type":"content_block_stop","index":1})),
            ev("content_block_start", json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tu1","name":"read","input":{}}})),
            ev("content_block_delta", json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"pa"}})),
            ev("content_block_delta", json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"th\":\"x\"}"}})),
            ev("content_block_stop", json!({"type":"content_block_stop","index":2})),
            ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}})),
            ev("message_stop", json!({"type":"message_stop"})),
        ]
        .concat()
    }

    #[test]
    fn full_stream() {
        let fx = fixture();
        for chunk in [3, 1000] {
            let evs = replay(Framing::Sse, AnthropicDecoder::new(), &fx, chunk).unwrap();
            assert_eq!(evs[0], StreamEvent::ThinkingDelta { text: "hm".into(), signature: None });
            assert_eq!(evs[1], StreamEvent::ThinkingDelta { text: String::new(), signature: Some("SIG".into()) });
            assert_eq!(evs[2], StreamEvent::TextDelta { text: "Hi".into() });
            assert_eq!(evs[3], StreamEvent::ToolCallStart { id: "tu1".into(), name: "read".into() });
            assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "tu1".into(), name: "read".into(), arguments: json!({"path": "x"}) }));
            let n = evs.len();
            assert!(matches!(evs[n - 2], StreamEvent::Usage { usage } if usage.input_tokens == 112 && usage.cached_input_tokens == 100 && usage.output_tokens == 42));
            assert_eq!(evs[n - 1], StreamEvent::Done { stop_reason: StopReason::ToolUse });
        }
    }

    #[test]
    fn error_event() {
        let fx = ev("error", json!({"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}));
        let e = replay(Framing::Sse, AnthropicDecoder::new(), &fx, 50).unwrap_err();
        assert!(matches!(e, ProviderError::Server { status: 529, .. }));
    }

    #[test]
    fn request_mapping() {
        let msgs = vec![
            Message::user_text("hi"),
            Message::new(
                Role::Assistant,
                vec![
                    ContentPart::Thinking { text: "t".into(), signature: Some("S".into()) },
                    ContentPart::Thinking { text: "nosig".into(), signature: None },
                    ContentPart::ToolCall { id: "a".into(), name: "n".into(), arguments: json!({"x": 1}) },
                ],
            ),
            Message::new(Role::Tool, vec![ContentPart::ToolResult { call_id: "a".into(), name: "n".into(), content: "".into(), is_error: true }]),
            Message::user_text("more"),
        ];
        let req = ChatRequest {
            model: "claude".into(),
            system: Some("sys".into()),
            messages: msgs,
            tools: vec![
                ToolSpec { name: "n".into(), description: "d".into(), input_schema: json!({"type":"object"}) },
                ToolSpec { name: "m".into(), description: "d".into(), input_schema: json!({"type":"object"}) },
            ],
            reasoning: Some(ReasoningEffort::Medium),
            temperature: Some(0.5),
            ..Default::default()
        };
        let b = build_body(&req);
        assert_eq!(b["thinking"]["budget_tokens"], 8000);
        assert!(b.get("temperature").is_none());
        assert_eq!(b["system"][0]["cache_control"]["type"], "ephemeral");
        assert!(b["tools"][0].get("cache_control").is_none());
        assert_eq!(b["tools"][1]["cache_control"]["type"], "ephemeral");
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[1]["content"].as_array().unwrap().len(), 2);
        assert_eq!(m[2]["content"][0]["type"], "tool_result");
        assert_eq!(m[2]["content"][0]["is_error"], true);
        assert_eq!(m[2]["content"][1]["text"], "more");
        assert!(b["max_tokens"].as_u64().unwrap() > 8000);
    }

    #[test]
    fn stop_reasons() {
        for (wire, want) in [
            ("end_turn", StopReason::EndTurn),
            ("max_tokens", StopReason::MaxTokens),
            ("model_context_window_exceeded", StopReason::MaxTokens),
            ("stop_sequence", StopReason::StopSequence),
            ("refusal", StopReason::Error),
            ("pause_turn", StopReason::EndTurn),
        ] {
            let fx = [
                ev("message_start", json!({"type":"message_start","message":{"usage":{"input_tokens":3,"output_tokens":1}}})),
                ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason": wire},"usage":{"output_tokens":2}})),
                ev("message_stop", json!({"type":"message_stop"})),
            ]
            .concat();
            let evs = replay(Framing::Sse, AnthropicDecoder::new(), &fx, 11).unwrap();
            assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: want }), "{wire}");
        }
    }

    #[test]
    fn cut_stream_closes_open_tool_call_once() {
        let fx = [
            ev("message_start", json!({"type":"message_start","message":{"usage":{"input_tokens":3,"output_tokens":1}}})),
            ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t","name":"ls","input":{}}})),
            ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"d\":1}"}})),
        ]
        .concat();
        let evs = replay(Framing::Sse, AnthropicDecoder::new(), &fx, 5).unwrap();
        let ends = evs.iter().filter(|e| matches!(e, StreamEvent::ToolCallEnd { .. })).count();
        assert_eq!(ends, 1);
        assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "t".into(), name: "ls".into(), arguments: json!({"d": 1}) }));
        assert_eq!(evs.iter().filter(|e| matches!(e, StreamEvent::Done { .. })).count(), 1);
    }

    #[test]
    fn temperature_and_top_p_are_not_sent_together() {
        let req = ChatRequest { model: "claude".into(), messages: vec![Message::user_text("hi")], temperature: Some(0.3), top_p: Some(0.9), ..Default::default() };
        let b = build_body(&req);
        assert!(b["temperature"].is_number());
        assert!(b.get("top_p").is_none());
        let req = ChatRequest { model: "claude".into(), messages: vec![Message::user_text("hi")], top_p: Some(0.9), ..Default::default() };
        assert!(build_body(&req).get("top_p").is_some());
    }
}
