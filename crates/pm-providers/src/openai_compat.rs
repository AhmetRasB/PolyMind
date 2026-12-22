//! OpenAI Chat Completions compatible provider (NIM, Groq, OpenRouter, Cerebras,
//! Mistral, DeepSeek, xAI, Together, GitHub Models, HF router, SambaNova,
//! Cloudflare, LM Studio, llama.cpp, vLLM, Jan, Gemini's OpenAI endpoint, ...).

use std::sync::Arc;

use pm_types::*;
use serde_json::{json, Value};

use crate::http::{build_client, get_json, send_checked, with_extra_headers};
use crate::models::*;
use crate::stream::{cancelled_stream, drive, parse_tool_args, Decoder, Frame, Framing};

pub struct OpenAiCompatProvider {
    cfg: ProviderConfig,
    key: Option<String>,
    client: reqwest::Client,
}

impl OpenAiCompatProvider {
    pub fn new(cfg: ProviderConfig, key: Option<String>) -> Arc<Self> {
        Arc::new(Self { cfg, key: key.filter(|k| !k.trim().is_empty()), client: build_client() })
    }

    fn base(&self) -> String {
        self.cfg.base_url.clone().unwrap_or_else(|| "https://api.openai.com/v1".into()).trim_end_matches('/').to_string()
    }

    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let rb = match &self.key {
            Some(k) => rb.bearer_auth(k),
            None => rb,
        };
        with_extra_headers(rb, &self.cfg.extra_headers)
    }
}

// ---------------------------------------------------------------- request mapping

fn data_url(media_type: &str, b64: &str) -> String {
    format!("data:{media_type};base64,{b64}")
}

fn file_text(path: &str, text: &str) -> String {
    format!("<file path=\"{path}\">\n{text}\n</file>")
}

/// Map pm-types messages to OpenAI chat messages.
pub fn map_messages(system: Option<&str>, messages: &[Message]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    if let Some(s) = system.filter(|s| !s.trim().is_empty()) {
        out.push(json!({"role": "system", "content": s}));
    }
    for m in messages {
        match m.role {
            Role::System => {
                let t = m.text();
                if !t.is_empty() {
                    out.push(json!({"role": "system", "content": t}));
                }
            }
            Role::Assistant => {
                let mut text = String::new();
                let mut calls = Vec::new();
                for p in &m.parts {
                    match p {
                        ContentPart::Text { text: t } => text.push_str(t),
                        ContentPart::ToolCall { id, name, arguments } => calls.push(json!({
                            "id": id,
                            "type": "function",
                            "function": {"name": name, "arguments": arguments_string(arguments)},
                        })),
                        _ => {}
                    }
                }
                if text.is_empty() && calls.is_empty() {
                    continue;
                }
                let mut msg = json!({"role": "assistant", "content": text});
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::Array(calls);
                }
                out.push(msg);
            }
            Role::User | Role::Tool => {
                // tool results first (they must directly follow the assistant tool_calls)
                for p in &m.parts {
                    if let ContentPart::ToolResult { call_id, content, is_error, .. } = p {
                        let c = if *is_error && !content.starts_with("Error") { format!("Error: {content}") } else { content.clone() };
                        out.push(json!({"role": "tool", "tool_call_id": call_id, "content": c}));
                    }
                }
                let mut blocks: Vec<Value> = Vec::new();
                let mut has_image = false;
                for p in &m.parts {
                    match p {
                        ContentPart::Text { text } if !text.is_empty() => blocks.push(json!({"type": "text", "text": text})),
                        ContentPart::File { path, text } => blocks.push(json!({"type": "text", "text": file_text(path, text)})),
                        ContentPart::Image { media_type, data_base64 } => {
                            has_image = true;
                            blocks.push(json!({"type": "image_url", "image_url": {"url": data_url(media_type, data_base64)}}));
                        }
                        _ => {}
                    }
                }
                if blocks.is_empty() {
                    continue;
                }
                if has_image {
                    out.push(json!({"role": "user", "content": blocks}));
                } else {
                    let t = blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n\n");
                    out.push(json!({"role": "user", "content": t}));
                }
            }
        }
    }
    out
}

fn arguments_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "{}".into(),
        other => other.to_string(),
    }
}

pub fn map_tools(tools: &[ToolSpec]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.input_schema}})
        })
        .collect()
}

pub fn build_body(cfg: &ProviderConfig, req: &ChatRequest, include_usage: bool) -> Value {
    let base = cfg.base_url.as_deref().unwrap_or("");
    let mut body = json!({
        "model": req.model,
        "messages": map_messages(req.system.as_deref(), &req.messages),
        "stream": true,
    });
    if include_usage {
        body["stream_options"] = json!({"include_usage": true});
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(map_tools(&req.tools));
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(t) = req.top_p {
        body["top_p"] = json!(t);
    }
    if let Some(m) = req.max_tokens {
        let key = if base.contains("api.openai.com") { "max_completion_tokens" } else { "max_tokens" };
        body[key] = json!(m);
    }
    if !req.stop.is_empty() {
        body["stop"] = json!(req.stop);
    }
    if let Some(r) = req.reasoning {
        let e = match r {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
        };
        if base.contains("openrouter.ai") {
            body["reasoning"] = json!({"effort": e});
        } else {
            body["reasoning_effort"] = json!(e);
        }
    }
    if req.json_mode {
        body["response_format"] = json!({"type": "json_object"});
    }
    // Catalog-provided body options (`body.<key>` entries in extraHeaders), e.g.
    // OpenRouter's `provider` routing object. Never overrides core fields.
    for (k, v) in &cfg.extra_headers {
        if let Some(key) = k.strip_prefix(crate::http::EXTRA_BODY_PREFIX) {
            if key.is_empty() || body.get(key).is_some() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(v) {
                body[key] = val;
            }
        }
    }
    body
}

// ---------------------------------------------------------------- stream decoding

#[derive(Default)]
struct Acc {
    provider_index: Option<i64>,
    id: String,
    name: String,
    args: String,
    pending: String,
    started: bool,
}

#[derive(Default)]
pub struct OpenAiDecoder {
    calls: Vec<Acc>,
    finish_reason: Option<String>,
    usage: Option<Usage>,
    any_call: bool,
    done: bool,
}

impl OpenAiDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn acc_for(&mut self, tc: &Value, pos: usize) -> usize {
        let idx = tc.get("index").and_then(|i| i.as_i64());
        let id = tc.get("id").and_then(|i| i.as_str()).unwrap_or("");
        if let Some(i) = idx {
            // newest call with this index: a provider that reuses an index for a second call
            // keeps streaming that second call's argument pieces under the same index
            if let Some(p) = self.calls.iter().rposition(|a| a.provider_index == Some(i)) {
                // same index but a brand new id => a new call from a sloppy provider
                if !id.is_empty() && !self.calls[p].id.is_empty() && self.calls[p].id != id {
                    // fallthrough to create
                } else {
                    return p;
                }
            }
        } else if !self.calls.is_empty() {
            // no index: new call only if a different id shows up
            if id.is_empty() || self.calls.iter().any(|a| a.id == id) {
                if let Some(p) = self.calls.iter().position(|a| a.id == id && !id.is_empty()) {
                    return p;
                }
                return self.calls.len() - 1;
            }
        }
        self.calls.push(Acc { provider_index: idx.or(Some(pos as i64 + self.calls.len() as i64 + 1000)), ..Default::default() });
        self.calls.len() - 1
    }

    fn end_calls(&mut self, out: &mut Vec<StreamEvent>) {
        for mut a in std::mem::take(&mut self.calls) {
            if a.name.is_empty() {
                continue;
            }
            if !a.started {
                if a.id.is_empty() {
                    a.id = format!("call_{}", new_id());
                }
                out.push(StreamEvent::ToolCallStart { id: a.id.clone(), name: a.name.clone() });
                if !a.pending.is_empty() {
                    out.push(StreamEvent::ToolCallDelta { id: a.id.clone(), arguments_delta: std::mem::take(&mut a.pending) });
                }
            }
            out.push(StreamEvent::ToolCallEnd { id: a.id.clone(), name: a.name.clone(), arguments: parse_tool_args(&a.args) });
        }
    }

    fn finish_events(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        self.end_calls(&mut out);
        if let Some(u) = self.usage.take() {
            out.push(StreamEvent::Usage { usage: u });
        }
        let reason = match self.finish_reason.as_deref() {
            Some("length") => StopReason::MaxTokens,
            Some("tool_calls") | Some("function_call") => StopReason::ToolUse,
            Some("stop") | Some("end_turn") | None | Some(_) if self.any_call => StopReason::ToolUse,
            Some("content_filter") => StopReason::Error,
            _ => StopReason::EndTurn,
        };
        self.done = true;
        out.push(StreamEvent::Done { stop_reason: reason });
        out
    }
}

/// Text of a typed content chunk value: a string, `{text}`, or a list of those.
fn chunk_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(chunk_text).collect(),
        Value::Object(o) => o.get("text").map(chunk_text).unwrap_or_default(),
        _ => String::new(),
    }
}

fn content_chunks(chunks: &[Value], out: &mut Vec<StreamEvent>) {
    for c in chunks {
        let ty = c.get("type").and_then(|t| t.as_str()).unwrap_or("text");
        match ty {
            "thinking" | "reasoning" => {
                let t = c.get("thinking").or_else(|| c.get("reasoning")).or_else(|| c.get("text")).map(chunk_text).unwrap_or_default();
                if !t.is_empty() {
                    out.push(StreamEvent::ThinkingDelta { text: t, signature: None });
                }
            }
            "text" | "output_text" => {
                let t = c.get("text").map(chunk_text).unwrap_or_default();
                if !t.is_empty() {
                    out.push(StreamEvent::TextDelta { text: t });
                }
            }
            _ => {}
        }
    }
}

fn u64_at(v: &Value, ptr: &str) -> u64 {
    v.pointer(ptr).and_then(|x| x.as_u64()).unwrap_or(0)
}

pub fn parse_usage(u: &Value) -> Usage {
    let cached = u64_at(u, "/prompt_tokens_details/cached_tokens").max(u64_at(u, "/prompt_cache_hit_tokens")).max(u64_at(u, "/cached_tokens"));
    Usage {
        input_tokens: u64_at(u, "/prompt_tokens").max(u64_at(u, "/input_tokens")),
        output_tokens: u64_at(u, "/completion_tokens").max(u64_at(u, "/output_tokens")),
        cached_input_tokens: cached,
        reasoning_tokens: u64_at(u, "/completion_tokens_details/reasoning_tokens"),
    }
}

impl Decoder for OpenAiDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let data = f.data.trim();
        if data.is_empty() {
            return Ok(vec![]);
        }
        if data == "[DONE]" {
            return Ok(self.finish_events());
        }
        let v: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(_) => return Ok(vec![]), // tolerate keep-alive noise
        };
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            let msg = err.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| err.to_string());
            let num = |k: &str| err.get(k).and_then(|c| c.as_u64().or_else(|| c.as_str().and_then(|s| s.trim().parse::<u64>().ok())));
            let code = num("code").or_else(|| num("status")).unwrap_or(0);
            let body = json!({"error": {"message": msg}}).to_string();
            return Err(if (400..600).contains(&code) {
                crate::http::map_http_error(code as u16, &Default::default(), &body)
            } else {
                ProviderError::Other { message: msg }
            });
        }
        let mut out = Vec::new();
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(parse_usage(u));
        }
        let Some(choice) = v.get("choices").and_then(|c| c.as_array()).and_then(|c| c.first()) else {
            return Ok(out);
        };
        let delta = choice.get("delta").or_else(|| choice.get("message"));
        if let Some(d) = delta {
            if let Some(r) = d.get("reasoning_content").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).or_else(|| d.get("reasoning").and_then(|x| x.as_str()).filter(|s| !s.is_empty())) {
                out.push(StreamEvent::ThinkingDelta { text: r.to_string(), signature: None });
            }
            match d.get("content") {
                Some(Value::String(t)) if !t.is_empty() => out.push(StreamEvent::TextDelta { text: t.clone() }),
                // Mistral reasoning models stream `content` as typed chunks:
                // `[{"type":"thinking","thinking":[{"type":"text","text":".."}]}, {"type":"text","text":".."}]`
                Some(Value::Array(chunks)) => content_chunks(chunks, &mut out),
                _ => {}
            }
            if let Some(tcs) = d.get("tool_calls").and_then(|x| x.as_array()) {
                for (pos, tc) in tcs.iter().enumerate() {
                    let p = self.acc_for(tc, pos);
                    self.any_call = true;
                    let id = tc.get("id").and_then(|i| i.as_str()).unwrap_or("");
                    let func = tc.get("function");
                    let name = func.and_then(|f| f.get("name")).and_then(|n| n.as_str()).unwrap_or("");
                    let args_piece = match func.and_then(|f| f.get("arguments")) {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Null) | None => String::new(),
                        Some(o) => o.to_string(),
                    };
                    let a = &mut self.calls[p];
                    if a.id.is_empty() && !id.is_empty() {
                        a.id = id.to_string();
                    }
                    if a.name.is_empty() && !name.is_empty() {
                        a.name = name.to_string();
                    }
                    a.args.push_str(&args_piece);
                    if a.started {
                        if !args_piece.is_empty() {
                            out.push(StreamEvent::ToolCallDelta { id: a.id.clone(), arguments_delta: args_piece });
                        }
                    } else {
                        a.pending.push_str(&args_piece);
                        if !a.name.is_empty() {
                            if a.id.is_empty() {
                                a.id = format!("call_{}", new_id());
                            }
                            a.started = true;
                            out.push(StreamEvent::ToolCallStart { id: a.id.clone(), name: a.name.clone() });
                            if !a.pending.is_empty() {
                                out.push(StreamEvent::ToolCallDelta { id: a.id.clone(), arguments_delta: std::mem::take(&mut a.pending) });
                            }
                        }
                    }
                }
            }
        }
        if let Some(fr) = choice.get("finish_reason").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            self.finish_reason = Some(fr.to_string());
            self.end_calls(&mut out);
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            return vec![];
        }
        self.finish_events()
    }
}

// ---------------------------------------------------------------- model listing

fn modality_of(s: &str) -> Option<Modality> {
    match s {
        "text" => Some(Modality::Text),
        "image" => Some(Modality::Image),
        "audio" => Some(Modality::Audio),
        "video" => Some(Modality::Video),
        "file" => Some(Modality::File),
        "embedding" | "embeddings" => Some(Modality::Embedding),
        _ => None,
    }
}

fn per_token_to_million(v: &Value) -> Option<f64> {
    let f = match v {
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    if f < 0.0 || !f.is_finite() {
        None
    } else {
        Some(f * 1_000_000.0)
    }
}

/// Parse a `/models` response (OpenAI style `{data:[..]}`, or a bare array).
pub fn parse_models(cfg: &ProviderConfig, v: &Value) -> Vec<ModelInfo> {
    let arr = v.get("data").and_then(|d| d.as_array()).or_else(|| v.get("models").and_then(|d| d.as_array())).or_else(|| v.as_array());
    let Some(arr) = arr else { return vec![] };
    let mut out = Vec::new();
    'models: for e in arr {
        let Some(id) = e.get("id").and_then(|i| i.as_str()).or_else(|| e.get("name").and_then(|i| i.as_str())) else { continue };
        if looks_non_chat(id) {
            continue;
        }
        // Together style `type` ("chat", "language", "code", "image", "embedding", ...). Other
        // providers use the field differently (Mistral: "base" / "fine-tuned"), so only
        // known non-chat kinds are skipped.
        if let Some(t) = e.get("type").and_then(|t| t.as_str()) {
            let t = t.to_ascii_lowercase();
            if matches!(
                t.as_str(),
                "image" | "embedding" | "embeddings" | "moderation" | "rerank" | "audio" | "video" | "transcribe" | "transcription" | "tts" | "speech"
            ) {
                continue;
            }
        }
        // Mistral style `capabilities: {completion_chat: false}` (OCR, embedding, moderation models)
        if e.pointer("/capabilities/completion_chat").and_then(|c| c.as_bool()) == Some(false) {
            continue;
        }
        // Explicit type fields (LLM7 `model_type`, others `object`/`task`): anything not chat-like is skipped.
        for key in ["model_type", "task"] {
            if let Some(t) = e.get(key).and_then(|t| t.as_str()) {
                let t = t.to_ascii_lowercase();
                if matches!(t.as_str(), "embedding" | "embeddings" | "rerank" | "moderation" | "image" | "video" | "audio" | "audio_to_text" | "tts" | "speech" | "text_to_speech" | "transcription" | "text-embedding") {
                    continue 'models;
                }
            }
        }
        // LLM7 / Novita style `modalities: {output: [...]}`
        if let Some(om) = e.pointer("/modalities/output").and_then(|o| o.as_array()) {
            if !om.is_empty() && !om.iter().any(|m| m.as_str() == Some("text")) {
                continue;
            }
        }
        // OpenRouter style output modalities
        if let Some(om) = e.pointer("/architecture/output_modalities").and_then(|o| o.as_array()) {
            if !om.iter().any(|m| m.as_str() == Some("text")) {
                continue;
            }
        }
        let mut m = base_info(&cfg.id, id);
        if let Some(n) = e.get("name").and_then(|n| n.as_str()).or_else(|| e.get("display_name").and_then(|n| n.as_str())) {
            if !n.is_empty() && n != id {
                m.display_name = n.to_string();
            }
        }
        m.description = e.get("description").and_then(|d| d.as_str()).filter(|d| !d.is_empty()).map(|d| d.chars().take(300).collect());
        let ctx = ["context_length", "context_window", "max_model_len", "max_context_length"]
            .iter()
            .find_map(|k| e.get(*k).and_then(|c| c.as_u64()))
            .or_else(|| e.pointer("/top_provider/context_length").and_then(|c| c.as_u64()));
        m.context_window = ctx.map(|c| c.min(u32::MAX as u64) as u32);
        m.max_output = e
            .pointer("/top_provider/max_completion_tokens")
            .and_then(|c| c.as_u64())
            .or_else(|| e.get("max_completion_tokens").and_then(|c| c.as_u64()))
            .or_else(|| e.get("max_output_tokens").and_then(|c| c.as_u64()))
            .map(|c| c.min(u32::MAX as u64) as u32);

        // modalities
        let mut inputs: Vec<Modality> = e
            .pointer("/architecture/input_modalities")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().and_then(modality_of)).collect())
            .unwrap_or_default();
        if inputs.is_empty() {
            if let Some(mo) = e.pointer("/architecture/modality").and_then(|x| x.as_str()) {
                let lhs = mo.split("->").next().unwrap_or("");
                inputs = lhs.split('+').filter_map(modality_of).collect();
            }
        }
        if !inputs.is_empty() {
            m.input_modalities = inputs;
        }
        m.capabilities.vision = m.input_modalities.contains(&Modality::Image);

        // capabilities
        if let Some(sp) = e.get("supported_parameters").and_then(|s| s.as_array()) {
            let has = |k: &str| sp.iter().any(|x| x.as_str() == Some(k));
            m.capabilities.tools = has("tools");
            m.capabilities.reasoning = has("reasoning") || has("include_reasoning");
            m.capabilities.json_mode = has("response_format") || has("structured_outputs");
        }
        // Mistral style `capabilities` object
        if let Some(c) = e.get("capabilities").filter(|c| c.is_object()) {
            if let Some(t) = c.get("function_calling").and_then(|x| x.as_bool()) {
                m.capabilities.tools = t;
            }
            if c.get("vision").and_then(|x| x.as_bool()) == Some(true) && !m.capabilities.vision {
                m.capabilities.vision = true;
                m.input_modalities.push(Modality::Image);
            }
        }
        if !m.capabilities.reasoning && looks_like_reasoning(id) {
            m.capabilities.reasoning = true;
        }

        // pricing
        let mut price: Option<(f64, f64)> = None;
        if let Some(p) = e.get("pricing") {
            let inp = p.get("prompt").and_then(per_token_to_million);
            let outp = p.get("completion").and_then(per_token_to_million);
            if let (Some(i), Some(o)) = (inp, outp) {
                price = Some((i, o));
            } else if let (Some(i), Some(o)) = (p.get("input").and_then(|v| v.as_f64()), p.get("output").and_then(|v| v.as_f64())) {
                price = Some((i, o)); // Together: already per million
            }
        }
        match price {
            Some((i, o)) if i == 0.0 && o == 0.0 => {
                m.pricing = Pricing::Free;
                m.free = true;
            }
            Some((i, o)) => m.pricing = Pricing::PerMillion { input: i, output: o },
            None => {}
        }
        if id.ends_with(":free") {
            m.free = true;
            m.pricing = Pricing::Free;
        }
        derive_tags(&mut m);
        out.push(m);
    }
    out
}

// ---------------------------------------------------------------- Provider impl

/// Does a 400/422 message complain about the reasoning option we sent?
fn rejects_reasoning(message: &str) -> bool {
    let l = message.to_ascii_lowercase();
    l.contains("reasoning_effort") || l.contains("reasoning effort") || (l.contains("reasoning") && (l.contains("not support") || l.contains("unsupported") || l.contains("unrecognized") || l.contains("extra")))
}

#[async_trait::async_trait]
impl Provider for OpenAiCompatProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let url = format!("{}/models", self.base());
        match get_json(self.auth(self.client.get(url))).await {
            Ok(v) => {
                let listed = parse_models(&self.cfg, &v);
                let merged = merge_with_defaults(listed, &self.cfg);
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
                    tracing::debug!(provider = %self.cfg.id, error = %e, "model listing failed, using catalog");
                    Ok(d)
                }
            }
        }
    }

    async fn chat_stream(&self, mut req: ChatRequest, cancel: CancellationToken) -> Result<ChatStream, ProviderError> {
        let url = format!("{}/chat/completions", self.base());
        let mut include_usage = true;
        loop {
            let body = build_body(&self.cfg, &req, include_usage);
            let rb = self.auth(self.client.post(&url)).header("accept", "text/event-stream").json(&body);
            match send_checked(rb, &cancel).await {
                Ok(None) => return Ok(cancelled_stream()),
                Ok(Some(resp)) => return Ok(drive(resp, Framing::Sse, OpenAiDecoder::new(), cancel)),
                Err(ProviderError::BadRequest { message }) if include_usage && (message.contains("stream_options") || message.contains("include_usage")) => {
                    include_usage = false;
                }
                // A model without a reasoning switch (a router fallback, a plain chat model) rejects
                // `reasoning_effort`: answer without it instead of failing the turn.
                Err(ProviderError::BadRequest { message }) if req.reasoning.is_some() && rejects_reasoning(&message) => {
                    req.reasoning = None;
                }
                Err(e) => return Err(e),
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::replay;

    fn cfg() -> ProviderConfig {
        serde_json::from_value(json!({"id":"or","displayName":"OR","kind":"openai_compatible","tier":"free","auth":"api_key","baseUrl":"https://openrouter.ai/api/v1"})).unwrap()
    }

    #[test]
    fn text_thinking_usage() {
        let fx = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hmm\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":3,\"prompt_tokens_details\":{\"cached_tokens\":4}}}\n\n\
data: [DONE]\n\n";
        for chunk in [1, 7, 1000] {
            let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, chunk).unwrap();
            assert_eq!(evs[0], StreamEvent::ThinkingDelta { text: "hmm".into(), signature: None });
            assert_eq!(evs[1], StreamEvent::TextDelta { text: "Hel".into() });
            assert_eq!(evs[2], StreamEvent::TextDelta { text: "lo".into() });
            assert!(matches!(evs[3], StreamEvent::Usage { usage } if usage.input_tokens == 10 && usage.output_tokens == 3 && usage.cached_input_tokens == 4));
            assert_eq!(evs[4], StreamEvent::Done { stop_reason: StopReason::EndTurn });
            assert_eq!(evs.len(), 5);
        }
    }

    #[test]
    fn tool_calls_split_across_chunks() {
        let fx = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"read\",\"arguments\":\"\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"pa\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"c2\",\"function\":{\"name\":\"ls\",\"arguments\":\"{}\"}},{\"index\":0,\"function\":{\"arguments\":\"th\\\":\\\"a\\\"}\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: [DONE]\n\n";
        let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, 5).unwrap();
        assert!(evs.contains(&StreamEvent::ToolCallStart { id: "c1".into(), name: "read".into() }));
        assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "c1".into(), name: "read".into(), arguments: json!({"path": "a"}) }));
        assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "c2".into(), name: "ls".into(), arguments: json!({}) }));
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::ToolUse }));
        assert_eq!(evs.iter().filter(|e| matches!(e, StreamEvent::Done { .. })).count(), 1);
    }

    #[test]
    fn invalid_args_wrapped_and_no_done_marker() {
        let fx = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"x\",\"function\":{\"name\":\"t\",\"arguments\":\"{oops\"}}]},\"finish_reason\":\"stop\"}]}\n\n";
        let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, 100).unwrap();
        assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "x".into(), name: "t".into(), arguments: json!({"_raw": "{oops"}) }));
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::ToolUse }));
    }

    #[test]
    fn mid_stream_error() {
        let fx = "data: {\"error\":{\"message\":\"rate limit\",\"code\":429}}\n\n";
        let e = replay(Framing::Sse, OpenAiDecoder::new(), fx, 100).unwrap_err();
        assert!(matches!(e, ProviderError::RateLimited { .. }));
    }

    #[test]
    fn message_mapping() {
        let msgs = vec![
            Message::new(Role::User, vec![ContentPart::text("hi"), ContentPart::Image { media_type: "image/png".into(), data_base64: "AAA".into() }]),
            Message::new(Role::Assistant, vec![ContentPart::text("ok"), ContentPart::ToolCall { id: "c1".into(), name: "read".into(), arguments: json!({"p": 1}) }]),
            Message::new(Role::Tool, vec![ContentPart::ToolResult { call_id: "c1".into(), name: "read".into(), content: "data".into(), is_error: false }]),
        ];
        let m = map_messages(Some("sys"), &msgs);
        assert_eq!(m[0]["role"], "system");
        assert_eq!(m[1]["content"][1]["image_url"]["url"], "data:image/png;base64,AAA");
        assert_eq!(m[2]["tool_calls"][0]["function"]["arguments"], "{\"p\":1}");
        assert_eq!(m[3]["role"], "tool");
        assert_eq!(m[3]["tool_call_id"], "c1");
    }

    #[test]
    fn body_options() {
        let req = ChatRequest { model: "m".into(), messages: vec![Message::user_text("x")], reasoning: Some(ReasoningEffort::High), json_mode: true, max_tokens: Some(5), ..Default::default() };
        let b = build_body(&cfg(), &req, true);
        assert_eq!(b["reasoning"]["effort"], "high");
        assert_eq!(b["response_format"]["type"], "json_object");
        assert_eq!(b["stream_options"]["include_usage"], true);
        assert_eq!(b["max_tokens"], 5);
    }

    #[test]
    fn extra_body_options_merge_into_request() {
        let mut c = cfg();
        c.extra_headers.insert("X-Title".into(), "Polymind".into());
        c.extra_headers.insert("body.provider".into(), r#"{"allow_fallbacks":true}"#.into());
        c.extra_headers.insert("body.model".into(), r#""evil""#.into()); // must not override core fields
        c.extra_headers.insert("body.bad".into(), "{not json".into()); // ignored
        let req = ChatRequest {
            model: "z-ai/glm-5.3:free".into(),
            system: None,
            messages: vec![],
            tools: vec![],
            temperature: None,
            top_p: None,
            max_tokens: None,
            reasoning: Some(ReasoningEffort::High),
            stop: vec![],
            json_mode: false,
        };
        let b = build_body(&c, &req, true);
        assert_eq!(b["provider"], json!({"allow_fallbacks": true}));
        assert_eq!(b["model"], "z-ai/glm-5.3:free");
        assert_eq!(b["reasoning"], json!({"effort": "high"}));
        assert!(b.get("bad").is_none());
        assert!(b.get("X-Title").is_none());
    }

    #[test]
    fn openrouter_models() {
        let v = json!({"data":[
            {"id":"deepseek/deepseek-r1:free","name":"DeepSeek R1 (free)","context_length":163840,
             "pricing":{"prompt":"0","completion":"0"},
             "architecture":{"input_modalities":["text"],"output_modalities":["text"]},
             "supported_parameters":["tools","reasoning","temperature"]},
            {"id":"openai/gpt-4o","name":"GPT-4o","context_length":128000,
             "pricing":{"prompt":"0.0000025","completion":"0.00001"},
             "architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},
             "supported_parameters":["tools"]},
            {"id":"x/img","architecture":{"output_modalities":["image"]}}
        ]});
        let ms = parse_models(&cfg(), &v);
        assert_eq!(ms.len(), 2);
        assert!(ms[0].free && ms[0].capabilities.reasoning && ms[0].capabilities.tools);
        assert_eq!(ms[0].pricing, Pricing::Free);
        assert!(ms[1].capabilities.vision);
        match &ms[1].pricing {
            Pricing::PerMillion { input, output } => {
                assert!((input - 2.5).abs() < 1e-9 && (output - 10.0).abs() < 1e-9);
            }
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn non_chat_models_are_filtered() {
        let v = json!({"data":[
            {"id":"bge-m3"}, {"id":"Qwen3-Embedding-8B"}, {"id":"whisper-large-v3"}, {"id":"nvr-tts-en-us"},
            {"id":"flux-2-pro","model_type":"image"}, {"id":"Voxtral-Mini-3B-2507","model_type":"audio_to_text"},
            {"id":"x-vid","modalities":{"input":["text"],"output":["video"]}},
            {"id":"gpt-oss-20b","model_type":"chat","modalities":{"input":["text"],"output":["text"]}},
            {"id":"Meta-Llama-3_3-70B-Instruct"}
        ]});
        let ids: Vec<_> = parse_models(&cfg(), &v).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec!["gpt-oss-20b", "Meta-Llama-3_3-70B-Instruct"]);
    }

    #[test]
    fn mistral_style_models_are_kept() {
        let v = json!({"object":"list","data":[
            {"id":"mistral-medium-2505","object":"model","type":"base","max_context_length":131072,
             "capabilities":{"completion_chat":true,"function_calling":true,"vision":true}},
            {"id":"mistral-ocr-2505","object":"model","type":"base","capabilities":{"completion_chat":false,"function_calling":false,"vision":true}},
            {"id":"ft:open-mistral-7b:abc","object":"model","type":"fine-tuned","capabilities":{"completion_chat":true,"function_calling":false}},
            {"id":"together-img","type":"image"}
        ]});
        let ms = parse_models(&cfg(), &v);
        let ids: Vec<_> = ms.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["mistral-medium-2505", "ft:open-mistral-7b:abc"]);
        assert!(ms[0].capabilities.vision && ms[0].capabilities.tools && ms[0].input_modalities.contains(&Modality::Image));
        assert_eq!(ms[0].context_window, Some(131072));
        assert!(!ms[1].capabilities.tools);
    }

    #[test]
    fn reused_index_with_new_id_keeps_arguments_apart() {
        let fx = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"p\\\":1}\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"b\",\"function\":{\"name\":\"ls\",\"arguments\":\"{\\\"d\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\":2}\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: [DONE]\n\n";
        let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, 9).unwrap();
        assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "a".into(), name: "read".into(), arguments: json!({"p": 1}) }));
        assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "b".into(), name: "ls".into(), arguments: json!({"d": 2}) }));
    }

    #[test]
    fn empty_finish_reason_does_not_end_calls() {
        let fx = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"p\"}}]},\"finish_reason\":\"\"}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\":1}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";
        let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, 1000).unwrap();
        let ends: Vec<_> = evs.iter().filter(|e| matches!(e, StreamEvent::ToolCallEnd { .. })).collect();
        assert_eq!(ends, vec![&StreamEvent::ToolCallEnd { id: "a".into(), name: "read".into(), arguments: json!({"p": 1}) }]);
    }

    #[test]
    fn typed_content_chunks() {
        let fx = "data: {\"choices\":[{\"delta\":{\"content\":[{\"type\":\"thinking\",\"thinking\":[{\"type\":\"text\",\"text\":\"let me\"}]}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":[{\"type\":\"text\",\"text\":\"Answer\"}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" done\"},\"finish_reason\":\"stop\"}]}\n\n\
data: [DONE]\n\n";
        let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, 6).unwrap();
        assert_eq!(evs[0], StreamEvent::ThinkingDelta { text: "let me".into(), signature: None });
        assert_eq!(evs[1], StreamEvent::TextDelta { text: "Answer".into() });
        assert_eq!(evs[2], StreamEvent::TextDelta { text: " done".into() });
        assert_eq!(evs[3], StreamEvent::Done { stop_reason: StopReason::EndTurn });
    }

    #[test]
    fn unicode_split_inside_a_character() {
        let fx = "data: {\"choices\":[{\"delta\":{\"content\":\"Merhaba dünya, ışık 🌍\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        for chunk in [1, 2, 3, 5] {
            let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, chunk).unwrap();
            assert_eq!(evs[0], StreamEvent::TextDelta { text: "Merhaba dünya, ışık 🌍".into() });
        }
    }

    #[test]
    fn stream_cut_before_done_still_closes_tool_calls() {
        let fx = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"p\\\":1}\"}}]}}]}\n\n";
        let evs = replay(Framing::Sse, OpenAiDecoder::new(), fx, 4).unwrap();
        assert!(evs.contains(&StreamEvent::ToolCallEnd { id: "a".into(), name: "read".into(), arguments: json!({"p": 1}) }));
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::ToolUse }));
        assert_eq!(evs.iter().filter(|e| matches!(e, StreamEvent::Done { .. })).count(), 1);
    }

    #[test]
    fn reasoning_rejection_is_recognised() {
        assert!(rejects_reasoning("HTTP 400: reasoning_effort is not supported with this model"));
        assert!(rejects_reasoning("HTTP 422: body.reasoning_effort: Extra inputs are not permitted"));
        assert!(rejects_reasoning("HTTP 400: This model does not support reasoning"));
        assert!(!rejects_reasoning("HTTP 400: messages: field required"));
        assert!(!rejects_reasoning("HTTP 400: stream_options is not supported"));
    }

    #[test]
    fn mid_stream_error_with_string_code() {
        let fx = "data: {\"error\":{\"message\":\"upstream overloaded\",\"code\":\"503\"}}\n\n";
        let e = replay(Framing::Sse, OpenAiDecoder::new(), fx, 100).unwrap_err();
        assert!(matches!(e, ProviderError::Server { status: 503, .. }));
    }
}
