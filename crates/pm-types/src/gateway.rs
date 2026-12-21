//! Local gateway (OpenAI-compatible API server), messaging channels and
//! automations (OpenClaw-style) and MCP config.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::permission::AutoApprove;
use crate::router::RouteTarget;

// ---------------------------------------------------------------- MCP ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum McpTransport {
    Stdio { command: String, #[serde(default)] args: Vec<String>, #[serde(default)] env: BTreeMap<String, String> },
    StreamableHttp { url: String, #[serde(default)] headers: BTreeMap<String, String> },
    Sse { url: String, #[serde(default)] headers: BTreeMap<String, String> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    /// Unique short name; tools are exposed as `mcp__<name>__<tool>`.
    pub name: String,
    pub transport: McpTransport,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Tools auto-approved without prompting.
    #[serde(default)]
    pub auto_approve: Vec<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Marketplace id it was installed from.
    #[serde(default)]
    pub catalog_id: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum McpServerState {
    Stopped,
    Starting,
    Running,
    Error,
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatus {
    pub config: McpServerConfig,
    pub state: McpServerState,
    #[serde(default)]
    pub tools: Vec<McpToolInfo>,
    #[serde(default)]
    pub resources: u32,
    #[serde(default)]
    pub prompts: u32,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub stderr_tail: Vec<String>,
    /// Auto-approved tools whose description/schema changed since approval; they ask again until re-approved.
    #[serde(default)]
    pub changed_tools: Vec<String>,
}

/// Marketplace entry (`catalog/mcp.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpCatalogEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    /// "browser", "search", "files", "dev", "data", "memory", "computer-use", ...
    pub category: String,
    /// Paid product this replaces for free, if any (e.g. "OpenAI Skydive").
    #[serde(default)]
    pub replaces: Option<String>,
    pub free: bool,
    #[serde(default)]
    pub requires_key: Option<String>,
    pub transport: McpTransport,
    /// Placeholder args/env the user must fill, e.g. {"ROOT_DIR": "Folder to expose"}.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    /// Runtime prerequisites: "node", "uv", "docker", "python".
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

// ------------------------------------------------------------ gateway ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GatewayConfig {
    pub enabled: bool,
    /// 127.0.0.1 by default.
    pub host: String,
    pub port: u16,
    /// Bearer tokens accepted by the local API (empty = loopback only, no auth).
    #[serde(default)]
    pub api_keys: Vec<String>,
    /// Also serve Polymind as an MCP server at /mcp (streamable HTTP).
    #[serde(default)]
    pub mcp_server: bool,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self { enabled: false, host: "127.0.0.1".into(), port: 4141, api_keys: vec![], mcp_server: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GatewayStatus {
    pub running: bool,
    pub url: Option<String>,
    pub requests_served: u64,
    #[serde(default)]
    pub error: Option<String>,
}

// ----------------------------------------------------------- channels ----

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Telegram,
    Discord,
    Slack,
    Webhook,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelConfig {
    pub id: String,
    pub kind: ChannelKind,
    pub name: String,
    pub enabled: bool,
    /// Agent profile (or model target) that answers on this channel.
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    #[serde(default)]
    pub target: Option<RouteTarget>,
    /// Allowed sender ids (empty = pairing required).
    #[serde(default)]
    pub allow_from: Vec<String>,
    /// In groups, only answer when mentioned.
    #[serde(default = "yes")]
    pub require_mention: bool,
    /// Non-secret settings (secrets live in SecretStore under "channel:<id>").
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelStatus {
    pub config: ChannelConfig,
    pub connected: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub messages_handled: u64,
    /// Unix ms of the last message this channel answered since the app started (`None` = none yet).
    #[serde(default)]
    pub last_activity_at: Option<i64>,
    /// Pending pairing codes (sender, code).
    #[serde(default)]
    pub pending_pairings: Vec<(String, String)>,
}

// -------------------------------------------------------- automations ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Schedule {
    /// Standard 5-field cron, local time.
    Cron { expr: String },
    Every { minutes: u32 },
    /// One-shot.
    At { at_ms: i64 },
    /// Triggered by POST /hooks/<id> on the gateway.
    Webhook,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Delivery {
    /// Append to a Polymind session (created if missing).
    Session { #[serde(default)] session_id: Option<String> },
    Channel { channel_id: String, #[serde(default)] to: Option<String> },
    Webhook { url: String },
    Notification,
    /// Keep the result in the run history only.
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub schedule: Schedule,
    pub prompt: String,
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    #[serde(default)]
    pub target: Option<RouteTarget>,
    /// Project folder the run works in.
    #[serde(default)]
    pub cwd: Option<String>,
    pub delivery: Delivery,
    /// e.g. "09:00-18:00"
    #[serde(default)]
    pub active_hours: Option<String>,
    /// Don't deliver if the agent replies exactly NO_REPLY.
    #[serde(default = "yes")]
    pub allow_silent: bool,
    #[serde(default)]
    pub last_run_at: Option<i64>,
    #[serde(default)]
    pub next_run_at: Option<i64>,
    #[serde(default)]
    pub last_result: Option<String>,
    /// Permission profile of this automation's headless runs. `None` = restricted default (read inside the
    /// project only: no network, no edits, no commands, no MCP). The automation opts in to more by setting it;
    /// `yolo` is always ignored for headless runs and `Dangerous` is always refused.
    #[serde(default)]
    pub permissions: Option<AutoApprove>,
    /// Webhook automations: the per-hook secret. Only ever present in the value returned by `save_automation`
    /// when a secret was just generated (shown once, never persisted in the automation record; the gateway keeps
    /// it in the secret store). Send `"rotate"` to issue a new one. Callers present it as the
    /// `X-Polymind-Hook-Secret` header (or `?secret=`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_secret: Option<String>,
}

/// One finished execution of an automation (the run history shown on the Automations page).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub automation_name: String,
    pub started_at: i64,
    pub finished_at: i64,
    pub duration_ms: u64,
    /// "ok" | "error"
    pub status: String,
    /// "schedule" | "manual" | "webhook"
    pub trigger: String,
    #[serde(default)]
    pub error: Option<String>,
    /// First part of the agent's final answer.
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tokens: u64,
    /// The answer was sent to its delivery target (false for NO_REPLY or a delivery failure).
    #[serde(default)]
    pub delivered: bool,
    #[serde(default)]
    pub delivery_error: Option<String>,
}
