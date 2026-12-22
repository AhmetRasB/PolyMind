//! Anthropic Messages API <-> pm-types mapping (so Claude Code can point
//! ANTHROPIC_BASE_URL at the gateway).

use pm_types::*;
use serde_json::{json, Value};

use crate::common::*;
use crate::routing;

pub struct ParsedMessages {
    pub req: ChatRequest,
    pub target: RouteTarget,
    pub prefs: RoutingPrefs,
    pub stream: bool,
}

fn blocks_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub fn parse_messages_request(v: &Value) -> Result<ParsedMessages, String> {
    let obj = v.as_object().ok_or("request body must be a JSON object")?;
    let msgs = obj.get("messages").and_then(|m| m.as_array()).ok_or("`messages` is required")?;
    let system = obj.get("system").map(blocks_text).filter(|s| !s.trim().is_empty());

    let mut call_names = std::collections::HashMap::<String, String>::new();
    let mut messages: Vec<Message> = vec![];
    for m in msgs {
        let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("user");
        let content = m.get("content").unwrap_or(&Value::Null);
        let blocks: Vec<Value> = match content {
            Value::String(s) => vec![json!({"type":"text","text":s})],
            Value::Array(a) => a.clone(),
            _ => vec![],
        };
        if role == "assistant" {
            let mut parts = vec![];
            for b in &blocks {
                match b.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "text" => {
                        if let Some(t) = b.get("text").and_then(|t| t.as_str()) {
                            if !t.is_empty() {
                                parts.push(ContentPart::text(t));
                            }
                        }
                    }
                    "thinking" => {
                        if let Some(t) = b.get("thinking").and_then(|t| t.as_str()) {
                            parts.push(ContentPart::Thinking {
                                text: t.to_string(),
                                signature: b.get("signature").and_then(|s| s.as_str()).map(String::from),
                            });
                        }
                    }
                    "tool_use" => {
                        let id = b.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let name = b.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        call_names.insert(id.clone(), name.clone());
                        parts.push(ContentPart::ToolCall { id, name, arguments: b.get("input").cloned().unwrap_or_else(|| json!({})) });
                    }
                    _ => {}
                }
            }
            if !parts.is_empty() {
                messages.push(Message::new(Role::Assistant, parts));
            }
        } else {
            let mut results = vec![];
            let mut user_parts = vec![];
            for b in &blocks {
                match b.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "text" => {
                        if let Some(t) = b.get("text").and_then(|t| t.as_str()) {
                            if !t.is_empty() {
                                user_parts.push(ContentPart::text(t));
                            }
                        }
                    }
                    "image" => {
                        let src = b.get("source").unwrap_or(&Value::Null);
                        match src.get("type").and_then(|t| t.as_str()) {
                            Some("base64") => user_parts.push(ContentPart::Image {
                                media_type: src.get("media_type").and_then(|x| x.as_str()).unwrap_or("image/png").to_string(),
                                data_base64: src.get("data").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                            }),
                            Some("url") => {
                                let u = src.get("url").and_then(|x| x.as_str()).unwrap_or("");
                                user_parts.push(ContentPart::text(format!("[image: {u}]")));
                            }
                            _ => {}
                        }
                    }
                    "tool_result" => {
                        let call_id = b.get("tool_use_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        results.push(ContentPart::ToolResult {
                            name: call_names.get(&call_id).cloned().unwrap_or_default(),
                            call_id,
                            content: b.get("content").map(blocks_text).unwrap_or_default(),
                            is_error: b.get("is_error").and_then(|x| x.as_bool()).unwrap_or(false),
                        });
                    }
                    _ => {}
                }
            }
            if !results.is_empty() {
                messages.push(Message::new(Role::Tool, results));
            }
            if !user_parts.is_empty() {
                messages.push(Message::new(Role::User, user_parts));
            }
        }
    }
    if messages.is_empty() {
        return Err("`messages` has no usable content".into());
    }
    let tools: Vec<ToolSpec> = obj
        .get("tools")
        .and_then(|t| t.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    Some(ToolSpec {
                        name: t.get("name")?.as_str()?.to_string(),
                        description: t.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string(),
                        input_schema: t.get("input_schema").cloned().unwrap_or_else(|| json!({"type":"object","properties":{}})),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let reasoning = obj.get("thinking").and_then(|t| {
        if t.get("type").and_then(|x| x.as_str()) != Some("enabled") {
            return None;
        }
        let b = t.get("budget_tokens").and_then(|x| x.as_u64()).unwrap_or(4096);
        Some(if b <= 2048 {
            ReasoningEffort::Low
        } else if b <= 12000 {
            ReasoningEffort::Medium
        } else {
            ReasoningEffort::High
        })
    });
    let requested_model = obj.get("model").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let target = routing::target_from(&requested_model, &[]);
    let prefs = routing::prefs_from(None, &target);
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
        max_tokens: obj.get("max_tokens").and_then(|x| x.as_u64()).map(|x| x.min(u64::from(u32::MAX)) as u32),
        reasoning,
        stop: obj
            .get("stop_sequences")
            .and_then(|s| s.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default(),
        json_mode: false,
    };
    Ok(ParsedMessages { req, target, prefs, stream: obj.get("stream").and_then(|s| s.as_bool()).unwrap_or(false) })
}

/// Rough token estimate for /v1/messages/count_tokens.
pub fn estimate_tokens(v: &Value) -> u64 {
    (v.to_string().chars().count() as u64 / 4).max(1)
}

pub fn stop_reason(s: StopReason) -> &'static str {
    match s {
        StopReason::ToolUse => "tool_use",
        StopReason::MaxTokens => "max_tokens",
        StopReason::StopSequence => "stop_sequence",
        _ => "end_turn",
    }
}

pub fn error_json(e: &ProviderError) -> Value {
    let (_, kind) = error_status(e);
    json!({"type":"error","error":{"type":kind,"message":e.to_string()}})
}

pub fn message_json(id: &str, model: &str, agg: &Aggregate) -> Value {
    let mut content: Vec<Value> = vec![];
    if !agg.thinking.is_empty() {
        content.push(json!({"type":"thinking","thinking":agg.thinking,"signature":""}));
    }
    if !agg.text.is_empty() {
        content.push(json!({"type":"text","text":agg.text}));
    }
    for t in &agg.tools {
        content.push(json!({"type":"tool_use","id":t.id,"name":t.name,"input":Aggregate::args_json(t)}));
    }
    if content.is_empty() {
        content.push(json!({"type":"text","text":""}));
    }
    let stop = agg.stop.unwrap_or(if agg.tools.is_empty() { StopReason::EndTurn } else { StopReason::ToolUse });
    json!({
        "id": id, "type": "message", "role": "assistant", "model": model,
        "content": content,
        "stop_reason": stop_reason(stop), "stop_sequence": null,
        "usage": {"input_tokens": agg.usage.input_tokens, "output_tokens": agg.usage.output_tokens,
                  "cache_read_input_tokens": agg.usage.cached_input_tokens},
    })
}

#[derive(PartialEq, Clone, Copy)]
enum Open {
    None,
    Text,
    Thinking,
    Tool,
}

pub struct EventEncoder {
    id: String,
    model: String,
    started: bool,
    finished: bool,
    next_index: usize,
    open: Open,
    open_index: usize,
    tool_ids: Vec<String>,
    tool_got_args: Vec<bool>,
    current_tool: Option<usize>,
    usage: Usage,
}

impl EventEncoder {
    pub fn new(model: &str) -> Self {
        Self::with_id(model, format!("msg_{}", new_id()))
    }

    pub fn with_id(model: &str, id: String) -> Self {
        Self {
            id,
            model: model.to_string(),
            started: false,
            finished: false,
            next_index: 0,
            open: Open::None,
            open_index: 0,
            tool_ids: vec![],
            tool_got_args: vec![],
            current_tool: None,
            usage: Usage::default(),
        }
    }

    fn start(&mut self, out: &mut Vec<SseItem>) {
        if self.started {
            return;
        }
        self.started = true;
        out.push(SseItem::named(
            "message_start",
            &json!({"type":"message_start","message":{
                "id":self.id,"type":"message","role":"assistant","model":self.model,"content":[],
                "stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":0,"output_tokens":0}}}),
        ));
        out.push(SseItem::named("ping", &json!({"type":"ping"})));
    }

    fn close(&mut self, out: &mut Vec<SseItem>) {
        if self.open != Open::None {
            out.push(SseItem::named("content_block_stop", &json!({"type":"content_block_stop","index":self.open_index})));
            self.open = Open::None;
            self.current_tool = None;
        }
    }

    fn open_block(&mut self, kind: Open, block: Value, out: &mut Vec<SseItem>) {
        self.close(out);
        self.open = kind;
        self.open_index = self.next_index;
        self.next_index += 1;
        out.push(SseItem::named(
            "content_block_start",
            &json!({"type":"content_block_start","index":self.open_index,"content_block":block}),
        ));
    }

    fn delta(&self, delta: Value) -> SseItem {
        SseItem::named("content_block_delta", &json!({"type":"content_block_delta","index":self.open_index,"delta":delta}))
    }
}

impl Encoder for EventEncoder {
    fn push(&mut self, ev: &StreamEvent) -> Vec<SseItem> {
        let mut out = vec![];
        self.start(&mut out);
        match ev {
            StreamEvent::TextDelta { text } => {
                if self.open != Open::Text {
                    self.open_block(Open::Text, json!({"type":"text","text":""}), &mut out);
                }
                out.push(self.delta(json!({"type":"text_delta","text":text})));
            }
            StreamEvent::ThinkingDelta { text, signature } => {
                if self.open != Open::Thinking {
                    self.open_block(Open::Thinking, json!({"type":"thinking","thinking":"","signature":""}), &mut out);
                }
                out.push(self.delta(json!({"type":"thinking_delta","thinking":text})));
                if let Some(sig) = signature {
                    out.push(self.delta(json!({"type":"signature_delta","signature":sig})));
                }
            }
            StreamEvent::ToolCallStart { id, name } => {
                if !self.tool_ids.contains(id) {
                    self.tool_ids.push(id.clone());
                    self.tool_got_args.push(false);
                    self.open_block(Open::Tool, json!({"type":"tool_use","id":id,"name":name,"input":{}}), &mut out);
                    self.current_tool = Some(self.tool_ids.len() - 1);
                }
            }
            StreamEvent::ToolCallDelta { id, arguments_delta } => {
                if let Some(i) = self.tool_ids.iter().position(|t| t == id) {
                    self.tool_got_args[i] = true;
                    if !arguments_delta.is_empty() && self.current_tool == Some(i) {
                        out.push(self.delta(json!({"type":"input_json_delta","partial_json":arguments_delta})));
                    }
                }
            }
            StreamEvent::ToolCallEnd { id, name, arguments } => {
                match self.tool_ids.iter().position(|t| t == id) {
                    Some(i) => {
                        if !self.tool_got_args[i] && self.current_tool == Some(i) && !arguments.is_null() {
                            self.tool_got_args[i] = true;
                            out.push(self.delta(json!({"type":"input_json_delta","partial_json":arguments.to_string()})));
                        }
                    }
                    None => {
                        self.tool_ids.push(id.clone());
                        self.tool_got_args.push(true);
                        self.open_block(Open::Tool, json!({"type":"tool_use","id":id,"name":name,"input":{}}), &mut out);
                        let args = if arguments.is_null() { "{}".to_string() } else { arguments.to_string() };
                        out.push(self.delta(json!({"type":"input_json_delta","partial_json":args})));
                    }
                }
                self.close(&mut out);
            }
            StreamEvent::Usage { usage } => self.usage = *usage,
            StreamEvent::Done { stop_reason: sr } => {
                self.close(&mut out);
                self.finished = true;
                out.push(SseItem::named(
                    "message_delta",
                    &json!({"type":"message_delta","delta":{"stop_reason":stop_reason(*sr),"stop_sequence":null},
                            "usage":{"input_tokens":self.usage.input_tokens,"output_tokens":self.usage.output_tokens}}),
                ));
                out.push(SseItem::named("message_stop", &json!({"type":"message_stop"})));
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<SseItem> {
        let mut out = vec![];
        if !self.finished {
            self.start(&mut out);
            self.close(&mut out);
            self.finished = true;
            let sr = if self.tool_ids.is_empty() { "end_turn" } else { "tool_use" };
            out.push(SseItem::named(
                "message_delta",
                &json!({"type":"message_delta","delta":{"stop_reason":sr,"stop_sequence":null},
                        "usage":{"input_tokens":self.usage.input_tokens,"output_tokens":self.usage.output_tokens}}),
            ));
            out.push(SseItem::named("message_stop", &json!({"type":"message_stop"})));
        }
        out
    }

    fn error(&mut self, e: &ProviderError) -> Vec<SseItem> {
        let mut out = vec![];
        self.close(&mut out);
        self.finished = true;
        out.push(SseItem::named("error", &error_json(e)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_request() {
        let v = json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 1024,
            "system": [{"type":"text","text":"sys"}],
            "thinking": {"type":"enabled","budget_tokens": 20000},
            "stop_sequences": ["END"],
            "tools": [{"name":"read","description":"d","input_schema":{"type":"object"}}],
            "messages": [
                {"role":"user","content":"hi"},
                {"role":"assistant","content":[{"type":"text","text":"let me"},{"type":"tool_use","id":"tu1","name":"read","input":{"p":"a"}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"tu1","content":[{"type":"text","text":"file"}]},{"type":"text","text":"continue"}]}
            ]
        });
        let p = parse_messages_request(&v).unwrap();
        assert_eq!(p.target, RouteTarget::Auto { tags: vec![] });
        assert_eq!(p.req.system.as_deref(), Some("sys"));
        assert_eq!(p.req.reasoning, Some(ReasoningEffort::High));
        assert_eq!(p.req.max_tokens, Some(1024));
        assert_eq!(p.req.messages.len(), 4);
        assert_eq!(p.req.messages[1].tool_calls()[0].1, "read");
        match &p.req.messages[2].parts[0] {
            ContentPart::ToolResult { name, content, .. } => assert_eq!((name.as_str(), content.as_str()), ("read", "file")),
            _ => panic!(),
        }
        assert_eq!(p.req.messages[3].role, Role::User);
        assert_eq!(p.req.stop, vec!["END"]);

        let p = parse_messages_request(&json!({"model":"groq/llama","messages":[{"role":"user","content":"x"}]})).unwrap();
        assert!(matches!(p.target, RouteTarget::Model { .. }));
    }

    #[test]
    fn stream_events_sequence() {
        let mut e = EventEncoder::with_id("groq/m", "msg_1".into());
        let mut names = vec![];
        let evs = [
            StreamEvent::ThinkingDelta { text: "t".into(), signature: None },
            StreamEvent::TextDelta { text: "Hi".into() },
            StreamEvent::ToolCallStart { id: "a".into(), name: "ls".into() },
            StreamEvent::ToolCallDelta { id: "a".into(), arguments_delta: "{}".into() },
            StreamEvent::ToolCallEnd { id: "a".into(), name: "ls".into(), arguments: json!({}) },
            StreamEvent::Usage { usage: Usage { input_tokens: 5, output_tokens: 7, ..Default::default() } },
            StreamEvent::Done { stop_reason: StopReason::ToolUse },
        ];
        let mut all = vec![];
        for ev in &evs {
            all.extend(e.push(ev));
        }
        all.extend(e.finish());
        for i in &all {
            names.push(i.event.unwrap());
        }
        assert_eq!(
            names,
            vec![
                "message_start", "ping", "content_block_start", "content_block_delta", "content_block_stop",
                "content_block_start", "content_block_delta", "content_block_stop",
                "content_block_start", "content_block_delta", "content_block_stop",
                "message_delta", "message_stop"
            ]
        );
        let delta: Value = serde_json::from_str(&all[11].data).unwrap();
        assert_eq!(delta["delta"]["stop_reason"], "tool_use");
        assert_eq!(delta["usage"]["output_tokens"], 7);
        let start: Value = serde_json::from_str(&all[8].data).unwrap();
        assert_eq!(start["index"], 2);
        assert_eq!(start["content_block"]["type"], "tool_use");
        assert!(all[3].to_wire().starts_with("event: content_block_delta\ndata: {"));
    }

    #[test]
    fn non_stream_message() {
        let mut a = Aggregate::default();
        a.push(&StreamEvent::TextDelta { text: "yo".into() });
        a.push(&StreamEvent::ToolCallEnd { id: "z".into(), name: "n".into(), arguments: json!({"a":1}) });
        a.push(&StreamEvent::Done { stop_reason: StopReason::ToolUse });
        let m = message_json("msg_1", "p/m", &a);
        assert_eq!(m["stop_reason"], "tool_use");
        assert_eq!(m["content"][1]["input"], json!({"a":1}));
        assert_eq!(m["content"][0]["text"], "yo");
    }
}
