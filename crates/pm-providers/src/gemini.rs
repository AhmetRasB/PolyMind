//! Google Gemini native API (generativelanguage.googleapis.com).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use pm_types::*;
use serde_json::{json, Map, Value};

use crate::http::{build_client, get_json, map_http_error, send_checked, with_extra_headers};
use crate::models::*;
use crate::stream::{cancelled_stream, drive, Decoder, Frame, Framing};

pub struct GeminiProvider {
    cfg: ProviderConfig,
    key: Option<String>,
    client: reqwest::Client,
}

impl GeminiProvider {
    pub fn new(cfg: ProviderConfig, key: Option<String>) -> Arc<Self> {
        Arc::new(Self { cfg, key: key.filter(|k| !k.trim().is_empty()), client: build_client() })
    }

    fn root(&self) -> String {
        let b = self.cfg.base_url.clone().unwrap_or_else(|| "https://generativelanguage.googleapis.com".into());
        let b = b.trim_end_matches('/');
        let b = b.strip_suffix("/v1beta").unwrap_or(b);
        b.strip_suffix("/v1").unwrap_or(b).to_string()
    }

    /// The API key goes in a header (not the URL) so it never ends up in logs.
    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let rb = match &self.key {
            Some(k) => rb.header("x-goog-api-key", k.as_str()),
            None => rb,
        };
        with_extra_headers(rb, &self.cfg.extra_headers)
    }
}

// ------------------------------------------------------------- thought signatures

fn sig_cache() -> &'static Mutex<HashMap<String, String>> {
    static C: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remember_signature(call_id: &str, sig: &str) {
    if let Ok(mut c) = sig_cache().lock() {
        if c.len() > 4000 {
            c.clear();
        }
        c.insert(call_id.to_string(), sig.to_string());
    }
}

fn signature_for(call_id: &str) -> Option<String> {
    sig_cache().lock().ok().and_then(|c| c.get(call_id).cloned())
}

// ------------------------------------------------------------- schema sanitizing

const ALLOWED_SCHEMA_KEYS: &[&str] = &[
    "type", "description", "enum", "properties", "required", "items", "nullable", "anyOf", "title", "minimum", "maximum", "minItems", "maxItems",
    "format", "propertyOrdering", "minLength", "maxLength", "pattern",
];

/// Convert a JSON Schema into the OpenAPI subset Gemini accepts.
pub fn sanitize_schema(schema: &Value) -> Value {
    fn walk(v: &Value, root: &Value, depth: usize) -> Value {
        if depth > 24 {
            return json!({"type": "string"});
        }
        let Some(obj) = v.as_object() else { return json!({"type": "string"}) };

        // $ref (local only). Each expansion costs several levels, so a self-referencing
        // schema with many recursive members (trees, ASTs) stops after a few expansions
        // instead of growing exponentially.
        if let Some(r) = obj.get("$ref").and_then(|r| r.as_str()) {
            if let Some(path) = r.strip_prefix('#') {
                if let Some(target) = root.pointer(path) {
                    return walk(target, root, depth + 6);
                }
            }
            return json!({"type": "string"});
        }

        let mut out = Map::new();

        // allOf: merge object members
        let mut merged: Map<String, Value> = obj.clone();
        if let Some(all) = obj.get("allOf").and_then(|a| a.as_array()) {
            for part in all {
                let resolved = if let Some(r) = part.get("$ref").and_then(|r| r.as_str()).and_then(|r| r.strip_prefix('#')) {
                    root.pointer(r).cloned().unwrap_or(Value::Null)
                } else {
                    part.clone()
                };
                if let Some(po) = resolved.as_object() {
                    for (k, val) in po {
                        match (merged.get_mut(k), val) {
                            (Some(Value::Object(a)), Value::Object(b)) if k == "properties" => {
                                for (kk, vv) in b {
                                    a.insert(kk.clone(), vv.clone());
                                }
                            }
                            (Some(Value::Array(a)), Value::Array(b)) if k == "required" => a.extend(b.iter().cloned()),
                            (None, _) => {
                                merged.insert(k.clone(), val.clone());
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        let obj = &merged;

        // oneOf -> anyOf
        let any = obj.get("anyOf").or_else(|| obj.get("oneOf")).and_then(|a| a.as_array());
        if let Some(variants) = any {
            let mut nullable = false;
            let mut kept = Vec::new();
            for v in variants {
                if v.get("type").and_then(|t| t.as_str()) == Some("null") {
                    nullable = true;
                } else {
                    kept.push(walk(v, root, depth + 1));
                }
            }
            if kept.len() == 1 && obj.get("type").is_none() {
                let mut one = kept.remove(0);
                if nullable {
                    one["nullable"] = json!(true);
                }
                if let (Some(d), Some(o)) = (obj.get("description"), one.as_object_mut()) {
                    o.entry("description").or_insert(d.clone());
                }
                return one;
            }
            if !kept.is_empty() {
                out.insert("anyOf".into(), Value::Array(kept));
                if nullable {
                    out.insert("nullable".into(), json!(true));
                }
            }
        }

        // type (may be an array like ["string","null"])
        let mut ty: Option<String> = None;
        match obj.get("type") {
            Some(Value::String(s)) => ty = Some(s.to_ascii_lowercase()),
            Some(Value::Array(a)) => {
                for t in a {
                    match t.as_str() {
                        Some("null") => {
                            out.insert("nullable".into(), json!(true));
                        }
                        Some(s) if ty.is_none() => ty = Some(s.to_ascii_lowercase()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if ty.is_none() && !out.contains_key("anyOf") {
            ty = Some(if obj.contains_key("properties") {
                "object".into()
            } else if obj.contains_key("items") {
                "array".into()
            } else {
                "string".into()
            });
        }
        if let Some(t) = &ty {
            if t != "null" {
                out.insert("type".into(), json!(t));
            }
        }

        // Gemini only takes `enum` on strings: a numeric / boolean `const` is dropped
        if let Some(c) = obj.get("const").and_then(|c| c.as_str()) {
            if ty.as_deref() == Some("string") {
                out.insert("enum".into(), json!([c]));
            }
        }

        for (k, val) in obj {
            if !ALLOWED_SCHEMA_KEYS.contains(&k.as_str()) {
                continue;
            }
            match k.as_str() {
                "type" | "anyOf" => {}
                "format" => {
                    if let Some(f) = val.as_str() {
                        let t = ty.as_deref().unwrap_or("");
                        if (t == "string" && (f == "enum" || f == "date-time")) || ((t == "integer" || t == "number") && matches!(f, "int32" | "int64" | "float" | "double")) {
                            out.insert("format".into(), val.clone());
                        }
                    }
                }
                "enum" => {
                    if let Some(a) = val.as_array() {
                        let items: Vec<Value> = a.iter().map(|e| e.as_str().map(|s| json!(s)).unwrap_or_else(|| json!(e.to_string()))).collect();
                        if ty.as_deref() == Some("string") || ty.is_none() {
                            out.insert("enum".into(), Value::Array(items));
                        }
                    }
                }
                "properties" => {
                    if let Some(po) = val.as_object() {
                        let props: Map<String, Value> = po.iter().map(|(n, s)| (n.clone(), walk(s, root, depth + 1))).collect();
                        out.insert("properties".into(), Value::Object(props));
                    }
                }
                "items" => {
                    out.insert("items".into(), walk(val, root, depth + 1));
                }
                "required" => {}
                "pattern" | "minLength" | "maxLength" => {} // not reliably accepted
                _ => {
                    out.insert(k.clone(), val.clone());
                }
            }
        }

        // arrays need items
        if out.get("type").and_then(|t| t.as_str()) == Some("array") && !out.contains_key("items") {
            out.insert("items".into(), json!({"type": "string"}));
        }
        // required must reference existing properties
        if let (Some(req), Some(props)) = (obj.get("required").and_then(|r| r.as_array()), out.get("properties").and_then(|p| p.as_object())) {
            let mut seen = std::collections::HashSet::new();
            let r: Vec<Value> = req.iter().filter(|n| n.as_str().map(|s| props.contains_key(s) && seen.insert(s.to_string())).unwrap_or(false)).cloned().collect();
            if !r.is_empty() {
                out.insert("required".into(), Value::Array(r));
            }
        }
        // OBJECT with empty properties is rejected: degrade to a free-form string
        if out.get("type").and_then(|t| t.as_str()) == Some("object") && out.get("properties").and_then(|p| p.as_object()).map(|p| p.is_empty()).unwrap_or(true) {
            out.remove("properties");
            out.remove("required");
            let desc = out.get("description").cloned();
            let mut s = Map::new();
            s.insert("type".into(), json!("string"));
            s.insert(
                "description".into(),
                json!(format!("{} (JSON object encoded as a string)", desc.and_then(|d| d.as_str().map(String::from)).unwrap_or_default()).trim().to_string()),
            );
            return Value::Object(s);
        }
        Value::Object(out)
    }
    walk(schema, schema, 0)
}

fn function_declaration(t: &ToolSpec) -> Value {
    let params = sanitize_schema(&t.input_schema);
    let has_props = params.get("properties").and_then(|p| p.as_object()).map(|p| !p.is_empty()).unwrap_or(false);
    let mut d = json!({"name": t.name, "description": t.description});
    if has_props && params.get("type").and_then(|t| t.as_str()) == Some("object") {
        d["parameters"] = params;
    }
    d
}

// ------------------------------------------------------------- request mapping

fn is_gemini3(model: &str) -> bool {
    model.contains("gemini-3")
}

pub fn map_contents(model: &str, messages: &[Message]) -> Vec<Value> {
    let mut names: HashMap<String, String> = HashMap::new();
    for m in messages {
        for p in &m.parts {
            if let ContentPart::ToolCall { id, name, .. } = p {
                names.insert(id.clone(), name.clone());
            }
        }
    }
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for m in messages {
        let role = match m.role {
            Role::Assistant => "model",
            Role::System => continue,
            _ => "user",
        };
        let mut parts: Vec<Value> = Vec::new();
        for p in &m.parts {
            match p {
                ContentPart::Text { text } if !text.is_empty() => parts.push(json!({"text": text})),
                ContentPart::File { path, text } => parts.push(json!({"text": format!("<file path=\"{path}\">\n{text}\n</file>")})),
                ContentPart::Image { media_type, data_base64 } => parts.push(json!({"inlineData": {"mimeType": media_type, "data": data_base64}})),
                ContentPart::ToolCall { id, name, arguments } if role == "model" => {
                    let args = if arguments.is_object() { arguments.clone() } else { json!({}) };
                    let mut part = json!({"functionCall": {"name": name, "args": args}});
                    if let Some(sig) = signature_for(id) {
                        part["thoughtSignature"] = json!(sig);
                    } else if is_gemini3(model) {
                        part["thoughtSignature"] = json!("skip_thought_signature_validator");
                    }
                    parts.push(part);
                }
                ContentPart::ToolResult { call_id, name, content, is_error } => {
                    let n = if name.is_empty() { names.get(call_id).cloned().unwrap_or_else(|| "tool".into()) } else { name.clone() };
                    let response = if *is_error { json!({"error": content}) } else { json!({"result": content}) };
                    parts.push(json!({"functionResponse": {"name": n, "response": response}}));
                }
                _ => {}
            }
        }
        if parts.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some((r, v)) if r == role => v.extend(parts),
            _ => out.push((role.to_string(), parts)),
        }
    }
    out.into_iter().map(|(r, p)| json!({"role": r, "parts": p})).collect()
}

pub fn build_body(req: &ChatRequest) -> Value {
    let mut body = json!({"contents": map_contents(&req.model, &req.messages)});
    if let Some(s) = req.system.as_deref().filter(|s| !s.trim().is_empty()) {
        body["systemInstruction"] = json!({"parts": [{"text": s}]});
    }
    if !req.tools.is_empty() {
        body["tools"] = json!([{"functionDeclarations": req.tools.iter().map(function_declaration).collect::<Vec<_>>()}]);
    }
    let mut gc = Map::new();
    if let Some(t) = req.temperature {
        gc.insert("temperature".into(), json!(t));
    }
    if let Some(t) = req.top_p {
        gc.insert("topP".into(), json!(t));
    }
    if let Some(m) = req.max_tokens {
        gc.insert("maxOutputTokens".into(), json!(m));
    }
    if !req.stop.is_empty() {
        gc.insert("stopSequences".into(), json!(req.stop));
    }
    if req.json_mode && req.tools.is_empty() {
        gc.insert("responseMimeType".into(), json!("application/json"));
    }
    if let Some(r) = req.reasoning {
        let budget = match r {
            ReasoningEffort::Low => 1024,
            ReasoningEffort::Medium => 8192,
            ReasoningEffort::High => 24576,
        };
        gc.insert("thinkingConfig".into(), json!({"includeThoughts": true, "thinkingBudget": budget}));
    }
    if !gc.is_empty() {
        body["generationConfig"] = Value::Object(gc);
    }
    body
}

// ------------------------------------------------------------- decoding

#[derive(Default)]
pub struct GeminiDecoder {
    usage: Option<Usage>,
    finish: Option<String>,
    saw_call: bool,
    done: bool,
}

impl GeminiDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn finish_events(&mut self) -> Vec<StreamEvent> {
        self.done = true;
        let mut out = Vec::new();
        if let Some(u) = self.usage.take() {
            out.push(StreamEvent::Usage { usage: u });
        }
        let reason = if self.saw_call {
            StopReason::ToolUse
        } else {
            match self.finish.as_deref() {
                Some("MAX_TOKENS") => StopReason::MaxTokens,
                // the answer was withheld or cut by Gemini's filters: not a normal end of turn
                Some(
                    "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "IMAGE_SAFETY" | "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL"
                    | "TOO_MANY_TOOL_CALLS" | "LANGUAGE",
                ) => StopReason::Error,
                _ => StopReason::EndTurn,
            }
        };
        out.push(StreamEvent::Done { stop_reason: reason });
        out
    }
}

impl Decoder for GeminiDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let Ok(v) = serde_json::from_str::<Value>(f.data.trim()) else { return Ok(vec![]) };
        if let Some(e) = v.get("error").filter(|e| e.is_object()) {
            let code = e.get("code").and_then(|c| c.as_u64()).unwrap_or(500) as u16;
            return Err(map_http_error(code, &Default::default(), &v.to_string()));
        }
        if let Some(br) = v.pointer("/promptFeedback/blockReason").and_then(|b| b.as_str()) {
            return Err(ProviderError::bad_request(format!("prompt blocked by Gemini ({br})")));
        }
        let mut out = Vec::new();
        if let Some(u) = v.get("usageMetadata") {
            let g = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
            self.usage = Some(Usage {
                input_tokens: g("promptTokenCount"),
                output_tokens: g("candidatesTokenCount") + g("thoughtsTokenCount"),
                cached_input_tokens: g("cachedContentTokenCount"),
                reasoning_tokens: g("thoughtsTokenCount"),
            });
        }
        if let Some(cand) = v.get("candidates").and_then(|c| c.as_array()).and_then(|c| c.first()) {
            if let Some(parts) = cand.pointer("/content/parts").and_then(|p| p.as_array()) {
                for p in parts {
                    if let Some(fc) = p.get("functionCall") {
                        let name = fc.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                        if name.is_empty() {
                            continue;
                        }
                        let id = fc.get("id").and_then(|i| i.as_str()).map(String::from).unwrap_or_else(|| format!("call_{}", new_id()));
                        let args = fc.get("args").cloned().filter(|a| a.is_object()).unwrap_or_else(|| json!({}));
                        if let Some(sig) = p.get("thoughtSignature").and_then(|s| s.as_str()) {
                            remember_signature(&id, sig);
                        }
                        self.saw_call = true;
                        out.push(StreamEvent::ToolCallStart { id: id.clone(), name: name.clone() });
                        out.push(StreamEvent::ToolCallEnd { id, name, arguments: args });
                    } else if let Some(t) = p.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                        if p.get("thought").and_then(|t| t.as_bool()) == Some(true) {
                            out.push(StreamEvent::ThinkingDelta { text: t.to_string(), signature: None });
                        } else {
                            out.push(StreamEvent::TextDelta { text: t.to_string() });
                        }
                    }
                }
            }
            if let Some(fr) = cand.get("finishReason").and_then(|f| f.as_str()) {
                self.finish = Some(fr.to_string());
            }
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            vec![]
        } else {
            self.finish_events()
        }
    }
}

// ------------------------------------------------------------- models

pub fn parse_models(cfg: &ProviderConfig, v: &Value) -> Vec<ModelInfo> {
    let Some(arr) = v.get("models").and_then(|m| m.as_array()) else { return vec![] };
    arr.iter()
        .filter_map(|e| {
            let methods = e.get("supportedGenerationMethods").and_then(|m| m.as_array())?;
            if !methods.iter().any(|m| m.as_str() == Some("generateContent")) {
                return None;
            }
            let name = e.get("name").and_then(|n| n.as_str())?;
            let id = name.strip_prefix("models/").unwrap_or(name);
            if looks_non_chat(id) || id.contains("aqa") || id.contains("learnlm") {
                return None;
            }
            let mut m = base_info(&cfg.id, id);
            if let Some(n) = e.get("displayName").and_then(|n| n.as_str()) {
                m.display_name = n.to_string();
            }
            m.description = e.get("description").and_then(|d| d.as_str()).map(|d| d.chars().take(300).collect());
            m.context_window = e.get("inputTokenLimit").and_then(|x| x.as_u64()).map(|x| x.min(u32::MAX as u64) as u32);
            m.max_output = e.get("outputTokenLimit").and_then(|x| x.as_u64()).map(|x| x.min(u32::MAX as u64) as u32);
            let thinking = e.get("thinking").and_then(|t| t.as_bool()).unwrap_or(false) || id.contains("2.5") || id.contains("gemini-3");
            m.capabilities = Capabilities { tools: true, vision: true, reasoning: thinking, streaming: true, json_mode: true };
            m.input_modalities = vec![Modality::Text, Modality::Image, Modality::Audio, Modality::Video, Modality::File];
            derive_tags(&mut m);
            Some(m)
        })
        .collect()
}

#[async_trait::async_trait]
impl Provider for GeminiProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let mut all: Vec<ModelInfo> = Vec::new();
        let mut token: Option<String> = None;
        let mut result: Result<(), ProviderError> = Ok(());
        for _ in 0..5 {
            let base = format!("{}/v1beta/models", self.root());
            // the page token is percent-encoded (tokens are base64 and may hold '+', '/', '=')
            let mut params = vec![("pageSize", "200")];
            if let Some(t) = &token {
                params.push(("pageToken", t.as_str()));
            }
            let url = match reqwest::Url::parse_with_params(&base, &params) {
                Ok(u) => u,
                Err(e) => {
                    result = Err(ProviderError::bad_request(format!("invalid Gemini base URL: {e}")));
                    break;
                }
            };
            match get_json(self.auth(self.client.get(url))).await {
                Ok(v) => {
                    all.extend(parse_models(&self.cfg, &v));
                    token = v.get("nextPageToken").and_then(|t| t.as_str()).map(String::from);
                    if token.is_none() {
                        break;
                    }
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        match result {
            Err(e @ ProviderError::Auth { .. }) => Err(e),
            Err(e) if all.is_empty() => {
                let d = defaults_only(&self.cfg);
                if d.is_empty() {
                    Err(e)
                } else {
                    Ok(d)
                }
            }
            _ => {
                let merged = merge_with_defaults(all, &self.cfg);
                if merged.is_empty() {
                    Err(ProviderError::other("provider returned no models"))
                } else {
                    Ok(merged)
                }
            }
        }
    }

    async fn chat_stream(&self, req: ChatRequest, cancel: CancellationToken) -> Result<ChatStream, ProviderError> {
        let model = req.model.strip_prefix("models/").unwrap_or(&req.model).to_string();
        let url = format!("{}/v1beta/models/{}:streamGenerateContent?alt=sse", self.root(), model);
        let rb = self.auth(self.client.post(url)).json(&build_body(&req));
        match send_checked(rb, &cancel).await? {
            None => Ok(cancelled_stream()),
            Some(resp) => Ok(drive(resp, Framing::Sse, GeminiDecoder::new(), cancel)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::replay;

    #[test]
    fn schema_sanitizing() {
        let s = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": {"type": "string", "description": "file", "default": "x", "examples": ["a"], "format": "uri"},
                "when": {"type": "string", "format": "date-time"},
                "mode": {"type": ["string", "null"], "enum": ["a", "b"]},
                "n": {"type": "integer", "minimum": 1, "default": 3},
                "list": {"type": "array"},
                "obj": {"$ref": "#/$defs/Inner"},
                "empty": {"type": "object", "properties": {}},
                "opt": {"oneOf": [{"type": "string"}, {"type": "null"}]}
            },
            "required": ["path", "ghost"],
            "$defs": {"Inner": {"type": "object", "properties": {"k": {"type": "boolean"}}, "required": ["k"]}}
        });
        let o = sanitize_schema(&s);
        assert!(o.get("$schema").is_none() && o.get("additionalProperties").is_none() && o.get("$defs").is_none());
        let p = &o["properties"];
        assert!(p["path"].get("default").is_none() && p["path"].get("examples").is_none() && p["path"].get("format").is_none());
        assert_eq!(p["when"]["format"], "date-time");
        assert_eq!(p["mode"]["type"], "string");
        assert_eq!(p["mode"]["nullable"], true);
        assert_eq!(p["mode"]["enum"], json!(["a", "b"]));
        assert_eq!(p["n"]["minimum"], 1);
        assert!(p["n"].get("default").is_none());
        assert_eq!(p["list"]["items"]["type"], "string");
        assert_eq!(p["obj"]["properties"]["k"]["type"], "boolean");
        assert_eq!(p["empty"]["type"], "string");
        assert_eq!(p["opt"]["type"], "string");
        assert_eq!(p["opt"]["nullable"], true);
        assert_eq!(o["required"], json!(["path"]));
    }

    #[test]
    fn declaration_without_params() {
        let d = function_declaration(&ToolSpec { name: "now".into(), description: "time".into(), input_schema: json!({"type":"object","properties":{}}) });
        assert!(d.get("parameters").is_none());
    }

    #[test]
    fn message_mapping() {
        let msgs = vec![
            Message::user_text("hi"),
            Message::new(
                Role::Assistant,
                vec![ContentPart::text("calling"), ContentPart::ToolCall { id: "c1".into(), name: "read".into(), arguments: json!({"p": 1}) }, ContentPart::ToolCall { id: "c2".into(), name: "ls".into(), arguments: json!({}) }],
            ),
            Message::new(
                Role::Tool,
                vec![
                    ContentPart::ToolResult { call_id: "c1".into(), name: "read".into(), content: "A".into(), is_error: false },
                    ContentPart::ToolResult { call_id: "c2".into(), name: "".into(), content: "bad".into(), is_error: true },
                ],
            ),
        ];
        let c = map_contents("gemini-3-pro", &msgs);
        assert_eq!(c.len(), 3);
        assert_eq!(c[1]["role"], "model");
        assert_eq!(c[1]["parts"][1]["functionCall"]["name"], "read");
        assert_eq!(c[1]["parts"][1]["thoughtSignature"], "skip_thought_signature_validator");
        assert_eq!(c[2]["role"], "user");
        assert_eq!(c[2]["parts"].as_array().unwrap().len(), 2);
        assert_eq!(c[2]["parts"][1]["functionResponse"]["name"], "ls");
        assert_eq!(c[2]["parts"][1]["functionResponse"]["response"]["error"], "bad");
        let req = ChatRequest { model: "gemini-2.5-pro".into(), messages: msgs, system: Some("s".into()), reasoning: Some(ReasoningEffort::High), ..Default::default() };
        let b = build_body(&req);
        assert_eq!(b["systemInstruction"]["parts"][0]["text"], "s");
        assert_eq!(b["generationConfig"]["thinkingConfig"]["includeThoughts"], true);
    }

    #[test]
    fn stream_fixture() {
        let fx = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"plan\",\"thought\":true}]}}]}\r\n\r\n\
data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Hello\"}]}}]}\r\n\r\n\
data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"functionCall\":{\"name\":\"read\",\"args\":{\"p\":\"a\"}},\"thoughtSignature\":\"SIG\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":7,\"candidatesTokenCount\":3,\"thoughtsTokenCount\":2,\"cachedContentTokenCount\":1}}\r\n\r\n";
        let evs = replay(Framing::Sse, GeminiDecoder::new(), fx, 13).unwrap();
        assert_eq!(evs[0], StreamEvent::ThinkingDelta { text: "plan".into(), signature: None });
        assert_eq!(evs[1], StreamEvent::TextDelta { text: "Hello".into() });
        let id = match &evs[2] {
            StreamEvent::ToolCallStart { id, name } => {
                assert_eq!(name, "read");
                id.clone()
            }
            e => panic!("{e:?}"),
        };
        assert!(matches!(&evs[3], StreamEvent::ToolCallEnd { arguments, .. } if *arguments == json!({"p": "a"})));
        assert!(matches!(evs[4], StreamEvent::Usage { usage } if usage.input_tokens == 7 && usage.output_tokens == 5 && usage.reasoning_tokens == 2 && usage.cached_input_tokens == 1));
        assert_eq!(evs[5], StreamEvent::Done { stop_reason: StopReason::ToolUse });
        assert_eq!(signature_for(&id).as_deref(), Some("SIG"));
    }

    #[test]
    fn models_filter() {
        let cfg: ProviderConfig = serde_json::from_value(json!({"id":"gemini","displayName":"G","kind":"gemini","tier":"free","auth":"api_key"})).unwrap();
        let v = json!({"models":[
            {"name":"models/gemini-2.5-flash","displayName":"Gemini 2.5 Flash","inputTokenLimit":1048576,"outputTokenLimit":65536,"supportedGenerationMethods":["generateContent","countTokens"]},
            {"name":"models/embedding-001","supportedGenerationMethods":["embedContent"]}
        ]});
        let ms = parse_models(&cfg, &v);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].id, "gemini-2.5-flash");
        assert!(ms[0].capabilities.reasoning && ms[0].tags.contains(&"large-context".to_string()));
    }

    #[test]
    fn safety_finish_is_not_a_normal_end() {
        let fx = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Par\"}]},\"finishReason\":\"SAFETY\"}]}\n\n";
        let evs = replay(Framing::Sse, GeminiDecoder::new(), fx, 7).unwrap();
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::Error }));
        let fx = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"ok\"}]},\"finishReason\":\"STOP\"}]}\n\n";
        let evs = replay(Framing::Sse, GeminiDecoder::new(), fx, 7).unwrap();
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::EndTurn }));
    }

    #[test]
    fn const_only_kept_for_strings() {
        let s = json!({"type":"object","properties":{
            "kind": {"const": "file"},
            "version": {"type": "integer", "const": 2},
            "flag": {"type": "boolean", "const": true}
        }});
        let o = sanitize_schema(&s);
        assert_eq!(o["properties"]["kind"]["enum"], json!(["file"]));
        assert_eq!(o["properties"]["kind"]["type"], "string");
        assert!(o["properties"]["version"].get("enum").is_none());
        assert_eq!(o["properties"]["version"]["type"], "integer");
        assert!(o["properties"]["flag"].get("enum").is_none());
    }

    #[test]
    fn recursive_ref_terminates() {
        let s = json!({"type":"object","properties":{"node":{"$ref":"#/$defs/Node"}},
            "$defs":{"Node":{"type":"object","properties":{"child":{"$ref":"#/$defs/Node"},"name":{"type":"string"}}}}});
        let o = sanitize_schema(&s);
        assert_eq!(o["properties"]["node"]["properties"]["name"]["type"], "string");
    }

    #[test]
    fn many_recursive_members_stay_small() {
        let props: serde_json::Map<String, Value> = (0..8).map(|i| (format!("c{i}"), json!({"$ref": "#/$defs/T"}))).collect();
        let s = json!({"$ref": "#/$defs/T", "$defs": {"T": {"type": "object", "properties": props}}});
        let o = sanitize_schema(&s);
        assert!(o.to_string().len() < 5_000_000, "{}", o.to_string().len());
    }

    #[test]
    fn unexpected_tool_call_is_not_a_normal_end() {
        let fx = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[]},\"finishReason\":\"UNEXPECTED_TOOL_CALL\"}]}\n\n";
        let evs = replay(Framing::Sse, GeminiDecoder::new(), fx, 9).unwrap();
        assert_eq!(evs.last(), Some(&StreamEvent::Done { stop_reason: StopReason::Error }));
    }

    #[test]
    fn block_reason() {
        let e = replay(Framing::Sse, GeminiDecoder::new(), "data: {\"promptFeedback\":{\"blockReason\":\"SAFETY\"}}\n\n", 50).unwrap_err();
        assert!(matches!(e, ProviderError::BadRequest { .. }));
    }
}
