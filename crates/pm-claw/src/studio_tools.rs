//! Tools of the knowledge library with Polymind's per-session "use library in chat" switch.
//!
//! `search_knowledge` only answers in sessions where the user turned the library on (Studio > Library, flag stored under
//! [`KV_LIBRARY_SESSION`](crate::methods)); `remember` / `forget` / `recall` (memory) are always available.

use std::path::Path;
use std::sync::Arc;

use pm_knowledge::{knowledge_tools, KnowledgeScope, KnowledgeStore};
use pm_types::{RiskLevel, Store, Tool, ToolContext, ToolOutput, ToolRegistry, ToolSpec};
use serde_json::Value;

/// `remember`, `forget`, `recall` and a session-gated `search_knowledge`.
pub fn library_tools(knowledge: Arc<KnowledgeStore>, store: Arc<dyn Store>) -> Arc<dyn ToolRegistry> {
    let tools: Vec<Arc<dyn Tool>> = knowledge_tools(knowledge, KnowledgeScope::default())
        .into_iter()
        .map(|t| if t.spec().name == "search_knowledge" { Arc::new(SessionGated { inner: t, store: store.clone() }) as Arc<dyn Tool> } else { t })
        .collect();
    Arc::new(pm_types::StaticTools(tools))
}

struct SessionGated {
    inner: Arc<dyn Tool>,
    store: Arc<dyn Store>,
}

#[async_trait::async_trait]
impl Tool for SessionGated {
    fn spec(&self) -> ToolSpec {
        self.inner.spec()
    }
    fn risk(&self, input: &Value, cwd: &Path) -> RiskLevel {
        self.inner.risk(input, cwd)
    }
    fn summarize(&self, input: &Value) -> String {
        self.inner.summarize(input)
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let key = format!("{}{}", crate::methods::KV_LIBRARY_SESSION, ctx.session_id);
        if !matches!(self.store.kv_get(&key).await, Ok(Some(Value::Bool(true)))) {
            return ToolOutput::err("The knowledge library is turned off for this chat. Ask the user to switch on \"Use library in chat\" (Studio > Library).");
        }
        self.inner.call(input, ctx).await
    }
}

/// The document tools (`create_document`, `create_pdf`, ...) writing into `dir` (absolute: shown in Studio > Documents).
pub fn document_tools(dir: impl Into<std::path::PathBuf>) -> Arc<dyn ToolRegistry> {
    Arc::new(pm_artifacts::artifact_tools(dir))
}
