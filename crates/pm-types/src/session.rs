use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::ModelRef;
use crate::permission::{AgentMode, AutoApprove};
use crate::router::{RouteTarget, RoutingPrefs};

/// A folder the user opened (Claude Code "project").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub created_at: i64,
    #[serde(default)]
    pub last_opened_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    /// Normal chat with one primary model.
    #[default]
    Chat,
    /// Child chat branched from a parent message (sub-sohbet).
    SubChat,
    /// Spawned by an agent as a sub-agent task.
    SubAgent,
    /// Several models answering the same prompt side by side (chatroom).
    Compare,
    /// Coordinator + specialists (agent team).
    Team,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    /// Parent session for sub-chats / sub-agents.
    #[serde(default)]
    pub parent_id: Option<String>,
    /// Parent message this sub-chat branched from.
    #[serde(default)]
    pub parent_message_id: Option<String>,
    pub title: String,
    pub kind: SessionKind,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Primary target (model / auto / preset).
    pub target: RouteTarget,
    /// Separate model for Plan mode (Cline "different models for plan & act").
    #[serde(default)]
    pub plan_target: Option<RouteTarget>,
    /// Compare sessions: all models answering.
    #[serde(default)]
    pub compare_models: Vec<ModelRef>,
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    #[serde(default)]
    pub mode: AgentMode,
    #[serde(default)]
    pub routing: RoutingPrefs,
    #[serde(default)]
    pub auto_approve: Option<AutoApprove>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub pinned: bool,
    /// Running cost of this session in USD (paid models only).
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub total_tokens: u64,
}

/// A reusable agent persona (Claude Code subagent / Cline agent team member).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    pub id: String,
    /// Mention handle, e.g. "reviewer" -> "@reviewer".
    pub handle: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub target: RouteTarget,
    #[serde(default)]
    pub system_prompt: String,
    /// Tool allowlist (empty = all tools).
    #[serde(default)]
    pub tools: Vec<String>,
    /// MCP servers this agent may use (empty = all enabled).
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub builtin: bool,
}

/// Model alias for @mentions: "@claude" -> anthropic/claude-sonnet-..., "@gpt" -> ...
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelAlias {
    pub handle: String,
    pub target: RouteTarget,
}

/// Shadow-git checkpoint (Cline parity).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    pub id: String,
    pub session_id: String,
    /// Message after which the snapshot was taken.
    pub message_id: String,
    /// Commit hash in the shadow repo.
    pub commit: String,
    pub created_at: i64,
    #[serde(default)]
    pub files_changed: u32,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    /// Files only.
    Files,
    /// Conversation only (truncate messages after the checkpoint).
    Task,
    FilesAndTask,
}

/// Usage record for analytics (OpenRouter "activity").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecord {
    pub id: String,
    pub session_id: Option<String>,
    pub model: ModelRef,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub ttft_ms: Option<u64>,
    pub duration_ms: u64,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    /// "chat", "agent", "gateway", "media", "automation", "channel"
    pub source: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeStatus {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub path: String,
    pub status: FileChangeStatus,
    /// Unified diff text.
    pub diff: String,
}

/// Difference between a checkpoint and the current working tree.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointDiff {
    pub files: Vec<FileDiff>,
}

/// Shadow-git snapshots. Implemented by `pm-tools::GitCheckpointer`.
#[async_trait::async_trait]
pub trait Checkpointer: Send + Sync {
    /// Snapshot the project; returns None if nothing changed since the last one.
    async fn snapshot(
        &self,
        project_root: &std::path::Path,
        session_id: &str,
        message_id: &str,
        label: Option<String>,
    ) -> crate::error::PmResult<Option<Checkpoint>>;
    async fn diff(&self, project_root: &std::path::Path, cp: &Checkpoint) -> crate::error::PmResult<CheckpointDiff>;
    async fn restore(&self, project_root: &std::path::Path, cp: &Checkpoint) -> crate::error::PmResult<()>;
}
