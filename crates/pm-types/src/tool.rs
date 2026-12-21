use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::event::EventSink;
use crate::permission::{PermissionGate, RiskLevel};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema of the input object.
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
    /// Structured extras for the UI (diff, file path, exit code, image...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
}

impl ToolOutput {
    pub fn ok(c: impl Into<String>) -> Self {
        Self { content: c.into(), is_error: false, metadata: None }
    }
    pub fn err(c: impl Into<String>) -> Self {
        Self { content: c.into(), is_error: true, metadata: None }
    }
    pub fn with_meta(mut self, m: serde_json::Value) -> Self {
        self.metadata = Some(m);
        self
    }
}

/// Everything a tool needs at call time.
#[derive(Clone)]
pub struct ToolContext {
    pub session_id: String,
    pub run_id: String,
    pub call_id: String,
    /// Working directory / project root the tool is scoped to.
    pub cwd: PathBuf,
    pub cancel: CancellationToken,
    pub events: EventSink,
    pub permission: Arc<dyn PermissionGate>,
    /// Plan mode: tools with risk > ReadOnly must refuse.
    pub read_only: bool,
}

#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    /// Scope of an "allow always" grant. A remembered approval is keyed on (tool, risk, scope) so that it is
    /// never broader than what the user saw: bash = normalised command prefix, file tools = path, web = host.
    /// Default: empty (tool + risk level only).
    fn grant_scope(&self, input: &serde_json::Value, cwd: &std::path::Path) -> String {
        let _ = (input, cwd);
        String::new()
    }
    /// Risk of this particular invocation (e.g. `bash ls` vs `bash rm -rf`).
    /// `cwd` is the session working directory (paths are judged against it).
    fn risk(&self, input: &serde_json::Value, cwd: &std::path::Path) -> RiskLevel;
    /// One-line human summary for permission prompts / tool cards.
    fn summarize(&self, input: &serde_json::Value) -> String {
        let _ = input;
        self.spec().name
    }
    /// Optional unified-diff preview shown in the approval prompt (edits).
    async fn preview(&self, input: &serde_json::Value, cwd: &std::path::Path) -> Option<String> {
        let _ = (input, cwd);
        None
    }
    /// Execute. Permission has ALREADY been granted by the engine.
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput;
}

/// A set of tools. `pm-tools` provides built-ins, `pm-mcp` provides MCP tools
/// (named `mcp__<server>__<tool>`), `pm-engine` adds orchestration tools.
pub trait ToolRegistry: Send + Sync {
    fn list(&self) -> Vec<Arc<dyn Tool>>;
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.list().into_iter().find(|t| t.spec().name == name)
    }
    fn specs(&self) -> Vec<ToolSpec> {
        self.list().iter().map(|t| t.spec()).collect()
    }
}

/// Simple Vec-backed registry.
#[derive(Default, Clone)]
pub struct StaticTools(pub Vec<Arc<dyn Tool>>);

impl ToolRegistry for StaticTools {
    fn list(&self) -> Vec<Arc<dyn Tool>> {
        self.0.clone()
    }
}

/// Combines several registries (later ones do not override earlier names).
#[derive(Default, Clone)]
pub struct CompositeTools(pub Vec<Arc<dyn ToolRegistry>>);

impl ToolRegistry for CompositeTools {
    fn list(&self) -> Vec<Arc<dyn Tool>> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for r in &self.0 {
            for t in r.list() {
                if seen.insert(t.spec().name) {
                    out.push(t);
                }
            }
        }
        out
    }
}
