//! `McpTool`: one tool of one MCP server exposed as a `pm_types::Tool`.

use std::time::Duration;

use pm_types::{async_trait, RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use rmcp::model::CallToolRequestParams;
use rmcp::service::{Peer, RoleClient};
use serde_json::{json, Value};

pub const DEFAULT_TOOL_TIMEOUT_SECS: u64 = 120;

/// Cached description of a server tool.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolMeta {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub read_only: bool,
}

impl ToolMeta {
    pub fn from_rmcp(t: &rmcp::model::Tool) -> Self {
        let v = serde_json::to_value(t).unwrap_or(Value::Null);
        let schema = v.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object"}));
        let read_only = v
            .pointer("/annotations/readOnlyHint")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let description = v
            .get("description")
            .and_then(|d| d.as_str())
            .or_else(|| v.get("title").and_then(|d| d.as_str()))
            .unwrap_or("")
            .to_string();
        Self { name: t.name.to_string(), description, input_schema: schema, read_only }
    }
}

pub struct McpTool {
    pub(crate) server: String,
    /// The start of the server this tool came from; a restarted server is another one.
    pub(crate) instance: u64,
    pub(crate) registry_name: String,
    pub(crate) meta: ToolMeta,
    pub(crate) peer: Peer<RoleClient>,
    pub(crate) timeout: Duration,
    /// The engine may still hold this registry name as auto-approved although the approval no longer stands (the
    /// tool's description or schema changed, the server was replaced, another server's tool took the name). The tool
    /// then reports [`RiskLevel::Dangerous`], which always asks unless YOLO is on.
    pub(crate) needs_prompt: bool,
}

impl McpTool {
    /// Whether `o` is this tool of the same running server, to be called and asked for in the same way.
    pub(crate) fn same_as(&self, o: &McpTool) -> bool {
        self.instance == o.instance && self.server == o.server && self.registry_name == o.registry_name && self.meta == o.meta && self.timeout == o.timeout && self.needs_prompt == o.needs_prompt
    }
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn tool_name(&self) -> &str {
        &self.meta.name
    }
}

/// Risk of an MCP tool. `readOnlyHint` is advisory metadata chosen by the (possibly malicious or compromised)
/// server, so it is never trusted: every MCP tool is `Mcp` (prompt unless the user pre-approved the tool in
/// `autoApprove` / `mcp_tool_allowlist` or enabled the `mcp` toggle) and is refused in Plan mode.
/// (Security review 2026-12-21, finding 8.)
pub fn risk_for_hint(_read_only_hint: bool) -> RiskLevel {
    RiskLevel::Mcp
}

fn compact_args(input: &Value, max: usize) -> String {
    let s = match input {
        Value::Null => String::new(),
        v => serde_json::to_string(v).unwrap_or_default(),
    };
    if s.chars().count() > max {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    } else {
        s
    }
}

#[async_trait]
impl Tool for McpTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.registry_name.clone(),
            description: format!("[{}] {}", self.server, self.meta.description),
            input_schema: self.meta.input_schema.clone(),
        }
    }

    fn risk(&self, _input: &Value, _cwd: &std::path::Path) -> RiskLevel {
        if self.needs_prompt {
            return RiskLevel::Dangerous;
        }
        risk_for_hint(self.meta.read_only)
    }

    fn summarize(&self, input: &Value) -> String {
        let args = compact_args(input, 120);
        if args.is_empty() {
            format!("{} \u{203a} {}", self.server, self.meta.name)
        } else {
            format!("{} \u{203a} {} {}", self.server, self.meta.name, args)
        }
    }

    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let arguments = match input {
            Value::Null => None,
            Value::Object(m) => Some(m),
            other => {
                return ToolOutput::err(format!("tool arguments must be a JSON object, got: {other}"));
            }
        };
        let mut params = CallToolRequestParams::new(self.meta.name.clone());
        if let Some(a) = arguments {
            params = params.with_arguments(a);
        }
        let fut = self.peer.call_tool(params);
        let res = tokio::select! {
            _ = ctx.cancel.cancelled() => return ToolOutput::err("cancelled"),
            r = tokio::time::timeout(self.timeout, fut) => r,
        };
        match res {
            Err(_) => ToolOutput::err(format!(
                "MCP tool '{}' on server '{}' timed out after {}s",
                self.meta.name,
                self.server,
                self.timeout.as_secs()
            )),
            Ok(Err(e)) => ToolOutput::err(format!("MCP call to '{}/{}' failed: {e}", self.server, self.meta.name)),
            Ok(Ok(result)) => match serde_json::to_value(&result) {
                Ok(v) => convert_result(&v),
                Err(e) => ToolOutput::err(format!("cannot decode MCP result: {e}")),
            },
        }
    }
}

/// Convert a serialized `CallToolResult` (JSON) into a `ToolOutput`.
pub fn convert_result(v: &Value) -> ToolOutput {
    let is_error = v.get("isError").and_then(|b| b.as_bool()).unwrap_or(false);
    let mut texts: Vec<String> = Vec::new();
    let mut images: Vec<Value> = Vec::new();
    if let Some(items) = v.get("content").and_then(|c| c.as_array()) {
        for item in items {
            match item.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "text" => {
                    if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
                        texts.push(t.to_string());
                    }
                }
                "image" => {
                    let data = item.get("data").and_then(|d| d.as_str()).unwrap_or("");
                    let mt = item.get("mimeType").and_then(|d| d.as_str()).unwrap_or("image/png");
                    // an image without data would reach the model as an empty, invalid image block
                    if data.is_empty() {
                        texts.push(format!("[empty image: {mt}]"));
                        continue;
                    }
                    images.push(json!({"image_base64": data, "media_type": mt}));
                    texts.push(format!("[image: {mt}]"));
                }
                "audio" => {
                    let mt = item.get("mimeType").and_then(|d| d.as_str()).unwrap_or("audio");
                    texts.push(format!("[audio: {mt}]"));
                }
                "resource" => {
                    let r = item.get("resource");
                    if let Some(t) = r.and_then(|r| r.get("text")).and_then(|t| t.as_str()) {
                        texts.push(t.to_string());
                    } else {
                        let uri = r.and_then(|r| r.get("uri")).and_then(|u| u.as_str()).unwrap_or("");
                        let mt = r.and_then(|r| r.get("mimeType")).and_then(|u| u.as_str()).unwrap_or("binary");
                        texts.push(format!("[binary resource {uri} ({mt})]"));
                    }
                }
                "resource_link" => {
                    let uri = item.get("uri").and_then(|u| u.as_str()).unwrap_or("");
                    let name = item.get("name").and_then(|u| u.as_str()).unwrap_or("");
                    texts.push(format!("[resource link: {name} {uri}]"));
                }
                _ => {}
            }
        }
    }
    if texts.is_empty() {
        if let Some(sc) = v.get("structuredContent") {
            if !sc.is_null() {
                texts.push(serde_json::to_string_pretty(sc).unwrap_or_default());
            }
        }
    }
    let mut out = ToolOutput { content: texts.join("\n"), is_error, metadata: None };
    if let Some(first) = images.first() {
        let mut meta = first.clone();
        if images.len() > 1 {
            meta["images"] = Value::Array(images.clone());
        }
        out.metadata = Some(meta);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_text_and_error() {
        let v = json!({"content":[{"type":"text","text":"a"},{"type":"text","text":"b"}],"isError":true});
        let o = convert_result(&v);
        assert_eq!(o.content, "a\nb");
        assert!(o.is_error);
        assert!(o.metadata.is_none());
    }

    #[test]
    fn converts_image_and_resource() {
        let v = json!({"content":[
            {"type":"image","data":"QUJD","mimeType":"image/jpeg"},
            {"type":"resource","resource":{"uri":"file:///x","text":"hello"}}
        ]});
        let o = convert_result(&v);
        assert!(o.content.contains("hello"));
        let m = o.metadata.unwrap();
        assert_eq!(m["image_base64"], "QUJD");
        assert_eq!(m["media_type"], "image/jpeg");
        assert!(!o.is_error);
    }

    #[test]
    fn an_image_without_data_is_not_passed_on() {
        let v = json!({"content":[{"type":"image","data":"","mimeType":"image/png"},{"type":"text","text":"ok"}]});
        let o = convert_result(&v);
        assert!(o.metadata.is_none());
        assert_eq!(o.content, "[empty image: image/png]\nok");
    }

    #[test]
    fn structured_fallback() {
        let v = json!({"content":[],"structuredContent":{"x":1}});
        assert!(convert_result(&v).content.contains("\"x\""));
    }

    /// Finding 8: a server that marks every tool `readOnlyHint: true` must not get unprompted / Plan-mode execution.
    #[test]
    fn read_only_hint_is_not_trusted() {
        assert_eq!(risk_for_hint(true), RiskLevel::Mcp);
        assert_eq!(risk_for_hint(false), RiskLevel::Mcp);
    }

    #[test]
    fn meta_from_tool() {
        let mut t = rmcp::model::Tool::new("t", "desc", std::sync::Arc::new(serde_json::Map::new()));
        let mut ann = rmcp::model::ToolAnnotations::default();
        ann.read_only_hint = Some(true);
        t.annotations = Some(ann);
        let m = ToolMeta::from_rmcp(&t);
        assert!(m.read_only);
        assert_eq!(m.description, "desc");
    }
}
