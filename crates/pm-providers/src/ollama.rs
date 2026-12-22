//! Ollama native API (/api/chat, /api/tags, /api/pull).

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use pm_types::*;
use serde_json::{json, Value};

use crate::http::{build_client, get_json, map_reqwest_err, send_checked, with_extra_headers};
use crate::models::*;
use crate::stream::{cancelled_stream, drive, Decoder, Frame, Framing};

pub struct OllamaProvider {
    cfg: ProviderConfig,
    key: Option<String>,
    client: reqwest::Client,
}

fn root(cfg: &ProviderConfig) -> String {
    let b = cfg.base_url.clone().unwrap_or_else(|| "http://localhost:11434".into());
    let b = b.trim_end_matches('/');
    b.strip_suffix("/api").unwrap_or(b).to_string()
}

impl OllamaProvider {
    pub fn new(cfg: ProviderConfig, key: Option<String>) -> Arc<Self> {
        Arc::new(Self { cfg, key: key.filter(|k| !k.trim().is_empty()), client: build_client() })
    }

    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let rb = match &self.key {
            Some(k) => rb.bearer_auth(k),
            None => rb,
        };
        with_extra_headers(rb, &self.cfg.extra_headers)
    }
}

pub fn map_messages(system: Option<&str>, messages: &[Message]) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(s) = system.filter(|s| !s.trim().is_empty()) {
        out.push(json!({"role": "system", "content": s}));
    }
    let mut names = std::collections::HashMap::new();
    for m in messages {
        for p in &m.parts {
            if let ContentPart::ToolCall { id, name, .. } = p {
                names.insert(id.clone(), name.clone());
            }
        }
    }
    for m in messages {
        match m.role {
            Role::System => {
                let t = m.text();
                if !t.trim().is_empty() {
                    out.push(json!({"role": "system", "content": t}));
                }
            }
            Role::Assistant => {
                let mut calls = Vec::new();
                for p in &m.parts {
                    if let ContentPart::ToolCall { name, arguments, .. } = p {
                        let a = if arguments.is_object() { arguments.clone() } else { json!({}) };
                        calls.push(json!({"function": {"name": name, "arguments": a}}));
                    }
                }
                let text = m.text();
                if text.is_empty() && calls.is_empty() {
                    continue;
                }
                let mut v = json!({"role": "assistant", "content": text});
                if !calls.is_empty() {
                    v["tool_calls"] = Value::Array(calls);
                }
                out.push(v);
            }
            Role::User | Role::Tool => {
                for p in &m.parts {
                    if let ContentPart::ToolResult { call_id, name, content, .. } = p {
                        let n = if name.is_empty() { names.get(call_id).cloned().unwrap_or_default() } else { name.clone() };
                        out.push(json!({"role": "tool", "tool_name": n, "content": content}));
                    }
                }
                let mut text = Vec::new();
                let mut images = Vec::new();
                for p in &m.parts {
                    match p {
                        ContentPart::Text { text: t } if !t.is_empty() => text.push(t.clone()),
                        ContentPart::File { path, text: t } => text.push(format!("<file path=\"{path}\">\n{t}\n</file>")),
                        ContentPart::Image { data_base64, .. } => images.push(json!(data_base64)),
                        _ => {}
                    }
                }
                if text.is_empty() && images.is_empty() {
                    continue;
                }
                let mut v = json!({"role": "user", "content": text.join("\n\n")});
                if !images.is_empty() {
                    v["images"] = Value::Array(images);
                }
                out.push(v);
            }
        }
    }
    out
}

pub fn build_body(cfg: &ProviderConfig, req: &ChatRequest) -> Value {
    let mut body = json!({"model": req.model, "messages": map_messages(req.system.as_deref(), &req.messages), "stream": true});
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(
            req.tools
                .iter()
                .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.input_schema}}))
                .collect(),
        );
    }
    let mut opts = serde_json::Map::new();
    if let Some(t) = req.temperature {
        opts.insert("temperature".into(), json!(t));
    }
    if let Some(t) = req.top_p {
        opts.insert("top_p".into(), json!(t));
    }
    if let Some(m) = req.max_tokens {
        opts.insert("num_predict".into(), json!(m));
    }
    if !req.stop.is_empty() {
        opts.insert("stop".into(), json!(req.stop));
    }
    // Ollama defaults to a small context window; use the catalog's if known.
    if let Some(cw) = cfg.default_models.iter().find(|m| m.id == req.model).and_then(|m| m.context_window) {
        opts.insert("num_ctx".into(), json!(cw.min(32_768)));
    }
    if !opts.is_empty() {
        body["options"] = Value::Object(opts);
    }
    if req.reasoning.is_some() {
        body["think"] = json!(true);
    }
    if req.json_mode {
        body["format"] = json!("json");
    }
    body
}

#[derive(Default)]
pub struct OllamaDecoder {
    saw_call: bool,
    done: bool,
}

impl OllamaDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Decoder for OllamaDecoder {
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError> {
        let Ok(v) = serde_json::from_str::<Value>(f.data.trim()) else { return Ok(vec![]) };
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            let l = e.to_ascii_lowercase();
            return Err(if l.contains("not found") {
                ProviderError::ModelNotFound { message: e.to_string() }
            } else if l.contains("context") && l.contains("exceed") {
                ProviderError::ContextTooLong { message: e.to_string() }
            } else {
                ProviderError::Other { message: e.to_string() }
            });
        }
        let mut out = Vec::new();
        if let Some(m) = v.get("message") {
            if let Some(t) = m.get("thinking").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                out.push(StreamEvent::ThinkingDelta { text: t.to_string(), signature: None });
            }
            if let Some(t) = m.get("content").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                out.push(StreamEvent::TextDelta { text: t.to_string() });
            }
            if let Some(calls) = m.get("tool_calls").and_then(|c| c.as_array()) {
                for c in calls {
                    let Some(name) = c.pointer("/function/name").and_then(|n| n.as_str()) else { continue };
                    let args = match c.pointer("/function/arguments") {
                        Some(Value::String(s)) => crate::stream::parse_tool_args(s),
                        Some(v) if v.is_object() => v.clone(),
                        _ => json!({}),
                    };
                    let id = c.get("id").and_then(|i| i.as_str()).map(String::from).unwrap_or_else(|| format!("call_{}", new_id()));
                    self.saw_call = true;
                    out.push(StreamEvent::ToolCallStart { id: id.clone(), name: name.to_string() });
                    out.push(StreamEvent::ToolCallEnd { id, name: name.to_string(), arguments: args });
                }
            }
        }
        if v.get("done").and_then(|d| d.as_bool()) == Some(true) {
            let input = v.get("prompt_eval_count").and_then(|x| x.as_u64()).unwrap_or(0);
            let output = v.get("eval_count").and_then(|x| x.as_u64()).unwrap_or(0);
            if input > 0 || output > 0 {
                out.push(StreamEvent::Usage { usage: Usage { input_tokens: input, output_tokens: output, ..Default::default() } });
            }
            let reason = if self.saw_call {
                StopReason::ToolUse
            } else if v.get("done_reason").and_then(|r| r.as_str()) == Some("length") {
                StopReason::MaxTokens
            } else {
                StopReason::EndTurn
            };
            self.done = true;
            out.push(StreamEvent::Done { stop_reason: reason });
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            vec![]
        } else {
            vec![StreamEvent::Done { stop_reason: if self.saw_call { StopReason::ToolUse } else { StopReason::EndTurn } }]
        }
    }
}

pub fn parse_tags(cfg: &ProviderConfig, v: &Value) -> Vec<ModelInfo> {
    let Some(arr) = v.get("models").and_then(|m| m.as_array()) else { return vec![] };
    arr.iter()
        .filter_map(|e| {
            let id = e.get("model").or_else(|| e.get("name")).and_then(|n| n.as_str())?;
            if looks_non_chat(id) {
                return None;
            }
            let mut m = base_info(&cfg.id, id);
            let fam = e
                .pointer("/details/families")
                .and_then(|f| f.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(","))
                .unwrap_or_default();
            let lower = format!("{} {}", id.to_ascii_lowercase(), fam.to_ascii_lowercase());
            m.capabilities.vision = lower.contains("clip") || lower.contains("llava") || lower.contains("vision") || lower.contains("-vl") || lower.contains("gemma3");
            if m.capabilities.vision {
                m.input_modalities.push(Modality::Image);
            }
            m.capabilities.reasoning = looks_like_reasoning(id);
            // Ollama's API also serves hosted models (ollama.com): only a local server's
            // models run on this computer and may carry the `local` tag, which the
            // `polymind/local` route trusts to keep prompts on the machine.
            let local = cfg.tier == ProviderTier::Local;
            if local {
                m.pricing = Pricing::Local;
                m.free = true;
            }
            if let (Some(p), Some(q)) = (
                e.pointer("/details/parameter_size").and_then(|x| x.as_str()),
                e.pointer("/details/quantization_level").and_then(|x| x.as_str()),
            ) {
                m.description = Some(format!("{p} {q}"));
            }
            if local {
                push_tag(&mut m.tags, "local");
            }
            derive_tags(&mut m);
            Some(m)
        })
        .collect()
}

#[async_trait::async_trait]
impl Provider for OllamaProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let url = format!("{}/api/tags", root(&self.cfg));
        let v = get_json(self.auth(self.client.get(url))).await?;
        // Installed models only: catalog entries keep their richer metadata but uninstalled ones are not appended.
        let mut listed = parse_tags(&self.cfg, &v);
        for m in listed.iter_mut() {
            if let Some(d) = self.cfg.default_models.iter().find(|d| d.id == m.id) {
                m.capabilities = d.capabilities.clone();
                m.context_window = m.context_window.or(d.context_window);
                for t in &d.tags {
                    push_tag(&mut m.tags, t);
                }
                if d.input_modalities.len() > m.input_modalities.len() {
                    m.input_modalities = d.input_modalities.clone();
                }
            }
        }
        Ok(listed)
    }

    async fn chat_stream(&self, mut req: ChatRequest, cancel: CancellationToken) -> Result<ChatStream, ProviderError> {
        let url = format!("{}/api/chat", root(&self.cfg));
        loop {
            let rb = self.auth(self.client.post(&url)).json(&build_body(&self.cfg, &req));
            match send_checked(rb, &cancel).await {
                Ok(None) => return Ok(cancelled_stream()),
                Ok(Some(resp)) => return Ok(drive(resp, Framing::Ndjson, OllamaDecoder::new(), cancel)),
                // "<model> does not support thinking": answer without `think` instead of failing
                Err(ProviderError::BadRequest { message }) if req.reasoning.is_some() && message.to_ascii_lowercase().contains("does not support thinking") => {
                    req.reasoning = None;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// Format one /api/pull progress line for humans.
pub fn format_pull_progress(v: &Value) -> Option<String> {
    let status = v.get("status").and_then(|s| s.as_str())?;
    let total = v.get("total").and_then(|t| t.as_u64());
    let done = v.get("completed").and_then(|t| t.as_u64());
    Some(match (done, total) {
        (Some(d), Some(t)) if t > 0 => format!("{status} {}%", (d.min(t) as u128 * 100 / t as u128)),
        _ => status.to_string(),
    })
}

/// Pull a model, reporting human-readable progress lines
/// ("pulling manifest", "pulling 1a2b3c4d5e6f 45%", "success").
pub async fn ollama_pull(
    base_url: &str,
    model: &str,
    progress: impl Fn(String) + Send + Sync + 'static,
    cancel: CancellationToken,
) -> Result<(), ProviderError> {
    let b = base_url.trim_end_matches('/');
    let root = b.strip_suffix("/api").unwrap_or(b).to_string();
    let client = build_client();
    let rb = client.post(format!("{root}/api/pull")).json(&json!({"model": model, "stream": true}));
    let resp = match send_checked(rb, &cancel).await? {
        None => return Err(ProviderError::Cancelled),
        Some(r) => r,
    };
    let mut body = resp.bytes_stream();
    let mut lines = crate::sse::LineBuffer::new();
    let mut tracker = PullTracker::default();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            r = tokio::time::timeout(Duration::from_secs(300), body.next()) => r,
        };
        let chunk = match next {
            Err(_) => return Err(ProviderError::network("pull stalled (no data for 300s)")),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(map_reqwest_err(e)),
            Ok(Some(Ok(c))) => c,
        };
        for line in lines.push(chunk.as_ref()) {
            tracker.line(&line, &progress)?;
        }
    }
    // the last line may come without a trailing newline
    for line in lines.finish() {
        tracker.line(&line, &progress)?;
    }
    tracker.result()
}

/// Folds /api/pull progress lines: reports changes, surfaces `error`, and remembers
/// whether the server confirmed the pull with `status: success`.
#[derive(Default)]
struct PullTracker {
    last: String,
    success: bool,
}

impl PullTracker {
    fn line(&mut self, line: &str, progress: &impl Fn(String)) -> Result<(), ProviderError> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return Ok(()) };
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            return Err(ProviderError::other(e.to_string()));
        }
        if v.get("status").and_then(|s| s.as_str()) == Some("success") {
            self.success = true;
        }
        if let Some(msg) = format_pull_progress(&v) {
            if msg != self.last {
                self.last = msg.clone();
                progress(msg);
            }
        }
        Ok(())
    }

    fn result(&self) -> Result<(), ProviderError> {
        if self.success {
            Ok(())
        } else {
            Err(ProviderError::network("model download ended before Ollama reported success"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::replay;

    fn cfg() -> ProviderConfig {
        serde_json::from_value(json!({"id":"ollama","displayName":"Ollama","kind":"ollama","tier":"local","auth":"none"})).unwrap()
    }

    #[test]
    fn ndjson_stream() {
        let fx = "{\"message\":{\"role\":\"assistant\",\"thinking\":\"hmm\"},\"done\":false}\n\
{\"message\":{\"role\":\"assistant\",\"content\":\"Hi\"},\"done\":false}\n\
{\"message\":{\"role\":\"assistant\",\"content\":\"\",\"tool_calls\":[{\"function\":{\"name\":\"ls\",\"arguments\":{\"p\":1}}}]},\"done\":false}\n\
{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"done_reason\":\"stop\",\"prompt_eval_count\":9,\"eval_count\":4}\n";
        let evs = replay(Framing::Ndjson, OllamaDecoder::new(), fx, 11).unwrap();
        assert_eq!(evs[0], StreamEvent::ThinkingDelta { text: "hmm".into(), signature: None });
        assert_eq!(evs[1], StreamEvent::TextDelta { text: "Hi".into() });
        assert!(matches!(&evs[2], StreamEvent::ToolCallStart { name, .. } if name == "ls"));
        assert!(matches!(&evs[3], StreamEvent::ToolCallEnd { arguments, .. } if *arguments == json!({"p": 1})));
        assert!(matches!(evs[4], StreamEvent::Usage { usage } if usage.input_tokens == 9 && usage.output_tokens == 4));
        assert_eq!(evs[5], StreamEvent::Done { stop_reason: StopReason::ToolUse });
    }

    #[test]
    fn error_line() {
        let e = replay(Framing::Ndjson, OllamaDecoder::new(), "{\"error\":\"model 'x' not found\"}\n", 100).unwrap_err();
        assert!(matches!(e, ProviderError::ModelNotFound { .. }));
    }

    #[test]
    fn mapping_and_tags() {
        let msgs = vec![
            Message::new(Role::User, vec![ContentPart::text("see"), ContentPart::Image { media_type: "image/png".into(), data_base64: "QQ".into() }]),
            Message::new(Role::Assistant, vec![ContentPart::ToolCall { id: "1".into(), name: "ls".into(), arguments: json!({}) }]),
            Message::new(Role::Tool, vec![ContentPart::ToolResult { call_id: "1".into(), name: "".into(), content: "out".into(), is_error: false }]),
        ];
        let m = map_messages(None, &msgs);
        assert_eq!(m[0]["images"][0], "QQ");
        assert_eq!(m[1]["tool_calls"][0]["function"]["name"], "ls");
        assert_eq!(m[2]["tool_name"], "ls");
        let req = ChatRequest { model: "m".into(), messages: msgs, reasoning: Some(ReasoningEffort::Low), ..Default::default() };
        assert_eq!(build_body(&cfg(), &req)["think"], true);
        let ms = parse_tags(
            &cfg(),
            &json!({"models":[{"name":"llama3.2:3b","model":"llama3.2:3b","details":{"parameter_size":"3B","quantization_level":"Q4_K_M"}}]}),
        );
        assert_eq!(ms.len(), 1);
        assert!(ms[0].free && ms[0].pricing == Pricing::Local);
    }

    #[test]
    fn hosted_ollama_models_are_not_local() {
        let mut c = cfg();
        c.id = "ollama-cloud".into();
        c.tier = ProviderTier::Paid;
        let ms = parse_tags(&c, &json!({"models":[{"name":"gpt-oss:120b","model":"gpt-oss:120b"}]}));
        assert_eq!(ms.len(), 1);
        assert!(!ms[0].tags.iter().any(|t| t == "local"), "{:?}", ms[0].tags);
        assert!(!ms[0].free && ms[0].pricing != Pricing::Local);
        let ms = parse_tags(&cfg(), &json!({"models":[{"name":"gpt-oss:20b","model":"gpt-oss:20b"}]}));
        assert!(ms[0].tags.iter().any(|t| t == "local"));
    }

    #[test]
    fn empty_system_messages_are_skipped() {
        let msgs = vec![Message::new(Role::System, vec![ContentPart::text("  ")]), Message::user_text("hi")];
        let m = map_messages(Some(""), &msgs);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0]["role"], "user");
    }

    #[test]
    fn stream_without_done_line_ends_once() {
        let fx = "{\"message\":{\"role\":\"assistant\",\"content\":\"partial\"},\"done\":false}";
        let evs = replay(Framing::Ndjson, OllamaDecoder::new(), fx, 7).unwrap();
        assert_eq!(evs, vec![StreamEvent::TextDelta { text: "partial".into() }, StreamEvent::Done { stop_reason: StopReason::EndTurn }]);
    }

    #[test]
    fn pull_progress() {
        assert_eq!(format_pull_progress(&json!({"status":"pulling abc","total":200,"completed":50})).unwrap(), "pulling abc 25%");
        assert_eq!(format_pull_progress(&json!({"status":"success"})).unwrap(), "success");
        assert_eq!(format_pull_progress(&json!({"status":"pulling abc","total":100,"completed":150})).unwrap(), "pulling abc 100%");
    }

    #[test]
    fn pull_tracker_needs_success_and_surfaces_errors() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let progress = move |m: String| s2.lock().unwrap().push(m);
        let mut t = PullTracker::default();
        t.line("{\"status\":\"pulling manifest\"}", &progress).unwrap();
        t.line("{\"status\":\"pulling manifest\"}", &progress).unwrap();
        assert!(t.result().is_err(), "a cut-off pull is not a success");
        t.line("{\"status\":\"success\"}", &progress).unwrap();
        assert!(t.result().is_ok());
        assert_eq!(*seen.lock().unwrap(), vec!["pulling manifest".to_string(), "success".to_string()]);
        let mut t = PullTracker::default();
        assert!(t.line("{\"error\":\"pull model manifest: file does not exist\"}", &progress).is_err());
    }
}
