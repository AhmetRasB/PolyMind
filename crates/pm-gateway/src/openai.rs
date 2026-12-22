//! OpenAI Chat Completions <-> pm-types mapping.

use std::collections::HashMap;

use pm_types::*;
use serde_json::{json, Map, Value};

use crate::common::*;
use crate::routing;

pub struct ParsedChat {
    pub req: ChatRequest,
    pub target: RouteTarget,
    pub prefs: RoutingPrefs,
    pub stream: bool,
}

fn effort_from(s: &str) -> Option<ReasoningEffort> {
    match s {
        "low" | "minimal" => Some(ReasoningEffort::Low),
        "medium" => Some(ReasoningEffort::Medium),
        "high" => Some(ReasoningEffort::High),
        _ => None,
    }
}

/// Split `data:image/png;base64,xxx`.
fn parse_data_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let media = meta.split(';').next().unwrap_or("image/png");
    meta.contains("base64").then(|| (media.to_string(), data.to_string()))
}

fn content_parts(content: &Value) -> Vec<ContentPart> {
    match content {
        Value::String(s) => {
            if s.is_empty() {
                vec![]
            } else {
                vec![ContentPart::text(s.clone())]
            }
        }
        Value::Array(items) => {
            let mut out = vec![];
            for it in items {
                match it.get("type").and_then(|t| t.as_str()).unwrap_or("text") {
                    "text" | "input_text" => {
                        if let Some(t) = it.get("text").and_then(|t| t.as_str()) {
                            out.push(ContentPart::text(t));
                        }
                    }
                    "image_url" | "input_image" => {
                        let url = it
                            .get("image_url")
                            .and_then(|u| u.as_str().or_else(|| u.get("url").and_then(|x| x.as_str())))
                            .unwrap_or("");
                        match parse_data_url(url) {
                            Some((media_type, data_base64)) => out.push(ContentPart::Image { media_type, data_base64 }),
                            None if !url.is_empty() => out.push(ContentPart::text(format!("[image: {url}]"))),
                            None => {}
                        }
                    }
                    _ => {}
                }
            }
            out
        }
        _ => vec![],
    }
}

fn plain_text(content: &Value) -> String {
    content_parts(content)
        .iter()
        .filter_map(|p| match p {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn convert_messages(msgs: &[Value]) -> (Option<String>, Vec<Message>) {
    let mut system: Vec<String> = vec![];
    let mut out: Vec<Message> = vec![];
    let mut call_names: HashMap<String, String> = HashMap::new();
    for m in msgs {
        let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("user");
        let content = m.get("content").unwrap_or(&Value::Null);
        match role {
            "system" | "developer" => {
                let t = plain_text(content);
                if !t.is_empty() {
                    system.push(t);
                }
            }
            "assistant" => {
                let mut parts = content_parts(content);
                if let Some(calls) = m.get("tool_calls").and_then(|c| c.as_array()) {
                    for c in calls {
                        let id = c.get("id").and_then(|x| x.as_str()).map(String::from).unwrap_or_else(|| format!("call_{}", new_id()));
                        let f = c.get("function").unwrap_or(&Value::Null);
                        let name = f.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let args = match f.get("arguments") {
                            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                            Some(v) if v.is_object() => v.clone(),
                            _ => json!({}),
                        };
                        call_names.insert(id.clone(), name.clone());
                        parts.push(ContentPart::ToolCall { id, name, arguments: args });
                    }
                }
                if !parts.is_empty() {
                    out.push(Message::new(Role::Assistant, parts));
                }
            }
            "tool" => {
                let call_id = m.get("tool_call_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let name = call_names.get(&call_id).cloned().or_else(|| m.get("name").and_then(|x| x.as_str()).map(String::from)).unwrap_or_default();
                out.push(Message::new(
                    Role::Tool,
                    vec![ContentPart::ToolResult { call_id, name, content: plain_text(content), is_error: false }],
                ));
            }
            _ => {
                let parts = content_parts(content);
                if !parts.is_empty() {
                    out.push(Message::new(Role::User, parts));
                }
            }
        }
    }
    let system = if system.is_empty() { None } else { Some(system.join("\n\n")) };
    (system, out)
}

pub fn parse_chat_request(v: &Value) -> Result<ParsedChat, String> {
    let obj = v.as_object().ok_or("request body must be a JSON object")?;
    let msgs = obj.get("messages").and_then(|m| m.as_array()).ok_or("`messages` is required")?;
    let (system, messages) = convert_messages(msgs);
    if messages.is_empty() {
        return Err("`messages` has no usable content".into());
    }
    let requested_model = obj.get("model").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let models: Vec<String> = obj
        .get("models")
        .and_then(|m| m.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let target = routing::target_from(&requested_model, &models);
    let prefs = routing::prefs_from(obj.get("provider"), &target);

    let tool_choice_none = obj.get("tool_choice").and_then(|t| t.as_str()) == Some("none");
    let tools: Vec<ToolSpec> = if tool_choice_none {
        vec![]
    } else {
        obj.get("tools")
            .and_then(|t| t.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        let f = t.get("function")?;
                        Some(ToolSpec {
                            name: f.get("name")?.as_str()?.to_string(),
                            description: f.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string(),
                            input_schema: f.get("parameters").cloned().unwrap_or_else(|| json!({"type":"object","properties":{}})),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let stop = match obj.get("stop") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    };
    let reasoning = obj
        .get("reasoning_effort")
        .and_then(|x| x.as_str())
        .or_else(|| obj.get("reasoning").and_then(|r| r.get("effort")).and_then(|x| x.as_str()))
        .and_then(effort_from);
    let json_mode = obj
        .get("response_format")
        .and_then(|r| r.get("type"))
        .and_then(|t| t.as_str())
        .map(|t| t == "json_object" || t == "json_schema")
        .unwrap_or(false);
    let model_local = match &target {
        RouteTarget::Model { model, .. } => model.model.clone(),
        _ => String::new(),
    };
    let req = ChatRequest {
        model: model_local,
        system,
        messages,
        tools,
        temperature: obj.get("temperature").and_then(|x| x.as_f64()).map(|x| x as f32),
        top_p: obj.get("top_p").and_then(|x| x.as_f64()).map(|x| x as f32),
        max_tokens: obj
            .get("max_completion_tokens")
            .or_else(|| obj.get("max_tokens"))
            .and_then(|x| x.as_u64())
            .map(|x| x.min(u64::from(u32::MAX)) as u32),
        reasoning,
        stop,
        json_mode,
    };
    Ok(ParsedChat {
        req,
        target,
        prefs,
        stream: obj.get("stream").and_then(|s| s.as_bool()).unwrap_or(false),
    })
}

pub fn finish_reason(s: StopReason) -> &'static str {
    match s {
        StopReason::ToolUse => "tool_calls",
        StopReason::MaxTokens => "length",
        _ => "stop",
    }
}

// ----------------------------------------------------------- streaming ----

struct ToolSlot {
    id: String,
    got_args: bool,
}

pub struct ChunkEncoder {
    id: String,
    created: i64,
    model: String,
    role_sent: bool,
    finished: bool,
    tools: Vec<ToolSlot>,
    usage: Option<Usage>,
}

impl ChunkEncoder {
    pub fn new(model: &str) -> Self {
        Self::with_id(model, format!("chatcmpl-{}", new_id()), now_ms() / 1000)
    }

    pub fn with_id(model: &str, id: String, created: i64) -> Self {
        Self { id, created, model: model.to_string(), role_sent: false, finished: false, tools: vec![], usage: None }
    }

    fn chunk(&self, delta: Value, finish: Option<&str>, usage: Option<&Usage>) -> SseItem {
        let mut o = Map::new();
        o.insert("id".into(), json!(self.id));
        o.insert("object".into(), json!("chat.completion.chunk"));
        o.insert("created".into(), json!(self.created));
        o.insert("model".into(), json!(self.model));
        o.insert("choices".into(), json!([{"index":0,"delta":delta,"finish_reason":finish}]));
        if let Some(u) = usage {
            o.insert("usage".into(), usage_json_openai(u));
        }
        SseItem::data(&Value::Object(o))
    }

    fn ensure_role(&mut self, out: &mut Vec<SseItem>) {
        if !self.role_sent {
            self.role_sent = true;
            out.push(self.chunk(json!({"role":"assistant","content":""}), None, None));
        }
    }

    fn slot(&mut self, id: &str) -> usize {
        if let Some(i) = self.tools.iter().position(|t| t.id == id) {
            return i;
        }
        self.tools.push(ToolSlot { id: id.to_string(), got_args: false });
        self.tools.len() - 1
    }
}

impl Encoder for ChunkEncoder {
    fn push(&mut self, ev: &StreamEvent) -> Vec<SseItem> {
        let mut out = vec![];
        self.ensure_role(&mut out);
        match ev {
            StreamEvent::TextDelta { text } => out.push(self.chunk(json!({"content": text}), None, None)),
            StreamEvent::ThinkingDelta { text, .. } => {
                out.push(self.chunk(json!({"reasoning_content": text}), None, None))
            }
            StreamEvent::ToolCallStart { id, name } => {
                let known = self.tools.iter().any(|t| &t.id == id);
                let idx = self.slot(id);
                if !known {
                    out.push(self.chunk(
                        json!({"tool_calls":[{"index":idx,"id":id,"type":"function","function":{"name":name,"arguments":""}}]}),
                        None,
                        None,
                    ));
                }
            }
            StreamEvent::ToolCallDelta { id, arguments_delta } => {
                let idx = self.slot(id);
                self.tools[idx].got_args = true;
                out.push(self.chunk(
                    json!({"tool_calls":[{"index":idx,"function":{"arguments":arguments_delta}}]}),
                    None,
                    None,
                ));
            }
            StreamEvent::ToolCallEnd { id, name, arguments } => {
                let known = self.tools.iter().any(|t| &t.id == id);
                let idx = self.slot(id);
                let args = if arguments.is_null() { "{}".to_string() } else { arguments.to_string() };
                if !known {
                    out.push(self.chunk(
                        json!({"tool_calls":[{"index":idx,"id":id,"type":"function","function":{"name":name,"arguments":args}}]}),
                        None,
                        None,
                    ));
                } else if !self.tools[idx].got_args {
                    // started earlier but no argument deltas: send the final arguments (`{}` when there are none),
                    // so clients never see an empty `arguments` string they cannot parse
                    self.tools[idx].got_args = true;
                    out.push(self.chunk(json!({"tool_calls":[{"index":idx,"function":{"arguments":args}}]}), None, None));
                }
            }
            StreamEvent::Usage { usage } => self.usage = Some(*usage),
            StreamEvent::Done { stop_reason } => {
                self.finished = true;
                let u = self.usage.unwrap_or_default();
                out.push(self.chunk(json!({}), Some(finish_reason(*stop_reason)), Some(&u)));
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<SseItem> {
        let mut out = vec![];
        if !self.finished {
            self.ensure_role(&mut out);
            self.finished = true;
            let reason = if self.tools.is_empty() { "stop" } else { "tool_calls" };
            let u = self.usage.unwrap_or_default();
            out.push(self.chunk(json!({}), Some(reason), Some(&u)));
        }
        out.push(SseItem::done());
        out
    }

    fn error(&mut self, e: &ProviderError) -> Vec<SseItem> {
        let (code, kind) = error_status(e);
        self.finished = true;
        vec![SseItem::data(&json!({"error": {"message": e.to_string(), "type": kind, "code": code}})), SseItem::done()]
    }
}

pub fn completion_json(id: &str, created: i64, model: &str, agg: &Aggregate) -> Value {
    let mut msg = Map::new();
    msg.insert("role".into(), json!("assistant"));
    msg.insert(
        "content".into(),
        if agg.text.is_empty() && !agg.tools.is_empty() { Value::Null } else { json!(agg.text) },
    );
    if !agg.thinking.is_empty() {
        msg.insert("reasoning_content".into(), json!(agg.thinking));
    }
    if !agg.tools.is_empty() {
        let calls: Vec<Value> = agg
            .tools
            .iter()
            .map(|t| {
                let args = if t.args.trim().is_empty() { "{}".to_string() } else { t.args.clone() };
                json!({"id": t.id, "type": "function", "function": {"name": t.name, "arguments": args}})
            })
            .collect();
        msg.insert("tool_calls".into(), json!(calls));
    }
    let stop = agg.stop.unwrap_or(if agg.tools.is_empty() { StopReason::EndTurn } else { StopReason::ToolUse });
    json!({
        "id": id,
        "object": "chat.completion",
        "created": created,
        "model": model,
        "choices": [{"index":0, "message": msg, "finish_reason": finish_reason(stop)}],
        "usage": usage_json_openai(&agg.usage),
    })
}

pub fn error_json(e: &ProviderError) -> Value {
    let (code, kind) = error_status(e);
    json!({"error": {"message": e.to_string(), "type": kind, "code": code}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_request() {
        let v = json!({
            "model": "groq/llama-3.3-70b-versatile",
            "models": ["nim/x"],
            "provider": {"sort":"throughput"},
            "messages": [
                {"role":"system","content":"be brief"},
                {"role":"user","content":[{"type":"text","text":"hi"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}}]},
                {"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"ls","arguments":"{\"p\":1}"}}]},
                {"role":"tool","tool_call_id":"c1","content":"ok"}
            ],
            "tools":[{"type":"function","function":{"name":"ls","description":"d","parameters":{"type":"object"}}}],
            "temperature": 0.5, "max_tokens": 100, "stream": true, "reasoning_effort":"high",
            "stop":"X", "response_format":{"type":"json_object"}
        });
        let p = parse_chat_request(&v).unwrap();
        assert!(p.stream);
        assert_eq!(p.req.system.as_deref(), Some("be brief"));
        assert_eq!(p.req.model, "llama-3.3-70b-versatile");
        assert_eq!(p.req.messages.len(), 3);
        assert!(matches!(p.req.messages[0].parts[1], ContentPart::Image { .. }));
        match &p.req.messages[2].parts[0] {
            ContentPart::ToolResult { call_id, name, content, .. } => {
                assert_eq!((call_id.as_str(), name.as_str(), content.as_str()), ("c1", "ls", "ok"));
            }
            _ => panic!(),
        }
        assert_eq!(p.req.messages[1].tool_calls()[0].2, &json!({"p":1}));
        assert_eq!(p.req.tools.len(), 1);
        assert_eq!(p.req.temperature, Some(0.5));
        assert_eq!(p.req.max_tokens, Some(100));
        assert_eq!(p.req.reasoning, Some(ReasoningEffort::High));
        assert_eq!(p.req.stop, vec!["X"]);
        assert!(p.req.json_mode);
        assert_eq!(p.prefs.sort, RouteSort::Throughput);
        assert!(matches!(p.target, RouteTarget::Model { ref fallbacks, .. } if fallbacks.len() == 1));
    }

    #[test]
    fn rejects_bad_requests() {
        assert!(parse_chat_request(&json!([])).is_err());
        assert!(parse_chat_request(&json!({"model":"x"})).is_err());
        assert!(parse_chat_request(&json!({"messages":[]})).is_err());
    }

    fn enc() -> ChunkEncoder {
        ChunkEncoder::with_id("groq/m", "chatcmpl-1".into(), 100)
    }

    #[test]
    fn sse_text_snapshot() {
        let mut e = enc();
        let mut wire = String::new();
        for ev in [
            StreamEvent::TextDelta { text: "Hel".into() },
            StreamEvent::Usage { usage: Usage { input_tokens: 3, output_tokens: 2, ..Default::default() } },
            StreamEvent::Done { stop_reason: StopReason::EndTurn },
        ] {
            for i in e.push(&ev) {
                wire.push_str(&i.to_wire());
            }
        }
        for i in e.finish() {
            wire.push_str(&i.to_wire());
        }
        let blocks: Vec<&str> = wire.split("\n\n").filter(|b| !b.is_empty()).collect();
        assert_eq!(blocks.len(), 4);
        assert!(blocks.iter().all(|b| b.starts_with("data: ")));
        let j = |i: usize| -> Value { serde_json::from_str(&blocks[i]["data: ".len()..]).unwrap() };
        let base = |delta: Value, fin: Value| json!({"id":"chatcmpl-1","object":"chat.completion.chunk","created":100,"model":"groq/m","choices":[{"index":0,"delta":delta,"finish_reason":fin}]});
        assert_eq!(j(0), base(json!({"role":"assistant","content":""}), Value::Null));
        assert_eq!(j(1), base(json!({"content":"Hel"}), Value::Null));
        let mut last = base(json!({}), json!("stop"));
        last["usage"] = json!({"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,"prompt_tokens_details":{"cached_tokens":0},"completion_tokens_details":{"reasoning_tokens":0}});
        assert_eq!(j(2), last);
        assert_eq!(blocks[3], "data: [DONE]");
    }

    #[test]
    fn sse_tool_calls_and_reasoning() {
        let mut e = enc();
        let mut items = vec![];
        items.extend(e.push(&StreamEvent::ThinkingDelta { text: "hm".into(), signature: None }));
        items.extend(e.push(&StreamEvent::ToolCallStart { id: "a".into(), name: "ls".into() }));
        items.extend(e.push(&StreamEvent::ToolCallDelta { id: "a".into(), arguments_delta: "{\"x\"".into() }));
        items.extend(e.push(&StreamEvent::ToolCallEnd { id: "a".into(), name: "ls".into(), arguments: json!({"x":1}) }));
        // second call arrives only as End
        items.extend(e.push(&StreamEvent::ToolCallEnd { id: "b".into(), name: "cat".into(), arguments: json!({}) }));
        items.extend(e.push(&StreamEvent::Done { stop_reason: StopReason::ToolUse }));
        let data: Vec<Value> = items.iter().map(|i| serde_json::from_str(&i.data).unwrap()).collect();
        assert_eq!(data[1]["choices"][0]["delta"]["reasoning_content"], "hm");
        assert_eq!(data[2]["choices"][0]["delta"]["tool_calls"][0]["id"], "a");
        assert_eq!(data[2]["choices"][0]["delta"]["tool_calls"][0]["index"], 0);
        assert_eq!(data[3]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"], "{\"x\"");
        // End for "a" adds nothing since deltas were seen; "b" gets start+args in one chunk
        assert_eq!(data.len(), 6);
        assert_eq!(data[4]["choices"][0]["delta"]["tool_calls"][0]["index"], 1);
        assert_eq!(data[4]["choices"][0]["delta"]["tool_calls"][0]["function"]["name"], "cat");
        assert_eq!(data[5]["choices"][0]["finish_reason"], "tool_calls");
        assert!(data[5]["usage"].is_object());
    }

    #[test]
    fn null_tool_arguments_become_an_empty_object() {
        let mut e = enc();
        let items = e.push(&StreamEvent::ToolCallEnd { id: "z".into(), name: "n".into(), arguments: Value::Null });
        let last: Value = serde_json::from_str(&items.last().unwrap().data).unwrap();
        assert_eq!(last["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"], "{}");
        let p = parse_chat_request(&json!({"messages":[{"role":"user","content":"x"}],"max_tokens": 10_000_000_000u64})).unwrap();
        assert_eq!(p.req.max_tokens, Some(u32::MAX));
        // started, no deltas, ended without arguments: still gets a parsable `{}`
        let mut e = enc();
        e.push(&StreamEvent::ToolCallStart { id: "s".into(), name: "n".into() });
        let items = e.push(&StreamEvent::ToolCallEnd { id: "s".into(), name: "n".into(), arguments: Value::Null });
        assert_eq!(items.len(), 1);
        let v: Value = serde_json::from_str(&items[0].data).unwrap();
        assert_eq!(v["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"], "{}");
        // a second End for the same call adds nothing
        assert!(e.push(&StreamEvent::ToolCallEnd { id: "s".into(), name: "n".into(), arguments: Value::Null }).is_empty());
    }

    #[test]
    fn aggregates_non_stream() {
        let mut a = Aggregate::default();
        a.push(&StreamEvent::TextDelta { text: "a".into() });
        a.push(&StreamEvent::TextDelta { text: "b".into() });
        a.push(&StreamEvent::ToolCallStart { id: "t".into(), name: "n".into() });
        a.push(&StreamEvent::ToolCallEnd { id: "t".into(), name: "n".into(), arguments: json!({"k":2}) });
        a.push(&StreamEvent::Done { stop_reason: StopReason::ToolUse });
        let v = completion_json("x", 1, "p/m", &a);
        assert_eq!(v["choices"][0]["message"]["content"], "ab");
        assert_eq!(v["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(v["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"], "{\"k\":2}");
    }
}
