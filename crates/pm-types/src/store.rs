//! Persistence contract. Implemented by `pm-store` (SQLite).

use serde::{Deserialize, Serialize};

use crate::error::PmResult;
use crate::message::Message;
use crate::session::{AgentProfile, Checkpoint, Project, SessionMeta, UsageRecord};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageQuery {
    #[serde(default)]
    pub since: Option<i64>,
    #[serde(default)]
    pub until: Option<i64>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucket {
    /// Day start (unix ms) or model ref, depending on grouping.
    pub key: String,
    pub requests: u64,
    pub errors: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total: UsageBucket,
    pub by_day: Vec<UsageBucket>,
    pub by_model: Vec<UsageBucket>,
    pub by_provider: Vec<UsageBucket>,
    /// USD saved by using free models, priced at a reference paid model.
    #[serde(default)]
    pub estimated_savings_usd: f64,
}

/// A standing grant: one remembered "always allow" decision of a session. `grant_key` is `tool|Risk|scope` (see
/// `Tool::grant_scope`); `approval_id` is the approval that created it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionGrant {
    pub session_id: String,
    pub grant_key: String,
    pub tool: String,
    #[serde(default)]
    pub approval_id: Option<String>,
    pub created_at: i64,
}

#[async_trait::async_trait]
pub trait Store: Send + Sync {
    // projects
    async fn list_projects(&self) -> PmResult<Vec<Project>>;
    async fn upsert_project(&self, p: &Project) -> PmResult<()>;
    async fn delete_project(&self, id: &str) -> PmResult<()>;

    // sessions
    async fn list_sessions(&self, project_id: Option<&str>, include_archived: bool) -> PmResult<Vec<SessionMeta>>;
    async fn get_session(&self, id: &str) -> PmResult<Option<SessionMeta>>;
    async fn upsert_session(&self, s: &SessionMeta) -> PmResult<()>;
    /// Deletes the session, its messages and its child sessions.
    async fn delete_session(&self, id: &str) -> PmResult<()>;
    async fn child_sessions(&self, parent_id: &str) -> PmResult<Vec<SessionMeta>>;

    // messages
    async fn list_messages(&self, session_id: &str) -> PmResult<Vec<Message>>;
    async fn append_message(&self, session_id: &str, m: &Message) -> PmResult<()>;
    async fn update_message(&self, session_id: &str, m: &Message) -> PmResult<()>;
    /// Delete every message created after `message_id` (checkpoint restore / edit & resend).
    async fn truncate_after(&self, session_id: &str, message_id: &str) -> PmResult<()>;
    async fn search_messages(&self, query: &str, limit: usize) -> PmResult<Vec<(SessionMeta, Message)>>;

    // agents
    async fn list_agents(&self) -> PmResult<Vec<AgentProfile>>;
    async fn upsert_agent(&self, a: &AgentProfile) -> PmResult<()>;
    async fn delete_agent(&self, id: &str) -> PmResult<()>;

    // checkpoints
    async fn list_checkpoints(&self, session_id: &str) -> PmResult<Vec<Checkpoint>>;
    async fn add_checkpoint(&self, c: &Checkpoint) -> PmResult<()>;

    // usage
    async fn record_usage(&self, u: &UsageRecord) -> PmResult<()>;
    async fn usage_summary(&self, q: &UsageQuery) -> PmResult<UsageSummary>;
    async fn recent_usage(&self, limit: usize) -> PmResult<Vec<UsageRecord>>;

    // generic JSON key-value (settings, presets, mcp config, automations, channels...)
    async fn kv_get(&self, key: &str) -> PmResult<Option<serde_json::Value>>;
    async fn kv_set(&self, key: &str, value: &serde_json::Value) -> PmResult<()>;
    async fn kv_delete(&self, key: &str) -> PmResult<()>;
    async fn kv_list(&self, prefix: &str) -> PmResult<Vec<(String, serde_json::Value)>>;

    // standing grants ("always allow" per session). The defaults keep nothing: a store without them leaves the
    // grants in the engine's memory only (they end with the process).
    async fn list_session_grants(&self) -> PmResult<Vec<SessionGrant>> {
        Ok(Vec::new())
    }
    /// Insert or replace the grant `(session_id, grant_key)`.
    async fn put_session_grant(&self, g: &SessionGrant) -> PmResult<()> {
        let _ = g;
        Ok(())
    }
    /// Remove one grant. Returns whether it was stored.
    async fn delete_session_grant(&self, session_id: &str, grant_key: &str) -> PmResult<bool> {
        let _ = (session_id, grant_key);
        Ok(false)
    }
}
