//! The seam between the gateway and remote access (`pm-remote`): the [`RemoteControl`] trait, its data types, the
//! [`NullRemote`] default and the [`RemoteEvents`] handle the implementation uses to tell the UI that something changed.
//!
//! Frozen contract: docs/REMOTE_CONTRACTS.md section 3. JSON is camelCase; every enum is lowercase snake_case.

use std::sync::{Arc, Weak};

use pm_remote_proto::{DeviceGrant, Scope};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::{now, RpcError};

/// Stable error codes of [`RemoteError`] (`details.code` of the RPC error).
pub mod codes {
    /// No remote-access service in this build / right now (also: the relay is unreachable).
    pub const UNAVAILABLE: &str = "REMOTE_UNAVAILABLE";
    pub const NOT_SIGNED_IN: &str = "REMOTE_NOT_SIGNED_IN";
    pub const TERMS_REQUIRED: &str = "REMOTE_TERMS_REQUIRED";
    pub const DEVICE_NOT_FOUND: &str = "REMOTE_DEVICE_NOT_FOUND";
    pub const PAIRING_NOT_FOUND: &str = "REMOTE_PAIRING_NOT_FOUND";
    pub const LIMIT_REACHED: &str = "REMOTE_LIMIT_REACHED";
    pub const BAD_REQUEST: &str = "REMOTE_BAD_REQUEST";
    /// The relay answered with an error; the relay's own code is in the message.
    pub const RELAY_ERROR: &str = "REMOTE_RELAY_ERROR";
    // Raised by the gateway itself:
    pub const METHOD_DENIED: &str = "REMOTE_METHOD_DENIED";
    pub const RATE_LIMITED: &str = "REMOTE_RATE_LIMITED";
    pub const NEEDS_DESKTOP_CONFIRM: &str = "REMOTE_NEEDS_DESKTOP_CONFIRM";
}

/// An error of a [`RemoteControl`] call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    /// One of [`codes`].
    pub code: String,
    /// English text for logs; the UI shows its own strings per code.
    pub message: String,
}

impl RemoteError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into() }
    }
    pub fn unavailable() -> Self {
        Self::new(codes::UNAVAILABLE, "remote access is not available")
    }
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RemoteError {}

impl From<RemoteError> for RpcError {
    fn from(e: RemoteError) -> Self {
        let base = if e.code == codes::UNAVAILABLE || e.code == codes::RELAY_ERROR { RpcError::unavailable(e.message.clone()) } else { RpcError::invalid(e.message.clone()) };
        let mut details = json!({ "code": e.code, "reason": e.code });
        // The relay's own code (`CODE_INVALID: ...`), so the UI can say something precise in the user's language.
        if let Some(relay) = relay_code(&e.message) {
            details["relayCode"] = json!(relay);
        }
        base.with_details(details)
    }
}

/// `CODE_INVALID` from `"CODE_INVALID: the code is not correct"`: the prefix when it looks like a stable relay code.
fn relay_code(message: &str) -> Option<&str> {
    let (head, _) = message.split_once(": ")?;
    let ok = head.len() >= 3 && head.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()) && head.starts_with(|c: char| c.is_ascii_uppercase());
    ok.then_some(head)
}

pub type RemoteResult<T> = Result<T, RemoteError>;

/// State of the outbound relay link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    /// Remote access is off or nobody is signed in.
    #[default]
    Off,
    Connecting,
    Connected,
    /// Could not connect; see `RemoteStatus::link_error`.
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccount {
    /// Verified e-mail or GitHub login, for display only.
    pub label: String,
    /// `github` or `email`.
    pub provider: String,
}

/// `polymind.remote.status`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    /// `false` = this build has no remote-access service ([`NullRemote`]); the UI shows "not available".
    pub available: bool,
    pub signed_in: bool,
    pub account: Option<RemoteAccount>,
    /// The user's "Remote access" switch (`settings.enabled`).
    pub enabled: bool,
    pub link: LinkState,
    /// Stable code of the last link failure (`REMOTE_*` or a relay code), `None` when fine.
    pub link_error: Option<String>,
    pub last_connected_ms: Option<i64>,
    pub relay_url: String,
    pub device_name: String,
    /// This computer's device id at the relay.
    pub desktop_device_id: Option<String>,
    /// The signed-in account has not accepted the current terms: show "review and accept".
    pub terms_required: bool,
    pub terms_version: Option<String>,
    pub phones_online: u32,
    pub phones_total: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInMethod {
    Github,
    Email,
}

/// `polymind.remote.signIn.start` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInStart {
    pub method: SignInMethod,
    /// For `email`.
    #[serde(default)]
    pub email: Option<String>,
    /// The user ticked "I accept the terms" in the dialog: the implementation sends the current terms version.
    #[serde(default)]
    pub accept_terms: bool,
}

/// What the dialog shows after `signIn.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInPrompt {
    pub request_id: String,
    pub method: SignInMethod,
    /// GitHub: the code the user types at `verification_uri`.
    pub user_code: Option<String>,
    pub verification_uri: Option<String>,
    pub expires_in_secs: u64,
    /// Seconds between `signIn.poll` calls.
    pub interval_secs: u64,
    /// Email: "we sent a code to ..." (English, informational).
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInState {
    Pending,
    SlowDown,
    Approved,
    Denied,
    Expired,
    /// New account: the terms must be accepted first; start again with `acceptTerms: true`.
    TermsRequired,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInPoll {
    pub status: SignInState,
    pub interval_secs: Option<u64>,
    /// Stable code when `failed`.
    pub error: Option<String>,
}

/// One paired phone as the Access page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    pub scope: Scope,
    pub approve_dangerous: bool,
    pub created_ms: i64,
    pub last_seen_ms: Option<i64>,
    /// A live tunnel session exists right now.
    pub online: bool,
}

impl RemoteDevice {
    pub fn grant(&self) -> DeviceGrant {
        DeviceGrant::new(self.scope, self.approve_dangerous)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairMode {
    /// Offer with a QR link (psk, 256-bit).
    #[default]
    Qr,
    /// Offer with a 10-symbol short code (the desktop user must confirm the comparison number).
    ShortCode,
}

/// A live pairing offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingOffer {
    pub pair_id: String,
    /// The link the QR code encodes (`https://<app host>/p#...`). Secret: never log it.
    pub url: String,
    /// Only for `PairMode::ShortCode`.
    pub short_code: Option<String>,
    pub expires_at_ms: i64,
    pub ttl_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingState {
    /// Offer is live, nobody scanned it yet.
    Waiting,
    /// A phone opened the offer, handshake in progress.
    Connecting,
    /// The phone is waiting for the desktop user: show `candidate` and Approve / Deny.
    NeedsApproval,
    Approved,
    Denied,
    Expired,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingCandidate {
    /// Name the phone announced (untrusted text).
    pub name: String,
    /// Six digits, for short-code pairing: both screens must show the same number.
    pub comparison_number: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingStatus {
    pub pair_id: String,
    pub state: PairingState,
    pub expires_at_ms: i64,
    pub candidate: Option<PairingCandidate>,
    /// The new device once `approved`.
    pub device: Option<RemoteDevice>,
}

/// `settings.set` params: only the fields present change.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteSettingsPatch {
    pub enabled: Option<bool>,
    pub device_name: Option<String>,
    /// `https` required except for loopback (development).
    pub relay_url: Option<String>,
    /// Closing the window hides to the tray instead of quitting (needed for remote access to stay reachable).
    pub close_to_tray: Option<bool>,
    pub keep_awake: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSettings {
    pub enabled: bool,
    pub device_name: String,
    pub relay_url: String,
    pub close_to_tray: bool,
    pub keep_awake: bool,
}

/// A row of the "Remote activity" list. No message text, no arguments, no secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuditEntry {
    pub id: i64,
    pub ts_ms: i64,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    /// `connected`, `disconnected`, `method_denied`, `rate_limited`, `approval_resolved_remote`, `approval_dangerous_remote`,
    /// `approval_needs_confirm`,
    /// `approval_confirmed`, `approval_declined`, `approval_confirm_expired`,
    /// `approval_confirm_closed` (ended without an answer here), `scope_changed`, `paired`, `revoked`.
    pub event: String,
    pub method: Option<String>,
    pub approval_id: Option<String>,
}

/// What the gateway reports for the audit log ([`RemoteControl::record_audit`]); the implementation stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub event: &'static str,
    pub method: Option<String>,
    pub approval_id: Option<String>,
}

/// Remote access, implemented by `pm-remote` (real) or [`crate::FakeRemote`] (tests, `ui_dev --demo`).
///
/// Methods are called from RPC handlers of the local principal only (and from connection tasks for the two hooks with
/// default bodies). Implementations call [`RemoteEvents::changed`] when state changes without an RPC (a phone
/// connects, the link drops, a pairing offer is scanned); the RPC layer already emits it after each successful mutation.
#[async_trait::async_trait]
pub trait RemoteControl: Send + Sync {
    /// Called once by `UiServer::attach_remote`. Keep the handle to emit `polymind.remote.changed`.
    fn bind(&self, _events: RemoteEvents) {}

    async fn status(&self) -> RemoteStatus;

    // ---- account
    async fn sign_in_start(&self, req: SignInStart) -> RemoteResult<SignInPrompt>;
    /// Email sign-in: submit the code from the mail.
    async fn sign_in_verify(&self, request_id: &str, code: &str) -> RemoteResult<()>;
    async fn sign_in_poll(&self, request_id: &str) -> RemoteResult<SignInPoll>;
    async fn sign_in_cancel(&self, request_id: &str) -> RemoteResult<()>;
    /// Stops the link, drops the tokens, ends phone sessions. Paired phones stay paired.
    async fn sign_out(&self) -> RemoteResult<()>;
    /// Accept the relay's current terms for the signed-in account.
    async fn accept_terms(&self) -> RemoteResult<()>;
    async fn account_export(&self) -> RemoteResult<Value> {
        Err(RemoteError::unavailable())
    }
    /// Deletes the relay account and all local remote state.
    async fn account_delete(&self) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }

    // ---- settings
    async fn settings(&self) -> RemoteResult<RemoteSettings>;
    async fn update_settings(&self, patch: RemoteSettingsPatch) -> RemoteResult<RemoteSettings>;

    // ---- devices
    async fn list_devices(&self) -> RemoteResult<Vec<RemoteDevice>>;
    /// Revokes at the relay and locally and closes the device's live sessions at once.
    async fn revoke_device(&self, id: &str) -> RemoteResult<()>;
    async fn set_device_grant(&self, id: &str, grant: DeviceGrant) -> RemoteResult<RemoteDevice>;
    async fn rename_device(&self, id: &str, name: &str) -> RemoteResult<RemoteDevice>;

    // ---- pairing
    async fn pairing_start(&self, mode: PairMode) -> RemoteResult<PairingOffer>;
    async fn pairing_status(&self, pair_id: &str) -> RemoteResult<PairingStatus>;
    /// The desktop user approved the candidate: store the device with this grant (default `chat`, no dangerous).
    async fn pairing_approve(&self, pair_id: &str, grant: DeviceGrant, name: Option<String>) -> RemoteResult<RemoteDevice>;
    async fn pairing_deny(&self, pair_id: &str) -> RemoteResult<()>;
    async fn pairing_cancel(&self, pair_id: &str) -> RemoteResult<()>;

    // ---- audit
    /// Newest first; `before` = an entry id (exclusive) for paging.
    async fn audit_list(&self, limit: usize, before: Option<i64>) -> RemoteResult<Vec<RemoteAuditEntry>>;

    // ---- hooks called by the gateway (synchronous, must not block)
    /// Store one audit row.
    fn record_audit(&self, _rec: AuditRecord) {}
    /// A push hint for the phones (`kind` = `approval`; never any content). Called when an approval is requested.
    fn notify(&self, _kind: &str) {}
    /// The device's current grant. Consulted before every request of a live session, so `setScope` takes effect at
    /// once. `None` = no opinion (the grant the session started with applies); revoke closes the session itself and
    /// reports it through [`RemoteControl::device_revoked`].
    fn live_grant(&self, _device_id: &str) -> Option<DeviceGrant> {
        None
    }
    /// `true` = this phone was revoked (or removed with the account) on this computer. Consulted together with
    /// [`RemoteControl::live_grant`]: a session of a revoked phone must not run another request, even in the short
    /// window before the implementation closed it. The default (`false`) keeps the grant the session started with.
    fn device_revoked(&self, _device_id: &str) -> bool {
        false
    }
}

/// Handle to emit `polymind.remote.changed` (does not keep the server alive).
#[derive(Clone)]
pub struct RemoteEvents {
    ctx: Weak<UiCtx>,
}

impl RemoteEvents {
    pub(crate) fn new(ctx: &Arc<UiCtx>) -> Self {
        Self { ctx: Arc::downgrade(ctx) }
    }
    /// `what`: `status` | `devices` | `pairing` | `audit` | `settings`.
    pub fn changed(&self, what: &str) {
        self.changed_with(what, Value::Null);
    }
    /// Same, with extra fields merged into the payload (`pairId`, ...).
    pub fn changed_with(&self, what: &str, extra: Value) {
        if let Some(ctx) = self.ctx.upgrade() {
            emit_changed(&ctx, what, extra);
        }
    }
}

pub(crate) fn emit_changed(ctx: &UiCtx, what: &str, extra: Value) {
    let mut p = json!({ "what": what, "ts": now() });
    if let (Some(m), Some(e)) = (p.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            m.insert(k.clone(), v.clone());
        }
    }
    ctx.emit_event("polymind.remote.changed", p);
}

/// Default: no remote-access service in this build. Status says so; every mutation fails with `REMOTE_UNAVAILABLE`.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullRemote;

#[async_trait::async_trait]
impl RemoteControl for NullRemote {
    async fn status(&self) -> RemoteStatus {
        RemoteStatus::default()
    }
    async fn sign_in_start(&self, _req: SignInStart) -> RemoteResult<SignInPrompt> {
        Err(RemoteError::unavailable())
    }
    async fn sign_in_verify(&self, _request_id: &str, _code: &str) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }
    async fn sign_in_poll(&self, _request_id: &str) -> RemoteResult<SignInPoll> {
        Err(RemoteError::unavailable())
    }
    async fn sign_in_cancel(&self, _request_id: &str) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }
    async fn sign_out(&self) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }
    async fn accept_terms(&self) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }
    async fn settings(&self) -> RemoteResult<RemoteSettings> {
        Ok(RemoteSettings::default())
    }
    async fn update_settings(&self, _patch: RemoteSettingsPatch) -> RemoteResult<RemoteSettings> {
        Err(RemoteError::unavailable())
    }
    async fn list_devices(&self) -> RemoteResult<Vec<RemoteDevice>> {
        Ok(Vec::new())
    }
    async fn revoke_device(&self, _id: &str) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }
    async fn set_device_grant(&self, _id: &str, _grant: DeviceGrant) -> RemoteResult<RemoteDevice> {
        Err(RemoteError::unavailable())
    }
    async fn rename_device(&self, _id: &str, _name: &str) -> RemoteResult<RemoteDevice> {
        Err(RemoteError::unavailable())
    }
    async fn pairing_start(&self, _mode: PairMode) -> RemoteResult<PairingOffer> {
        Err(RemoteError::unavailable())
    }
    async fn pairing_status(&self, _pair_id: &str) -> RemoteResult<PairingStatus> {
        Err(RemoteError::unavailable())
    }
    async fn pairing_approve(&self, _pair_id: &str, _grant: DeviceGrant, _name: Option<String>) -> RemoteResult<RemoteDevice> {
        Err(RemoteError::unavailable())
    }
    async fn pairing_deny(&self, _pair_id: &str) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }
    async fn pairing_cancel(&self, _pair_id: &str) -> RemoteResult<()> {
        Err(RemoteError::unavailable())
    }
    async fn audit_list(&self, _limit: usize, _before: Option<i64>) -> RemoteResult<Vec<RemoteAuditEntry>> {
        Ok(Vec::new())
    }
}

// ------------------------------------------------------------------------------ desktop confirmations

/// A phone's dangerous allow waits this long for the user at the computer, then it is denied.
pub const CONFIRM_TIMEOUT_MS: u64 = 120_000;

/// Why a pending desktop confirmation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfirmEnd {
    Confirmed,
    Declined,
    Expired,
    /// The approval was answered or cancelled some other way (desktop window, run aborted, app closing).
    Closed,
}

impl ConfirmEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            ConfirmEnd::Confirmed => "confirmed",
            ConfirmEnd::Declined => "declined",
            ConfirmEnd::Expired => "expired",
            ConfirmEnd::Closed => "closed",
        }
    }
}

/// A dangerous approval a phone wants to allow: waits for the user at the computer. Never serialised with secrets:
/// everything here is what the phone already received in the approval request.
#[derive(Debug, Clone)]
pub(crate) struct Confirmation {
    pub approval_id: String,
    pub kind: &'static str,
    pub device_id: String,
    pub device_name: String,
    /// The decision the phone asked for: `allow-once` or `allow-always`.
    pub decision: String,
    pub note: Option<String>,
    pub summary: String,
    pub detail: Option<String>,
    pub cwd: Option<String>,
    pub tool: String,
    pub agent_id: String,
    pub session_key: String,
    pub requested_ms: i64,
    pub expires_ms: i64,
}

impl Confirmation {
    pub fn to_value(&self) -> Value {
        json!({
            "approvalId": self.approval_id,
            "kind": self.kind,
            "deviceId": self.device_id,
            "deviceName": self.device_name,
            "decision": self.decision,
            "summary": self.summary,
            // Always a string ("" = nothing beyond the summary): the dialog reads it as text.
            "detail": self.detail.clone().unwrap_or_default(),
            "cwd": self.cwd,
            "toolName": self.tool,
            "agentId": self.agent_id,
            "sessionKey": self.session_key,
            "risk": "dangerous",
            "requestedAtMs": self.requested_ms,
            "expiresAtMs": self.expires_ms,
        })
    }
}

/// Strip what a phone does not need to know about this computer from an answer it may otherwise read: process id,
/// host name, OS, uptime, connection and log counters in `status` / `health`, the command-line paths of Council
/// agents, and the folder that holds exported conversations. The desktop's own windows get the full answers.
pub(crate) fn redact_for_device(method: &str, payload: &mut Value) {
    fn keep_only(v: &mut Value, keys: &[&str]) {
        if let Value::Object(m) = v {
            m.retain(|k, _| keys.contains(&k.as_str()));
        }
    }
    fn drop_key_deep(v: &mut Value, key: &str) {
        match v {
            Value::Object(m) => {
                m.remove(key);
                m.values_mut().for_each(|x| drop_key_deep(x, key));
            }
            Value::Array(a) => a.iter_mut().for_each(|x| drop_key_deep(x, key)),
            _ => {}
        }
    }
    match method {
        "status" => keep_only(payload, &["ok", "version", "activeRuns"]),
        "health" => keep_only(payload, &["ok", "ts", "defaultAgentId"]),
        m if m.starts_with("polymind.council.") => drop_key_deep(payload, "binPath"),
        m if m.starts_with("polymind.portals.") => {
            if let Value::Object(o) = payload {
                o.remove("dir");
                o.remove("path");
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_reads_no_host_diagnostics() {
        let mut status = json!({ "ok": true, "ts": 1, "uptimeMs": 5, "version": "1.2.3", "bootId": "b", "os": "macos", "arch": "aarch64", "pid": 42,
            "host": "my-mac", "connections": 2, "activeRuns": 1, "runs": [{ "runId": "r", "sessionId": "s", "lane": "main" }],
            "logs": { "buffered": 3 }, "rpc": { "calls": 9 } });
        redact_for_device("status", &mut status);
        assert_eq!(status, json!({ "ok": true, "version": "1.2.3", "activeRuns": 1 }));
        let mut health = json!({ "ok": true, "ts": 1, "defaultAgentId": "main", "uptimeMs": 5, "components": { "uiServer": { "connections": 2 } } });
        redact_for_device("health", &mut health);
        assert_eq!(health, json!({ "ok": true, "ts": 1, "defaultAgentId": "main" }));
        let mut agents = json!({ "agents": [{ "id": "claude", "binPath": "/Users/me/.local/bin/claude", "installed": true }], "defaultRoles": {} });
        redact_for_device("polymind.council.agents", &mut agents);
        assert_eq!(agents["agents"][0], json!({ "id": "claude", "installed": true }));
        let mut list = json!({ "dir": "/Users/me/Library/Polymind/portals", "files": [{ "name": "a.md" }] });
        redact_for_device("polymind.portals.list", &mut list);
        assert_eq!(list, json!({ "files": [{ "name": "a.md" }] }));
        // other answers are left alone
        let mut other = json!({ "pid": 1, "host": "x" });
        redact_for_device("sessions.list", &mut other);
        assert_eq!(other, json!({ "pid": 1, "host": "x" }));
    }

    #[test]
    fn rpc_errors_carry_the_relay_code_when_there_is_one() {
        let e: RpcError = RemoteError::new(codes::BAD_REQUEST, "CODE_INVALID: the code is not correct").into();
        let d = e.to_value()["details"].clone();
        assert_eq!(d["code"], codes::BAD_REQUEST);
        assert_eq!(d["relayCode"], "CODE_INVALID");
        let plain: RpcError = RemoteError::new(codes::BAD_REQUEST, "the name must be 1 to 64 printable characters").into();
        assert!(plain.to_value()["details"].get("relayCode").is_none());
        assert_eq!(relay_code("Relay down: x"), None);
    }

    #[test]
    fn a_confirmation_without_detail_sends_an_empty_string() {
        let c = Confirmation {
            approval_id: "a".into(),
            kind: "exec",
            device_id: "d".into(),
            device_name: "Phone".into(),
            decision: "allow-once".into(),
            note: None,
            summary: "rm -rf build".into(),
            detail: None,
            cwd: None,
            tool: "bash".into(),
            agent_id: String::new(),
            session_key: String::new(),
            requested_ms: 1,
            expires_ms: 2,
        };
        assert_eq!(c.to_value()["detail"], "");
    }
}
