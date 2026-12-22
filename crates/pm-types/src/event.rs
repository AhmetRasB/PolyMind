use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::message::Message;
use crate::model::ModelRef;
use crate::permission::{AgentMode, PermissionRequest};
use crate::provider::{StopReason, Usage};
use crate::session::{Checkpoint, SessionMeta};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warn,
    Error,
}

/// Everything the UI needs to render live activity. Emitted on the Tauri
/// event channel `"agent-event"`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[allow(clippy::large_enum_variant)] // wire type shared with the UI; boxing a variant changes every constructor and match
pub enum AgentEvent {
    RunStarted {
        run_id: String,
        session_id: String,
        model: Option<ModelRef>,
        #[serde(default)]
        parent_run_id: Option<String>,
        #[serde(default)]
        agent: Option<String>,
        mode: AgentMode,
    },
    /// Streaming text of the assistant message `message_id`.
    TextDelta { run_id: String, session_id: String, message_id: String, text: String },
    ThinkingDelta { run_id: String, session_id: String, message_id: String, text: String },
    ToolCallStarted {
        run_id: String,
        session_id: String,
        message_id: String,
        call_id: String,
        name: String,
        input: serde_json::Value,
        summary: String,
    },
    /// Live output of long tools (bash stdout lines...).
    ToolCallProgress { run_id: String, session_id: String, call_id: String, text: String },
    ToolCallFinished {
        run_id: String,
        session_id: String,
        call_id: String,
        output: String,
        is_error: bool,
        #[serde(default)]
        metadata: Option<serde_json::Value>,
    },
    PermissionRequested { request: PermissionRequest },
    PermissionResolved { request_id: String, allowed: bool },
    /// A message was persisted (user, assistant final, tool results).
    MessageCompleted { session_id: String, message: Message },
    UsageUpdated { run_id: String, session_id: String, model: ModelRef, usage: Usage, #[serde(default)] cost_usd: Option<f64> },
    /// Router switched model/provider mid-request.
    ModelFallback { run_id: String, session_id: String, from: ModelRef, to: ModelRef, reason: String },
    /// A sub-agent / sub-chat was spawned (child session).
    SubAgentSpawned {
        parent_run_id: String,
        parent_session_id: String,
        child_session_id: String,
        child_run_id: String,
        agent: String,
        model: Option<ModelRef>,
        task: String,
    },
    CheckpointCreated { session_id: String, checkpoint: Checkpoint },
    ModeChanged { session_id: String, mode: AgentMode },
    RunFinished {
        run_id: String,
        session_id: String,
        stop_reason: StopReason,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        usage: Option<Usage>,
    },
    SessionUpdated { session: SessionMeta },
    /// MCP server state changes, catalog refresh, media job progress, etc.
    Status { topic: String, payload: serde_json::Value },
    Notice { level: NoticeLevel, message: String },
}

/// Cheap clonable callback that delivers events (to Tauri, a channel, logs).
#[derive(Clone)]
pub struct EventSink(pub Arc<dyn Fn(AgentEvent) + Send + Sync>);

impl EventSink {
    pub fn new(f: impl Fn(AgentEvent) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
    pub fn noop() -> Self {
        Self(Arc::new(|_| {}))
    }
    pub fn emit(&self, e: AgentEvent) {
        (self.0)(e)
    }
}

impl std::fmt::Debug for EventSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventSink")
    }
}
