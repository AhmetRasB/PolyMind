//! Cline-style approval model: per-category auto-approve toggles, YOLO,
//! Plan (read-only) mode, and per-call permission requests.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    /// Reads inside the project.
    ReadOnly,
    /// Reads outside the project.
    ReadExternal,
    /// Edits inside the project.
    Write,
    /// Edits outside the project.
    WriteExternal,
    /// Shell command judged safe (ls, git status, cargo check, npm test...).
    ExecuteSafe,
    /// Any other shell command.
    Execute,
    Browser,
    Network,
    Mcp,
    /// rm -rf, force push, credential access... always asks unless YOLO.
    Dangerous,
}

/// Auto-approve toggles (Cline parity + extras). Missing fields take the conservative `Default` values, so a
/// partial profile (older settings, an automation's `permissions`) loads instead of failing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoApprove {
    pub read_project: bool,
    pub read_all: bool,
    pub edit_project: bool,
    pub edit_all: bool,
    pub execute_safe: bool,
    pub execute_all: bool,
    pub browser: bool,
    pub network: bool,
    pub mcp: bool,
    /// MCP tools always allowed (`mcp__server__tool`).
    #[serde(default)]
    pub mcp_tool_allowlist: Vec<String>,
    /// Desktop notification when approval is needed.
    pub notify: bool,
    /// Approve everything, including Dangerous and Plan->Act switch.
    pub yolo: bool,
}

impl Default for AutoApprove {
    fn default() -> Self {
        Self {
            read_project: true,
            read_all: false,
            edit_project: false,
            edit_all: false,
            execute_safe: false,
            execute_all: false,
            browser: false,
            network: false,
            mcp: false,
            mcp_tool_allowlist: vec![],
            notify: true,
            yolo: false,
        }
    }
}

impl AutoApprove {
    pub fn allows(&self, risk: RiskLevel) -> bool {
        if self.yolo {
            return true;
        }
        match risk {
            RiskLevel::ReadOnly => self.read_project,
            RiskLevel::ReadExternal => self.read_project && self.read_all,
            RiskLevel::Write => self.edit_project,
            RiskLevel::WriteExternal => self.edit_project && self.edit_all,
            RiskLevel::ExecuteSafe => self.execute_safe,
            RiskLevel::Execute => self.execute_safe && self.execute_all,
            RiskLevel::Browser => self.browser,
            RiskLevel::Network => self.network,
            RiskLevel::Mcp => self.mcp,
            RiskLevel::Dangerous => false,
        }
    }
}

/// Plan = read-only exploration; Act = full capability.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    Plan,
    #[default]
    Act,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    pub id: String,
    pub session_id: String,
    pub run_id: String,
    pub tool: String,
    pub input: serde_json::Value,
    pub risk: RiskLevel,
    pub summary: String,
    /// Optional unified diff preview for edits (diff approval).
    #[serde(default)]
    pub diff: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum PermissionDecision {
    Allow,
    /// Allow and remember for this tool for the rest of the session.
    AllowSession,
    Deny { #[serde(default)] reason: Option<String> },
}

/// Engine asks this before each tool call that isn't auto-approved.
/// The desktop app implements it by emitting `AgentEvent::PermissionRequested`
/// and awaiting the user's answer.
#[async_trait::async_trait]
pub trait PermissionGate: Send + Sync {
    async fn request(&self, req: PermissionRequest) -> PermissionDecision;
}

/// Gate that allows everything (tests, YOLO, headless).
pub struct AllowAll;
#[async_trait::async_trait]
impl PermissionGate for AllowAll {
    async fn request(&self, _req: PermissionRequest) -> PermissionDecision {
        PermissionDecision::Allow
    }
}
