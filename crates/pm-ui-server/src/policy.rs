//! Who is calling, and which gateway methods and events that caller may use.
//!
//! The loopback token is a [`Principal::Local`]: everything is allowed, nothing here changes its behaviour.
//! A phone that arrives through the relay tunnel is a [`Principal::Device`] with a [`Scope`] chosen on the desktop.
//! Device calls go through [`authorize`], which is an allow-list: a method that is not in [`TABLE`] is denied. The
//! test `every_advertised_method_is_classified` fails when a new method is added without a decision.
//!
//! Source of truth for the table: docs/REMOTE_ACCESS.md section 5 ("Which RPC methods a remote device may call"),
//! frozen for the other pieces in docs/REMOTE_CONTRACTS.md section 4.

use std::time::{Duration, Instant};

use pm_remote_proto::{DeviceGrant, Scope};
use serde_json::{json, Value};

use crate::wire::RpcError;

/// Largest `content` a device may write to a file (docs/REMOTE_ACCESS.md section 5, "Write: files").
pub const MAX_REMOTE_WRITE_BYTES: usize = 2 * 1024 * 1024;
/// Sustained request rate per device connection.
pub const RATE_PER_SEC: u32 = 30;
/// Burst size per device connection.
pub const RATE_BURST: u32 = 200;
/// A reassembled gateway message from a device (`pm_remote_proto::constants::REMOTE_MAX_MESSAGE`, 8 MiB).
pub const REMOTE_MAX_MESSAGE: usize = 8 * 1024 * 1024;

/// The caller of a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    /// A window of this computer that proved the loopback token. Unrestricted.
    Local,
    /// A paired phone. Authentication already happened in the Noise handshake; the `connect` token is ignored.
    Device { id: String, name: String, scope: Scope, approve_dangerous: bool },
}

impl Principal {
    pub fn device(id: impl Into<String>, name: impl Into<String>, grant: DeviceGrant) -> Self {
        Principal::Device { id: id.into(), name: name.into(), scope: grant.scope, approve_dangerous: grant.approve_dangerous }
    }
    pub fn is_local(&self) -> bool {
        matches!(self, Principal::Local)
    }
    pub fn is_device(&self) -> bool {
        !self.is_local()
    }
    pub fn grant(&self) -> Option<DeviceGrant> {
        match self {
            Principal::Local => None,
            Principal::Device { scope, approve_dangerous, .. } => Some(DeviceGrant::new(*scope, *approve_dangerous)),
        }
    }
    pub fn device_id(&self) -> Option<&str> {
        match self {
            Principal::Device { id, .. } => Some(id),
            Principal::Local => None,
        }
    }
    pub fn device_name(&self) -> Option<&str> {
        match self {
            Principal::Device { name, .. } => Some(name),
            Principal::Local => None,
        }
    }
}

/// Method classes of the table in docs/REMOTE_ACCESS.md section 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Read: chat, sessions, status.
    ReadChat,
    /// Read: automation and Council status.
    ReadAutomation,
    /// Read: files and git of registered projects.
    ReadFiles,
    /// Approval lists (no decisions).
    ApprovalsList,
    /// Send messages, abort own runs, session housekeeping.
    Chat,
    /// Resolve an approval (dangerous ones need the desktop, see `approvals.rs`).
    Approve,
    /// Stop Council runs and workers.
    StopRuns,
    /// Write: runs and organisation.
    WriteRuns,
    /// Write: files inside registered projects.
    WriteFiles,
    /// Never through the relay, whatever the scope.
    NeverRemote,
}

impl Class {
    /// The lowest scope that may call methods of this class; `None` = nobody.
    pub fn min_scope(self) -> Option<Scope> {
        match self {
            Class::ReadChat | Class::ReadAutomation | Class::ReadFiles | Class::ApprovalsList => Some(Scope::Read),
            Class::Chat => Some(Scope::Chat),
            Class::Approve | Class::StopRuns => Some(Scope::Approve),
            Class::WriteRuns | Class::WriteFiles => Some(Scope::Full),
            Class::NeverRemote => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Class::ReadChat => "read.chat",
            Class::ReadAutomation => "read.automation",
            Class::ReadFiles => "read.files",
            Class::ApprovalsList => "approvals.list",
            Class::Chat => "chat",
            Class::Approve => "approve",
            Class::StopRuns => "stop",
            Class::WriteRuns => "write.runs",
            Class::WriteFiles => "write.files",
            Class::NeverRemote => "never",
        }
    }
}

use Class::*;

/// First match wins. A trailing `*` is a prefix match. Specific entries come before the broad prefixes they overlap.
/// Methods that match nothing are denied for devices.
pub const TABLE: &[(&str, Class)] = &[
    // ---- read: chat and sessions
    ("health", ReadChat),
    ("status", ReadChat),
    ("chat.history", ReadChat),
    ("chat.startup", ReadChat),
    ("chat.metadata", ReadChat),
    ("sessions.list", ReadChat),
    ("sessions.search", ReadChat),
    ("sessions.describe", ReadChat),
    ("sessions.resolve", ReadChat),
    ("sessions.messages.subscribe", ReadChat),
    ("sessions.messages.unsubscribe", ReadChat),
    ("sessions.subscribe", ReadChat),
    ("sessions.groups.list", ReadChat),
    ("sessions.branches.list", ReadChat),
    ("sessions.processes.list", ReadChat),
    ("agents.list", ReadChat),
    ("agent.identity.get", ReadChat),
    ("models.list", ReadChat),
    ("users.self", ReadChat),
    ("users.list", ReadChat),
    ("users.prefs.get", ReadChat),
    ("users.mentionable", ReadChat),
    ("projects.list", ReadChat),
    ("commands.list", ReadChat),
    ("tools.effective", ReadChat),
    ("tools.catalog", ReadChat),
    ("artifacts.list", ReadChat),
    ("question.list", ReadChat),
    ("presence.activity", ReadChat),
    ("progressCard.get", ReadChat),
    ("update.status", ReadChat),
    ("channels.status", ReadChat),
    // ---- read: automation and Council status
    ("cron.list", ReadAutomation),
    ("cron.get", ReadAutomation),
    ("cron.status", ReadAutomation),
    ("cron.runs", ReadAutomation),
    ("cron.history", ReadAutomation),
    ("cron.listSuspended", ReadAutomation),
    ("polymind.automation.board", ReadAutomation),
    ("polymind.automation.preview", ReadAutomation),
    ("polymind.council.runs", ReadAutomation),
    ("polymind.council.run.get", ReadAutomation),
    ("polymind.council.session.get", ReadAutomation),
    ("polymind.council.history.list", ReadAutomation),
    ("polymind.council.history.get", ReadAutomation),
    ("polymind.council.members", ReadAutomation),
    ("polymind.council.agents", ReadAutomation),
    ("polymind.workers.list", ReadAutomation),
    // ---- read: files and git (registered projects only)
    ("polymind.ide.root", ReadFiles),
    ("polymind.ide.tree", ReadFiles),
    ("polymind.ide.fileList", ReadFiles),
    ("polymind.ide.stat", ReadFiles),
    ("polymind.ide.file.read", ReadFiles),
    ("polymind.ide.search", ReadFiles),
    ("polymind.ide.git.status", ReadFiles),
    ("polymind.ide.git.diff", ReadFiles),
    ("polymind.ide.git.log", ReadFiles),
    ("polymind.ide.changes", ReadFiles),
    ("polymind.ide.reviewed.get", ReadFiles),
    ("polymind.ide.trash.list", ReadFiles),
    ("polymind.portals.sources", ReadFiles),
    ("polymind.portals.list", ReadFiles),
    ("polymind.portals.read", ReadFiles),
    ("sessions.files.get", ReadFiles),
    ("sessions.files.list", ReadFiles),
    ("sessions.files.stat", ReadFiles),
    // ---- approvals: lists only for read/chat
    ("exec.approval.list", ApprovalsList),
    ("plugin.approval.list", ApprovalsList),
    ("openclaw.approval.list", ApprovalsList),
    ("exec.approvals.get", ApprovalsList),
    ("exec.approval.grants.list", ApprovalsList),
    ("approval.history", ApprovalsList),
    ("approval.get", ApprovalsList),
    // ---- chat
    ("chat.send", Chat), // `retryMessageId` is refused by `check_params`
    ("chat.abort", Chat),
    ("sessions.abort", Chat),
    ("sessions.create", Chat),
    ("sessions.patch", Chat), // `permissionMode` is refused by `check_params`
    ("sessions.fork", Chat),
    ("users.prefs.set", Chat),
    ("users.setDisplayName", Chat),
    // ---- approve
    ("approval.resolve", Approve),
    ("polymind.council.abort", StopRuns),
    ("polymind.workers.stop", StopRuns),
    // ---- full: runs and organisation
    ("sessions.delete", WriteRuns),
    // A reset clears the whole transcript for good, so it needs the scope that may delete the chat. With `chat` a phone
    // only adds messages: a retry in place, which removes less, is refused too (`check_params`).
    ("sessions.reset", WriteRuns),
    ("sessions.groups.create", WriteRuns),
    ("sessions.groups.rename", WriteRuns),
    ("sessions.groups.delete", WriteRuns),
    ("sessions.groups.put", WriteRuns),
    ("projects.remove", WriteRuns),
    ("projects.rename", WriteRuns),
    ("polymind.council.discuss", WriteRuns),
    ("polymind.council.execute", WriteRuns),
    ("polymind.council.history.resume", WriteRuns),
    ("cron.run", WriteRuns),
    ("cron.acknowledgeFailure", WriteRuns),
    ("polymind.ide.reviewed.set", WriteRuns),
    ("polymind.ide.checkpoint.take", WriteRuns),
    // ---- full: files
    ("polymind.ide.file.write", WriteFiles),
    ("polymind.ide.file.create", WriteFiles),
    ("polymind.ide.file.rename", WriteFiles),
    ("polymind.ide.file.delete", WriteFiles),
    ("polymind.ide.trash.restore", WriteFiles),
    ("polymind.ide.git.discard", WriteFiles),
    ("polymind.portals.export", WriteFiles),
    ("polymind.portals.delete", WriteFiles),
    // ---- never remote: secrets and keys
    ("polymind.secrets.*", NeverRemote),
    ("polymind.keys.*", NeverRemote),
    ("models.authSetApiKey", NeverRemote),
    ("models.authLogout", NeverRemote),
    ("models.authOrderSet", NeverRemote),
    ("models.authStatus", NeverRemote),
    ("models.probe", NeverRemote),
    ("polymind.access.*", NeverRemote),
    ("polymind.providers.*", NeverRemote),
    // ---- never remote: terminal, code execution, opening things on this computer
    ("polymind.ide.terminal.*", NeverRemote),
    ("polymind.ide.openIn*", NeverRemote),
    ("polymind.system.*", NeverRemote),
    ("polymind.files.*", NeverRemote),
    ("polymind.projects.*", NeverRemote),
    ("fs.listDir", NeverRemote),
    // ---- never remote: anything that adds or changes automatic behaviour
    ("cron.add", NeverRemote),
    ("cron.update", NeverRemote),
    ("cron.remove", NeverRemote),
    ("polymind.channels.*", NeverRemote),
    ("channels.*", NeverRemote),
    ("polymind.mcp.*", NeverRemote),
    ("mcp.*", NeverRemote),
    ("polymind.roles.*", NeverRemote),
    ("polymind.labs.*", NeverRemote),
    ("polymind.templates.*", NeverRemote),
    ("polymind.models.*", NeverRemote),
    ("polymind.routing.*", NeverRemote),
    ("polymind.aliases.*", NeverRemote),
    ("polymind.autoApprove.*", NeverRemote),
    ("polymind.mode.*", NeverRemote),
    ("exec.approval.grants.revoke", NeverRemote),
    // `projects.register` would let a phone widen the "registered projects only" file boundary: desktop only.
    ("projects.register", NeverRemote),
    // ---- never remote: configuration, updates, diagnostics
    ("config.*", NeverRemote),
    ("polymind.update.*", NeverRemote),
    ("polymind.infra.*", NeverRemote),
    ("polymind.debug.*", NeverRemote),
    ("logs.*", NeverRemote),
    ("diagnostics.*", NeverRemote),
    ("last-heartbeat", NeverRemote),
    ("node.list", NeverRemote),
    ("system-presence", NeverRemote),
    ("environments.list", NeverRemote),
    ("plugins.list", NeverRemote),
    ("device.pair.*", NeverRemote),
    // ---- never remote: account linking
    ("users.github.*", NeverRemote),
    ("tools.github.*", NeverRemote),
    ("polymind.github.*", NeverRemote),
    // ---- never remote: remote access itself (a phone must not pair other phones or confirm its own approvals)
    ("polymind.remote.*", NeverRemote),
    // ---- not exposed in v1 (personal data or settings of areas the phone does not need)
    ("polymind.calendar.*", NeverRemote),
    ("polymind.meetings.*", NeverRemote),
    ("polymind.memory.*", NeverRemote),
    ("polymind.knowledge.*", NeverRemote),
    ("polymind.media.*", NeverRemote),
    ("polymind.local.*", NeverRemote),
    ("polymind.skills.*", NeverRemote),
    ("skills.*", NeverRemote),
    ("polymind.studio.*", NeverRemote),
    ("polymind.talk.*", NeverRemote),
    ("talk.*", NeverRemote),
    ("tts.*", NeverRemote),
    ("voicewake.*", NeverRemote),
    ("transcripts.*", NeverRemote),
    ("polymind.compare.*", NeverRemote),
    ("polymind.checkpoints.*", NeverRemote),
    ("polymind.cli.*", NeverRemote),
    ("polymind.dashboard.*", NeverRemote),
    ("polymind.apps.*", NeverRemote),
    ("polymind.artifacts.*", NeverRemote),
    ("polymind.council.projects.*", NeverRemote),
    ("polymind.council.roles.*", NeverRemote),
    ("polymind.council.agents.*", NeverRemote),
    ("worktrees.*", NeverRemote),
    ("themes.*", NeverRemote),
    ("usage.*", NeverRemote),
    ("sessions.usage*", NeverRemote),
    ("webSearch.*", NeverRemote),
    ("projects.checkoutOptions", NeverRemote),
    ("users.background.*", NeverRemote),
    ("users.listModelAccounts", NeverRemote),
    ("users.channelIdentity", NeverRemote),
];

fn matches(pattern: &str, method: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => method.starts_with(prefix),
        None => pattern == method,
    }
}

/// The class of `method`, or `None` when nobody decided (denied for devices).
pub fn classify(method: &str) -> Option<Class> {
    TABLE.iter().find(|(p, _)| matches(p, method)).map(|(_, c)| *c)
}

/// Does `scope` reach the class?
fn scope_allows(scope: Scope, class: Class) -> bool {
    class.min_scope().is_some_and(|min| scope.allows(min))
}

fn denied(method: &str, reason: &str, class: Option<Class>, turkish: bool) -> RpcError {
    let mut d = json!({ "code": "REMOTE_METHOD_DENIED", "reason": reason, "method": method });
    if let Some(c) = class {
        d["class"] = json!(c.name());
        if let Some(s) = c.min_scope() {
            d["requiredScope"] = json!(s.as_str());
        }
    }
    let (en, tr) = match reason {
        "unclassified" => (" is not available from a remote device", " uzak bir cihazdan kullanılamaz"),
        "never_remote" => (" can only be used on the computer itself", " yalnızca bilgisayarın kendisinde kullanılabilir"),
        "scope" => (" needs a higher scope than this device has", " için bu cihazın izni yeterli değil"),
        "param_permission_mode" => (": the permission mode can only be changed on the computer itself", ": izin modu yalnızca bilgisayarın kendisinde değiştirilebilir"),
        "param_retry" => (": a message can only be answered again in its place on the computer itself", ": bir mesaj yalnızca bilgisayarın kendisinde yerinde yeniden yanıtlanabilir"),
        "param_cwd" => (": a remote device can only start sessions in a registered project", ": uzak bir cihaz yalnızca kayıtlı bir projede oturum başlatabilir"),
        _ => (" was refused for this remote device", " bu uzak cihaz için reddedildi"),
    };
    RpcError::new("REMOTE_METHOD_DENIED", format!("{method}{}", if turkish { tr } else { en })).with_details(d)
}

/// Is `principal` allowed to call `method` with `params`? Local callers always are. A refusal is worded in English.
pub fn authorize(principal: &Principal, method: &str, params: &Value) -> Result<(), RpcError> {
    authorize_in(principal, method, params, false)
}

/// [`authorize`] with the refusal in the language of the connection. The decision and the codes are the same in both.
pub fn authorize_in(principal: &Principal, method: &str, params: &Value, turkish: bool) -> Result<(), RpcError> {
    let Principal::Device { scope, .. } = principal else { return Ok(()) };
    let Some(class) = classify(method) else { return Err(denied(method, "unclassified", None, turkish)) };
    if class == NeverRemote {
        return Err(denied(method, "never_remote", Some(class), turkish));
    }
    if !scope_allows(*scope, class) {
        return Err(denied(method, "scope", Some(class), turkish));
    }
    check_params(method, params, turkish)
}

/// Parameter-level rules for methods that are allowed in general.
fn check_params(method: &str, p: &Value, turkish: bool) -> Result<(), RpcError> {
    // Where the handler reads `null` as "left out", it is allowed; anything else counts as set.
    let set = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    match method {
        // A session's permission mode is the approval policy: it is changed on the computer, never from a phone.
        // In a patch `null` is a change too: it takes the chat's own rules off, and the global ones may allow more.
        "sessions.patch" if p.get("permissionMode").is_some() => Err(denied(method, "param_permission_mode", None, turkish)),
        "sessions.create" if set("permissionMode") => Err(denied(method, "param_permission_mode", None, turkish)),
        // A retry in place removes every later message of the chat for good. The phone client has no such button and
        // does not ask first, so it is refused here; a phone sends the text as a new message instead.
        "chat.send" if set("retryMessageId") => Err(denied(method, "param_retry", None, turkish)),
        // A free working folder would let a phone point an agent (and its "read in the project" auto-approval) at any
        // folder of this computer. Phones start sessions in registered projects (`projectId`) or the default place.
        "sessions.create" if set("cwd") || set("workspaceDir") => Err(denied(method, "param_cwd", None, turkish)),
        "polymind.ide.file.write" | "polymind.ide.file.create" => {
            let n = p.get("content").and_then(Value::as_str).map(str::len).unwrap_or(0);
            if n > MAX_REMOTE_WRITE_BYTES {
                let message = if turkish {
                    format!("içerik, uzak bir cihaz için sınır olan {MAX_REMOTE_WRITE_BYTES} bayttan büyük")
                } else {
                    format!("content is larger than {MAX_REMOTE_WRITE_BYTES} bytes, the limit for a remote device")
                };
                Err(RpcError::invalid(message).with_detail_code("REMOTE_WRITE_TOO_LARGE"))
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

/// The methods `principal` may see in `hello-ok.features.methods`.
pub fn advertised_for(principal: &Principal, all: Vec<&'static str>) -> Vec<&'static str> {
    let Principal::Device { scope, .. } = principal else { return all };
    all.into_iter().filter(|m| classify(m).is_some_and(|c| scope_allows(*scope, c))).collect()
}

/// `operator.*` scopes shown in `hello-ok.auth.scopes` for a device.
pub fn gateway_scopes(scope: Scope) -> Vec<&'static str> {
    let mut v = vec!["operator.read"];
    if scope.allows(Scope::Chat) {
        v.push("operator.write");
    }
    if scope.allows(Scope::Approve) {
        v.push("operator.approvals");
    }
    v
}

/// Events a device receives. Settings events (`config.changed`, `polymind.accounts.changed`, `polymind.mcp.status`, the
/// remote-access events, `presence`, ...) never reach a phone.
pub const DEVICE_EVENTS: &[&str] = &[
    "connect.challenge",
    "tick",
    "chat",
    "agent",
    "session.message",
    "sessions.changed",
    "exec.approval.requested",
    "exec.approval.resolved",
    "plugin.approval.requested",
    "plugin.approval.resolved",
    "polymind.council.event",
    "chat.metadata.changed",
    "agent.identity.changed",
    "users.prefs.changed",
    "health",
    "shutdown",
];

pub fn event_allowed(principal: &Principal, event: &str) -> bool {
    principal.is_local() || DEVICE_EVENTS.contains(&event)
}

/// Token bucket for the per-device request rate (30 per second sustained, burst 200).
pub struct TokenBucket {
    capacity: f64,
    rate: f64,
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(rate_per_sec: u32, burst: u32, now: Instant) -> Self {
        // A rate of 0 would make the wait infinite (and `Duration::from_secs_f64` panic): at least 1 per second.
        Self { capacity: burst.max(1) as f64, rate: rate_per_sec.max(1) as f64, tokens: burst.max(1) as f64, last: now }
    }

    /// Take one token, or say how long until one is available.
    pub fn take(&mut self, now: Instant) -> Result<(), Duration> {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * self.rate).min(self.capacity);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else {
            Err(Duration::from_secs_f64((1.0 - self.tokens) / self.rate))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(scope: Scope) -> Principal {
        Principal::device("d1", "Phone", DeviceGrant::new(scope, false))
    }

    #[test]
    fn every_advertised_method_is_classified() {
        let missing: Vec<&str> = crate::methods::advertised_methods().into_iter().filter(|m| classify(m).is_none()).collect();
        assert!(missing.is_empty(), "classify these in policy.rs (TABLE) before they can be advertised: {missing:?}");
    }

    #[test]
    fn unclassified_is_denied_for_every_scope_but_local_is_unrestricted() {
        for s in Scope::ALL {
            let e = authorize(&dev(s), "polymind.brand.new.method", &json!({})).unwrap_err();
            assert_eq!(e.code, "REMOTE_METHOD_DENIED");
            assert_eq!(e.details.as_ref().unwrap()["reason"], "unclassified");
        }
        assert!(authorize(&Principal::Local, "polymind.brand.new.method", &json!({})).is_ok());
        assert!(authorize(&Principal::Local, "polymind.secrets.set", &json!({})).is_ok());
    }

    #[test]
    fn no_scope_can_call_the_never_remote_list() {
        let never = [
            "polymind.secrets.list", "polymind.secrets.set", "polymind.keys.add", "polymind.keys.remove", "polymind.keys.setPriority",
            "models.authSetApiKey", "models.authLogout", "models.authOrderSet", "polymind.access.token.reveal", "polymind.access.api.set",
            "polymind.access.api.keys.create", "polymind.providers.saveCustom", "polymind.providers.deleteCustom", "polymind.providers.test",
            "polymind.ide.terminal.open", "polymind.ide.terminal.write", "polymind.ide.openIn", "polymind.system.openUrl",
            "cron.add", "cron.update", "cron.remove", "polymind.channels.save", "polymind.channels.setEnabled", "polymind.channels.pairing.approve",
            "channels.pairing.approve", "channels.logout", "polymind.mcp.install", "polymind.mcp.import", "polymind.mcp.setAutoApprove",
            "polymind.roles.save", "polymind.labs.set", "polymind.templates.save", "polymind.models.defaults.set", "polymind.routing.set",
            "polymind.routing.presets.save", "config.get", "config.set", "config.patch", "config.schema", "polymind.update.install",
            "polymind.update.restart", "polymind.infra.status", "users.github.status", "tools.github.status", "polymind.github.login.start",
            "polymind.remote.confirmApproval", "polymind.remote.pairing.start", "polymind.remote.devices.setScope", "polymind.remote.settings.set",
            "polymind.remote.status", "polymind.remote.signIn.start", "polymind.remote.pendingConfirmations",
            "projects.register", "exec.approval.grants.revoke", "polymind.autoApprove.set",
        ];
        for m in never {
            assert_eq!(classify(m), Some(Class::NeverRemote), "{m} must be on the never-remote list");
            for s in Scope::ALL {
                let e = authorize(&dev(s), m, &json!({})).unwrap_err();
                assert_eq!(e.details.as_ref().unwrap()["reason"], "never_remote", "{m} {s:?}");
                // being allowed to approve dangerous things does not open it either
                assert!(authorize(&Principal::device("d", "p", DeviceGrant::new(s, true)), m, &json!({})).is_err());
            }
        }
        // the whole remote namespace is local only, including methods that do not exist yet
        assert_eq!(classify("polymind.remote.somethingNew"), Some(Class::NeverRemote));
    }

    #[test]
    fn scope_matrix_follows_the_design_table() {
        let ok = |s: Scope, m: &str| authorize(&dev(s), m, &json!({})).is_ok();
        // read
        assert!(ok(Scope::Read, "chat.history") && ok(Scope::Read, "exec.approval.list") && ok(Scope::Read, "polymind.ide.file.read"));
        assert!(!ok(Scope::Read, "chat.send"));
        // chat: sends, no approvals, no file writes, no Council runs
        assert!(ok(Scope::Chat, "chat.send") && ok(Scope::Chat, "chat.abort"));
        assert!(!ok(Scope::Chat, "approval.resolve") && !ok(Scope::Chat, "polymind.ide.file.write") && !ok(Scope::Chat, "polymind.council.execute"));
        assert!(!ok(Scope::Chat, "polymind.council.abort"));
        // approve
        assert!(ok(Scope::Approve, "approval.resolve") && ok(Scope::Approve, "polymind.council.abort") && ok(Scope::Approve, "polymind.workers.stop"));
        assert!(!ok(Scope::Approve, "polymind.ide.file.write") && !ok(Scope::Approve, "cron.run") && !ok(Scope::Approve, "sessions.delete"));
        // full
        assert!(ok(Scope::Full, "polymind.ide.file.write") && ok(Scope::Full, "cron.run") && ok(Scope::Full, "polymind.council.execute"));
        assert!(ok(Scope::Full, "approval.resolve"));
    }

    #[test]
    fn param_rules() {
        let full = dev(Scope::Full);
        assert!(authorize(&full, "sessions.patch", &json!({ "key": "main", "label": "x" })).is_ok());
        let e = authorize(&full, "sessions.patch", &json!({ "key": "main", "permissionMode": "yolo" })).unwrap_err();
        assert_eq!(e.details.as_ref().unwrap()["reason"], "param_permission_mode");
        assert!(authorize(&Principal::Local, "sessions.patch", &json!({ "permissionMode": "yolo" })).is_ok());
        let big = "x".repeat(MAX_REMOTE_WRITE_BYTES + 1);
        let e = authorize(&full, "polymind.ide.file.write", &json!({ "path": "a", "content": big })).unwrap_err();
        assert_eq!(e.details.as_ref().unwrap()["code"], "REMOTE_WRITE_TOO_LARGE");
        assert!(authorize(&full, "polymind.ide.file.write", &json!({ "path": "a", "content": "ok" })).is_ok());
        // a phone cannot point a new session at an arbitrary folder of this computer
        for k in ["cwd", "workspaceDir"] {
            let e = authorize(&full, "sessions.create", &json!({ k: "/Users/someone/.ssh" })).unwrap_err();
            assert_eq!(e.details.as_ref().unwrap()["reason"], "param_cwd", "{k}");
            assert!(authorize(&Principal::Local, "sessions.create", &json!({ k: "/tmp/x" })).is_ok());
        }
        assert!(authorize(&dev(Scope::Chat), "sessions.create", &json!({ "projectId": "p1", "cwd": null })).is_ok());
        // null in a patch clears the chat's own rules: a change of the approval policy, refused for every scope
        for s in [Scope::Chat, Scope::Approve, Scope::Full] {
            let e = authorize(&dev(s), "sessions.patch", &json!({ "key": "main", "permissionMode": null })).unwrap_err();
            assert_eq!(e.details.as_ref().unwrap()["reason"], "param_permission_mode", "{s:?}");
        }
        assert!(authorize(&Principal::Local, "sessions.patch", &json!({ "key": "main", "permissionMode": null })).is_ok());
        // for a new chat null means "not given"; an empty string or another type still counts as set
        assert!(authorize(&full, "sessions.create", &json!({ "permissionMode": null })).is_ok());
        for v in [json!(""), json!(1), json!({ "mode": "yolo" })] {
            assert!(authorize(&full, "sessions.create", &json!({ "permissionMode": v })).is_err(), "{v}");
            assert!(authorize(&full, "sessions.create", &json!({ "cwd": v })).is_err(), "{v}");
        }
        // the write limit counts bytes, not characters: 2 MiB of a 2-byte letter is over the limit
        let wide = "ş".repeat(MAX_REMOTE_WRITE_BYTES / 2 + 1);
        assert!(authorize(&full, "polymind.ide.file.create", &json!({ "path": "a", "content": wide })).is_err());
    }

    #[test]
    fn a_phone_may_send_but_not_retry_in_place() {
        for s in [Scope::Chat, Scope::Approve, Scope::Full] {
            for v in [json!("m1"), json!(""), json!(1)] {
                let e = authorize(&dev(s), "chat.send", &json!({ "sessionKey": "main", "retryMessageId": v, "retryRemoves": 2 })).unwrap_err();
                assert_eq!(e.code, "REMOTE_METHOD_DENIED");
                assert_eq!(e.details.as_ref().unwrap()["reason"], "param_retry", "{s:?} {v}");
            }
            // null is read as "left out": an ordinary message
            assert!(authorize(&dev(s), "chat.send", &json!({ "sessionKey": "main", "message": "hi", "retryMessageId": null })).is_ok());
        }
        assert!(authorize(&Principal::Local, "chat.send", &json!({ "sessionKey": "main", "retryMessageId": "m1" })).is_ok());
    }

    #[test]
    fn a_reset_needs_the_scope_that_may_delete_the_chat() {
        for s in [Scope::Read, Scope::Chat, Scope::Approve] {
            let e = authorize(&dev(s), "sessions.reset", &json!({ "key": "main" })).unwrap_err();
            let d = e.details.unwrap();
            assert_eq!((e.code.as_str(), &d["reason"], &d["requiredScope"]), ("REMOTE_METHOD_DENIED", &json!("scope"), &json!("full")), "{s:?}");
        }
        assert!(authorize(&dev(Scope::Full), "sessions.reset", &json!({ "key": "main" })).is_ok());
        assert_eq!(classify("sessions.reset"), classify("sessions.delete"));
    }

    #[test]
    fn every_refusal_is_worded_in_the_language_of_the_connection() {
        let (chat, full) = (dev(Scope::Chat), dev(Scope::Full));
        let big = "x".repeat(MAX_REMOTE_WRITE_BYTES + 1);
        for (who, method, params, reason, tr) in [
            (&full, "polymind.brand.new", json!({}), json!("unclassified"), "polymind.brand.new uzak bir cihazdan kullanılamaz"),
            (&full, "config.get", json!({}), json!("never_remote"), "config.get yalnızca bilgisayarın kendisinde kullanılabilir"),
            (&chat, "cron.run", json!({}), json!("scope"), "cron.run için bu cihazın izni yeterli değil"),
            (&full, "sessions.patch", json!({ "permissionMode": null }), json!("param_permission_mode"), "sessions.patch: izin modu yalnızca bilgisayarın kendisinde değiştirilebilir"),
            (&full, "sessions.create", json!({ "permissionMode": "full" }), json!("param_permission_mode"), "sessions.create: izin modu yalnızca bilgisayarın kendisinde değiştirilebilir"),
            (&full, "chat.send", json!({ "retryMessageId": "m1" }), json!("param_retry"), "chat.send: bir mesaj yalnızca bilgisayarın kendisinde yerinde yeniden yanıtlanabilir"),
            (&full, "sessions.create", json!({ "cwd": "/tmp/x" }), json!("param_cwd"), "sessions.create: uzak bir cihaz yalnızca kayıtlı bir projede oturum başlatabilir"),
            (&full, "polymind.ide.file.write", json!({ "content": big }), json!("REMOTE_WRITE_TOO_LARGE"), "içerik, uzak bir cihaz için sınır olan 2097152 bayttan büyük"),
        ] {
            let e = authorize_in(who, method, &params, true).unwrap_err();
            assert_eq!(e.message, tr);
            let en = authorize_in(who, method, &params, false).unwrap_err();
            assert_eq!(en.message, authorize(who, method, &params).unwrap_err().message);
            assert!(en.message.is_ascii() && en.message != e.message, "{}", en.message);
            // the codes a client reads do not depend on the language
            assert_eq!((&e.code, &e.details), (&en.code, &en.details));
            assert_eq!(e.details.unwrap()["reason"], reason, "{method}");
        }
        assert!(authorize_in(&full, "chat.send", &json!({}), true).is_ok());
    }

    #[test]
    fn no_table_entry_is_shadowed_by_an_earlier_one() {
        // First match wins: an entry that an earlier pattern already covers would never be used, so a reviewer
        // reading the table would be misled about its class.
        for (i, (p, _)) in TABLE.iter().enumerate() {
            let probe = p.strip_suffix('*').map(|pre| format!("{pre}x")).unwrap_or_else(|| p.to_string());
            if let Some((q, _)) = TABLE[..i].iter().find(|(q, _)| matches(q, &probe)) {
                panic!("{p} is shadowed by the earlier entry {q}");
            }
        }
    }

    #[test]
    fn look_alike_method_names_are_not_allowed() {
        // only exact names and the listed prefixes count: case, spaces and other characters do not sneak past
        for m in ["Chat.send", "chat.send ", " chat.send", "chat.send\u{0}", "chat.sendx", "polymind.ide.terminal", "approval.resolve.now"] {
            assert!(authorize(&dev(Scope::Full), m, &json!({})).is_err(), "{m:?}");
        }
    }

    #[test]
    fn a_zero_rate_bucket_does_not_panic() {
        let t0 = Instant::now();
        let mut b = TokenBucket::new(0, 0, t0);
        assert!(b.take(t0).is_ok());
        let wait = b.take(t0).unwrap_err();
        assert!(wait <= Duration::from_secs(1), "{wait:?}");
    }

    #[test]
    fn advertised_methods_are_limited_by_scope() {
        let all = crate::methods::advertised_methods();
        assert_eq!(advertised_for(&Principal::Local, all.clone()), all);
        let read = advertised_for(&dev(Scope::Read), all.clone());
        assert!(read.contains(&"chat.history") && !read.contains(&"chat.send") && !read.contains(&"approval.resolve"));
        let chat = advertised_for(&dev(Scope::Chat), all.clone());
        assert!(chat.contains(&"chat.send") && !chat.contains(&"approval.resolve"));
        let full = advertised_for(&dev(Scope::Full), all.clone());
        assert!(full.contains(&"approval.resolve") && full.contains(&"polymind.ide.file.write"));
        for list in [&read, &chat, &full] {
            assert!(list.iter().all(|m| !m.starts_with("polymind.remote.") && !m.starts_with("polymind.secrets.") && !m.starts_with("config.")));
            for m in list.iter() {
                assert_ne!(classify(m), Some(Class::NeverRemote), "{m}");
            }
        }
        assert!(read.len() < chat.len() && chat.len() < full.len());
    }

    #[test]
    fn events_for_devices_exclude_settings() {
        let d = dev(Scope::Chat);
        for e in ["chat", "agent", "session.message", "sessions.changed", "exec.approval.requested", "plugin.approval.resolved", "polymind.council.event", "tick"] {
            assert!(event_allowed(&d, e), "{e}");
        }
        for e in ["config.changed", "polymind.accounts.changed", "polymind.mcp.status", "polymind.remote.changed", "polymind.remote.confirmation", "presence", "polymind.github.changed"] {
            assert!(!event_allowed(&d, e), "{e}");
            assert!(event_allowed(&Principal::Local, e));
        }
    }

    #[test]
    fn gateway_scopes_follow_the_device_scope() {
        assert_eq!(gateway_scopes(Scope::Read), ["operator.read"]);
        assert_eq!(gateway_scopes(Scope::Chat), ["operator.read", "operator.write"]);
        assert_eq!(gateway_scopes(Scope::Approve), ["operator.read", "operator.write", "operator.approvals"]);
        assert!(!gateway_scopes(Scope::Full).iter().any(|s| s.contains("admin") || s.contains("pairing") || s.contains("secrets")));
    }

    #[test]
    fn token_bucket_allows_a_burst_then_the_sustained_rate() {
        let t0 = Instant::now();
        let mut b = TokenBucket::new(RATE_PER_SEC, RATE_BURST, t0);
        for i in 0..RATE_BURST {
            assert!(b.take(t0).is_ok(), "burst {i}");
        }
        let wait = b.take(t0).unwrap_err();
        assert!(wait > Duration::ZERO && wait <= Duration::from_millis(40), "{wait:?}");
        // one second later 30 more requests fit, the 31st does not
        let t1 = t0 + Duration::from_secs(1);
        for i in 0..RATE_PER_SEC {
            assert!(b.take(t1).is_ok(), "sustained {i}");
        }
        assert!(b.take(t1).is_err());
    }
}
