//! Method dispatch. [`METHODS`] is exactly the set advertised in `hello-ok.features.methods`.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::policy::{self, Principal};
use crate::remote::AuditRecord;
use crate::wire::{now, RpcError, RpcResult};

mod agents;
mod approvals;
mod auth;
mod chat;
mod config;
mod empties;
mod feat_usage;
mod feat_automation;
mod feat_channels;
mod feat_memory;
mod feat_logs;
mod feat_meetings;
mod feat_talk;
mod feat_access;
mod feat_system;
mod feat_calendar;
mod feat_ide;
mod files;
mod sessions;
mod users;

// Polymind-only feature areas. Each module owns its methods: `pub const METHODS` plus
// `pub async fn dispatch(ctx, method, params) -> Option<RpcResult>` (None = not mine).
mod polymind_accounts;
mod polymind_github;
mod polymind_system;
mod polymind_coding;
mod polymind_council;
mod polymind_local; // POLYMIND: local
mod polymind_skills; // POLYMIND: skills
mod polymind_studio;
pub(crate) use polymind_studio::KV_LIBRARY_SESSION; // POLYMIND: studio

#[allow(unused_imports)]
pub(crate) use config::{config_schema, restore_saved_settings, ConfigDoc};
pub(crate) use approvals::{close_confirmation, pending_confirmation_count, record_unanswered};

/// Core OpenClaw methods this server implements. See [`advertised_methods`] for the full list.
pub const METHODS: &[&str] = &[
    "health",
    "status",
    "chat.send",
    "chat.history",
    "chat.startup",
    "chat.abort",
    "chat.metadata",
    "sessions.messages.subscribe",
    "sessions.messages.unsubscribe",
    "sessions.list",
    "sessions.search",
    "sessions.describe",
    "sessions.create",
    "sessions.patch",
    "sessions.delete",
    "sessions.reset",
    "sessions.resolve",
    "sessions.abort",
    "sessions.subscribe",
    "sessions.groups.list",
    "sessions.groups.create",
    "sessions.groups.rename",
    "sessions.groups.delete",
    "sessions.groups.put",
    "agents.list",
    "agent.identity.get",
    "models.list",
    "models.authStatus",
    "models.authSetApiKey",
    "models.authLogout",
    "models.authOrderSet",
    "models.probe",
    "users.self",
    "users.list",
    "users.prefs.get",
    "users.prefs.set",
    "projects.list",
    "projects.register",
    "projects.remove",
    "projects.rename",
    "config.get",
    "config.set",
    "config.patch",
    "config.schema",
    "tools.effective",
    "tools.catalog",
    "commands.list",
    "approval.resolve",
    "exec.approval.list",
    "plugin.approval.list",
    "openclaw.approval.list",
    "exec.approvals.get",
    // Polymind has no such feature (yet): honest "nothing here" answers so the pages do not show raw errors.
    "artifacts.list",
    "question.list",
    "sessions.processes.list",
    "presence.activity",
    "progressCard.get",
    "update.status",
    "cron.list",
    "users.setDisplayName",
    "users.listModelAccounts",
    "users.channelIdentity",
    "channels.status",
    "users.github.status",
    "tools.github.status",
    "talk.catalog",
    "talk.config",
];

/// Every method advertised in `hello-ok.features.methods`: the core set plus each Polymind area.
pub fn advertised_methods() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = METHODS.to_vec();
    for extra in [
        polymind_accounts::METHODS,
        polymind_github::METHODS,
        polymind_system::METHODS,
        polymind_coding::METHODS,
        polymind_council::METHODS,
        polymind_local::METHODS, // POLYMIND: local
        polymind_studio::METHODS,
        polymind_skills::METHODS, // POLYMIND: skills
        files::METHODS,
        feat_usage::METHODS,
        feat_automation::METHODS,
        feat_channels::METHODS,
        feat_memory::METHODS,
        feat_logs::METHODS,
        feat_meetings::METHODS,
        feat_talk::METHODS,
        feat_access::METHODS,
        feat_system::METHODS,
        feat_calendar::METHODS,
        feat_ide::METHODS,
        approvals::METHODS,
        feat_access::remote::METHODS, // remote access (local principal only, see policy.rs)
        empties::METHODS,
    ] {
        v.extend_from_slice(extra);
    }
    v
}

/// The advertised methods for this server: the update methods only exist where the host app can update itself
/// (the desktop shell); in a plain browser the Updates card must not appear.
pub(crate) fn advertised_methods_for(ctx: &UiCtx) -> Vec<&'static str> {
    advertised_methods_for_principal(ctx, &Principal::Local)
}

/// Same, limited to what `principal` may call (a phone sees only what its scope allows).
pub(crate) fn advertised_methods_for_principal(ctx: &UiCtx, principal: &Principal) -> Vec<&'static str> {
    let mut v = advertised_methods();
    if ctx.deps.extras.updater.is_none() {
        v.retain(|m| !m.starts_with("polymind.update."));
    }
    // a phone only sees what its scope may call
    policy::advertised_for(principal, v)
}

/// Events the server may emit (advertised in `hello-ok.features.events`).
pub const EVENTS: &[&str] = &[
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
    "config.changed",
    "chat.metadata.changed",
    "agent.identity.changed",
    "users.prefs.changed",
    "health",
    "shutdown",
    "presence",
    "polymind.accounts.changed", // POLYMIND: accounts
    "polymind.github.changed",
    "polymind.local.progress", // POLYMIND: local
    "polymind.local.changed", // POLYMIND: local (settings changed in another window)
    "polymind.council.event", // POLYMIND: council
    "polymind.media.job", // POLYMIND: studio
    "polymind.mcp.status", // POLYMIND: studio
    "skills.changed", // POLYMIND: skills
    "polymind.knowledge.ingest", // POLYMIND: studio
    "polymind.remote.changed", // remote access (local principal only)
    "polymind.remote.confirmation",
    "polymind.channels.changed", // POLYMIND: channels
    "polymind.calendar.updated", // POLYMIND: calendar
    "polymind.ide.file.changed", // POLYMIND: ide
    "polymind.ide.terminal.data",
    "polymind.ide.terminal.exit",
    "polymind.meetings.event", // POLYMIND: meetings
    "polymind.update.progress", // POLYMIND: updates
    "talk.event", // POLYMIND: talk
    "cron", // automation runs
    "cron.inventory.changed", // automation jobs added, changed or removed
    "polymind.grants.changed", // changes.rs: standing grants (local windows only)
    "polymind.templates.changed",
    "polymind.worktrees.changed",
];

/// Successful reply plus an optional hold key to release once the `res` frame was written.
pub struct Reply {
    pub payload: Value,
    pub release: Option<String>,
}

impl From<Value> for Reply {
    fn from(payload: Value) -> Self {
        Self { payload, release: None }
    }
}

pub(crate) fn health_snapshot(ctx: &UiCtx) -> Value {
    json!({ "ok": true, "ts": now(), "defaultAgentId": ctx.default_agent_id() })
}

/// Dispatch for the loopback principal (unrestricted).
pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: Value) -> Result<Reply, RpcError> {
    dispatch_inner(ctx, method, p).await
}

/// Dispatch for any principal. A device is checked against the method policy first (an unclassified method is denied),
/// every denial is written to the audit log, and `approval.resolve` takes the dangerous-approval path.
pub async fn dispatch_as(ctx: &Arc<UiCtx>, principal: &Principal, method: &str, p: Value) -> Result<Reply, RpcError> {
    if let Principal::Device { id, name, .. } = principal {
        if let Err(e) = policy::authorize(principal, method, &p) {
            ctx.remote().record_audit(AuditRecord { device_id: Some(id.clone()), device_name: Some(name.clone()), event: "method_denied", method: Some(method.to_string()), approval_id: None });
            return Err(e);
        }
        // registered projects only (S2-85), host details stripped from the answer (S2-86)
        if let Err(e) = files::device_folder_guard(ctx, method, &p).await {
            ctx.remote().record_audit(AuditRecord { device_id: Some(id.clone()), device_name: Some(name.clone()), event: "method_denied", method: Some(method.to_string()), approval_id: None });
            return Err(e);
        }
        if method == "approval.resolve" {
            return approvals::resolve_as(ctx, principal, &p).await.map(Reply::from);
        }
        let mut r = dispatch_inner(ctx, method, p).await?;
        crate::remote::redact_for_device(method, &mut r.payload);
        return Ok(r);
    }
    dispatch_inner(ctx, method, p).await
}

async fn dispatch_inner(ctx: &Arc<UiCtx>, method: &str, p: Value) -> Result<Reply, RpcError> {
    if method.starts_with("polymind.") || polymind_coding::handles(method) || polymind_skills::handles(method) { // POLYMIND: coding also serves fs.listDir, sessions.fork, users.mentionable
        let hit = match polymind_accounts::dispatch(ctx, method, &p).await {
            Some(r) => Some(r),
            None => match polymind_coding::dispatch(ctx, method, &p).await {
                Some(r) => Some(r),
                None => match polymind_council::dispatch(ctx, method, &p).await {
                    Some(r) => Some(r),
                    None => match polymind_local::dispatch(ctx, method, &p).await { // POLYMIND: local
                        Some(r) => Some(r),
                        None => match polymind_studio::dispatch(ctx, method, &p).await {
                            Some(r) => Some(r),
                            None => match polymind_github::dispatch(ctx, method, &p).await {
                                Some(r) => Some(r),
                                None => match polymind_system::dispatch(ctx, method, &p).await {
                                    Some(r) => Some(r),
                                    None => polymind_skills::dispatch(ctx, method, &p).await, // POLYMIND: skills
                                },
                            },
                        },
                    },
                },
            },
        };
        if let Some(r) = hit {
            return r.map(Reply::from);
        }
    }
    if let Some(r) = feat_usage::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_automation::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_channels::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_memory::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_logs::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_meetings::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_access::remote::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_access::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_talk::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_system::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_calendar::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = feat_ide::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = approvals::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    if let Some(r) = empties::answer(method, &p) {
        return r.map(Reply::from);
    }
    if let Some(r) = files::dispatch(ctx, method, &p).await {
        return r.map(Reply::from);
    }
    let v: RpcResult = match method {
        "health" => Ok(health_snapshot(ctx)),
        "status" => Ok(json!({
            "ok": true,
            "ts": now(),
            "uptimeMs": ctx.started.elapsed().as_millis() as u64,
            "version": ctx.cfg.server_version,
            "activeRuns": ctx.deps.engine.active_runs().len(),
        })),
        "chat.send" => return chat::send(ctx, &p).await,
        "chat.history" => chat::history(ctx, &p).await,
        "chat.startup" => chat::startup(ctx, &p).await,
        "chat.abort" => chat::abort(ctx, &p).await,
        "chat.metadata" => chat::metadata(ctx, &p).await,
        "sessions.messages.subscribe" => chat::messages_subscribe(ctx, &p).await,
        "sessions.messages.unsubscribe" => chat::messages_unsubscribe(ctx, &p).await,
        "sessions.list" => sessions::list(ctx, &p).await,
        "sessions.search" => sessions::search(ctx, &p).await,
        "sessions.describe" => sessions::describe(ctx, &p).await,
        "sessions.create" => return sessions::create(ctx, &p).await,
        "sessions.patch" => sessions::patch(ctx, &p).await,
        "sessions.delete" => sessions::delete(ctx, &p).await,
        "sessions.reset" => sessions::reset(ctx, &p).await,
        "sessions.resolve" => sessions::resolve(ctx, &p).await,
        "sessions.abort" => chat::sessions_abort(ctx, &p).await,
        "sessions.subscribe" => sessions::subscribe(ctx, &p).await,
        "sessions.groups.list" => sessions::groups_list(ctx).await,
        "sessions.groups.create" => sessions::groups_create(ctx, &p).await,
        "sessions.groups.rename" => sessions::groups_rename(ctx, &p).await,
        "sessions.groups.delete" => sessions::groups_delete(ctx, &p).await,
        "sessions.groups.put" => sessions::groups_put(ctx, &p).await,
        "agents.list" => agents::agents_list(ctx).await,
        "agent.identity.get" => agents::identity_get(ctx, &p).await,
        "models.list" => agents::models_list(ctx).await,
        "models.authStatus" => auth::auth_status(ctx).await,
        "models.authSetApiKey" => auth::set_api_key(ctx, &p).await,
        "models.authLogout" => auth::logout(ctx, &p).await,
        "models.authOrderSet" => auth::order_set(ctx, &p).await,
        "models.probe" => auth::probe(ctx, &p).await,
        "users.self" => users::self_profile(ctx).await,
        "users.list" => users::list(ctx).await,
        "users.setDisplayName" => users::set_display_name(ctx, &p).await,
        "users.prefs.get" => users::prefs_get(ctx, &p).await,
        "users.prefs.set" => users::prefs_set(ctx, &p).await,
        "projects.list" => users::projects_list(ctx).await,
        "projects.register" => users::projects_register(ctx, &p).await,
        "projects.remove" => users::projects_remove(ctx, &p).await,
        "projects.rename" => users::projects_rename(ctx, &p).await,
        "config.get" => config::get(ctx).await,
        "config.set" => config::set(ctx, &p).await,
        "config.patch" => config::patch(ctx, &p).await,
        "config.schema" => config::schema(),
        "tools.effective" => agents::tools_effective(ctx).await,
        "tools.catalog" => agents::tools_catalog(ctx).await,
        "commands.list" => agents::commands_list(ctx).await,
        "approval.resolve" => approvals::resolve(ctx, &p).await,
        "exec.approval.list" => approvals::list(ctx, "exec"),
        "plugin.approval.list" => approvals::list(ctx, "plugin"),
        "openclaw.approval.list" => Ok(json!([])),
        "exec.approvals.get" => approvals::exec_approvals_get(ctx),
        "artifacts.list" => Ok(json!({ "artifacts": [] })),
        "question.list" => Ok(json!({ "questions": [] })),
        "sessions.processes.list" => {
            let key = p.get("key").and_then(|v| v.as_str()).filter(|k| !k.is_empty()).unwrap_or("main");
            Ok(json!({ "sessionId": key, "processes": [], "truncated": false }))
        }
        "presence.activity" => Ok(json!({ "ok": true })),
        "progressCard.get" => Ok(json!({ "card": null })),
        // Updates ship with the desktop app (Tauri updater), not through the gateway.
        "update.status" => Ok(json!({})),
        "cron.list" => {
            let n = |k: &str, d: u64| p.get(k).and_then(|v| v.as_u64()).unwrap_or(d);
            Ok(json!({
                "jobs": [], "total": 0, "offset": n("offset", 0), "limit": n("limit", 50).max(1),
                "hasMore": false, "nextOffset": null, "snapshotRevision": "polymind-empty",
            }))
        }
        "users.listModelAccounts" => Ok(json!({
            "profileId": p.get("profileId").and_then(|v| v.as_str()).unwrap_or("main"),
            "accounts": [], "links": [],
        })),
        "users.channelIdentity" => Ok(json!({ "status": "ready", "accounts": [] })),
        "channels.status" => Ok(json!({
            "ts": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
            "channelOrder": [], "channelLabels": {}, "channels": {},
            "channelAccounts": {}, "channelDefaultAccountId": {},
        })),
        "users.github.status" => Ok(json!({
            "personal": {
                "state": "disconnected", "generation": null, "account": null,
                "accessExpiresAtMs": null, "refreshState": "not_applicable", "pending": null,
            },
            "system": json!({
            "source": "system-detected", "credentialKind": "native", "credentialState": "unavailable",
            "account": null, "gitAuthor": { "name": null, "email": null }, "evidence": "none",
            "accessExpiresAtMs": null, "refreshState": "not_applicable", "oauthScopes": [],
            "repositoryGrants": "unknown",
        }),
        })),
        "tools.github.status" => Ok(json!({
            "agentId": p.get("agentId").and_then(|v| v.as_str()).unwrap_or("main"),
            "selectedScope": p.get("selectedScope").cloned().unwrap_or(json!("system")),
            "selected": { "scope": p.get("selectedScope").cloned().unwrap_or(json!("system")), "configured": false, "identity": null },
            "effective": json!({
            "source": "system-detected", "credentialKind": "native", "credentialState": "unavailable",
            "account": null, "gitAuthor": { "name": null, "email": null }, "evidence": "none",
            "accessExpiresAtMs": null, "refreshState": "not_applicable", "oauthScopes": [],
            "repositoryGrants": "unknown",
        }),
        })),
        "talk.catalog" => Ok(json!({
            "modes": [], "transports": [], "brains": [],
            "speech": { "providers": [] },
            "transcription": { "providers": [] },
            "realtime": { "providers": [] },
        })),
        "talk.config" => Ok(json!({ "config": {} })),
        other => {
            note_unknown_method(other);
            Err(RpcError::unknown_method(&loggable_method(other)))
        }
    };
    v.map(Reply::from)
}

/// Most distinct unknown method names logged per process (a client sending random names cannot fill the log).
const MAX_UNKNOWN_LOGGED: usize = 64;

/// A method name as it may appear in a log line or an error: control characters (line breaks that could forge a log
/// line) are escaped and the name is cut to 80 characters.
fn loggable_method(method: &str) -> String {
    let mut out = String::new();
    for (i, c) in method.chars().enumerate() {
        if i >= 80 {
            out.push('…');
            break;
        }
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}') {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// Log each method the UI asked for that Polymind does not implement, once per process, so gaps show up in the log
/// instead of only as an error toast. Names are escaped and cut, and at most [`MAX_UNKNOWN_LOGGED`] are logged.
fn note_unknown_method(method: &str) {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashSet::new()));
    let shown = loggable_method(method);
    let fresh = seen.lock().map(|mut s| s.len() < MAX_UNKNOWN_LOGGED && s.insert(shown.clone())).unwrap_or(false);
    if fresh {
        tracing::warn!(target: "pm_ui_server::unknown_method", "UI called unimplemented method {shown}");
    }
}

#[cfg(test)]
mod unknown_method_tests {
    use super::*;

    #[test]
    fn unknown_method_names_cannot_forge_log_lines() {
        let m = loggable_method("x\nERROR fake line\r\u{202E}");
        assert!(!m.contains('\n') && !m.contains('\r') && !m.contains('\u{202E}'), "{m}");
        assert!(m.starts_with("x\\u{a}ERROR"), "{m}");
        assert_eq!(loggable_method(&"a".repeat(500)).chars().count(), 81);
        assert_eq!(loggable_method("sessions.list"), "sessions.list");
    }
}
