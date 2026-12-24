//! Polymind "access" family of screens, made real for a single-user local desktop app.
//!
//! * `polymind.access.*`   how this Polymind can be reached: the UI access token (masked), allowed origins, open
//!   windows, and the local API server of `pm-gateway` (on/off, port, API keys, MCP endpoint).
//! * `polymind.roles.*`    permission roles (read-only / coder / full / custom) = auto-approve matrix + tool
//!   allowlist, assignable to agents, projects or the global default.
//! * `polymind.apps.*`     one overview of everything connected to Polymind (MCP servers, CLI agents, channels, the
//!   local API, local model runtimes).
//! * `polymind.labs.*`     experimental switches that really change engine behaviour.
//! * `polymind.infra.*`    health of the local services Polymind depends on.
//! * `polymind.portals.*`  export a chat session or a council report as a standalone HTML / Markdown file.
//! * `polymind.workers.*`  background (headless) runs started by automations, channels and the council: list, stop.
//!
//! Owned by one feature; other code only calls `dispatch` / `METHODS` from `methods/mod.rs`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Map, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

mod access;
mod apps;
mod infra;
mod labs;
mod portals;
pub(crate) mod remote;
pub(crate) mod roles;
mod workers;

/// Methods this module answers (advertised in the hello frame).
pub const METHODS: &[&str] = &[
    "polymind.access.get",
    "polymind.access.token.reveal",
    "polymind.access.api.set",
    "polymind.access.api.keys.create",
    "polymind.access.api.keys.remove",
    "polymind.roles.list",
    "polymind.roles.save",
    "polymind.roles.delete",
    "polymind.roles.assign",
    "polymind.roles.unassign",
    "polymind.apps.list",
    "polymind.labs.list",
    "polymind.labs.set",
    "polymind.labs.reset",
    "polymind.infra.status",
    "polymind.portals.sources",
    "polymind.portals.list",
    "polymind.portals.export",
    "polymind.portals.read",
    "polymind.portals.delete",
    "polymind.workers.list",
    "polymind.workers.stop",
];

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    // Every connection issues a few ordinary calls first (`health`, `sessions.list`...), so this is where the
    // background pieces of this feature (saved Labs switches, role policy of new sessions) are started, once per server.
    ensure_background(ctx);
    // Every method that no earlier area answers comes by here before it is handled, `chat.send` as well.
    if method == "chat.send" {
        return roles::before_send(ctx, p).await.err().map(Err);
    }
    let r = match method {
        "polymind.access.get" => access::get(ctx).await,
        "polymind.access.token.reveal" => access::reveal(ctx),
        "polymind.access.api.set" => access::api_set(ctx, p).await,
        "polymind.access.api.keys.create" => access::key_create(ctx).await,
        "polymind.access.api.keys.remove" => access::key_remove(ctx, p).await,
        "polymind.roles.list" => roles::list(ctx).await,
        "polymind.roles.save" => roles::save(ctx, p).await,
        "polymind.roles.delete" => roles::delete(ctx, p).await,
        "polymind.roles.assign" => roles::assign(ctx, p).await,
        "polymind.roles.unassign" => roles::unassign(ctx, p).await,
        "polymind.apps.list" => apps::list(ctx).await,
        "polymind.labs.list" => labs::list(ctx).await,
        "polymind.labs.set" => labs::set(ctx, p).await,
        "polymind.labs.reset" => labs::reset(ctx, p).await,
        "polymind.infra.status" => infra::status(ctx).await,
        "polymind.portals.sources" => portals::sources(ctx).await,
        "polymind.portals.list" => portals::list(ctx).await,
        "polymind.portals.export" => portals::export(ctx, p).await,
        "polymind.portals.read" => portals::read(ctx, p).await,
        "polymind.portals.delete" => portals::delete(ctx, p).await,
        "polymind.workers.list" => workers::list(ctx).await,
        "polymind.workers.stop" => workers::stop(ctx, p).await,
        _ => return None,
    };
    Some(r)
}

// ------------------------------------------------------------------ shared helpers

/// Servers whose background pieces are already running (by boot id).
fn started() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Number of event-hub receivers this module holds for `ctx` (they must not be counted as open windows).
pub(crate) fn own_receivers(ctx: &UiCtx) -> usize {
    usize::from(started().lock().unwrap_or_else(|e| e.into_inner()).contains(&ctx.boot_id))
}

fn ensure_background(ctx: &Arc<UiCtx>) {
    {
        let mut s = started().lock().unwrap_or_else(|e| e.into_inner());
        if !s.insert(ctx.boot_id.clone()) {
            return;
        }
    }
    roles::settle_new_children(ctx);
    let weak = Arc::downgrade(ctx);
    let mut rx = ctx.deps.hub.subscribe();
    // Saved Labs switches are applied once, then every new session gets the role policy of its agent / project.
    let c = ctx.clone();
    tokio::spawn(async move {
        labs::apply_saved(&c).await;
    });
    tokio::spawn(async move {
        // chats an automation or a channel made before the first window came
        if let Some(ctx) = weak.upgrade() {
            roles::catch_up(&ctx).await;
        }
        loop {
            match rx.recv().await {
                Ok(frame) => {
                    if frame.event != "sessions.changed" {
                        continue;
                    }
                    let Some(ctx) = weak.upgrade() else { return };
                    if frame.payload.get("reason").and_then(Value::as_str) == Some("run-start") {
                        if let Some(key) = frame.payload.get("sessionKey").and_then(Value::as_str) {
                            roles::on_run_started(&ctx, key).await;
                        }
                    }
                    if let Some(id) = frame.payload.get("sessionId").and_then(Value::as_str) {
                        let created = frame.payload.get("reason").and_then(Value::as_str) == Some("created");
                        roles::on_session_announced(&ctx, id, created).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let Some(ctx) = weak.upgrade() else { return };
                    roles::catch_up(&ctx).await;
                }
                Err(_) => return,
            }
            if weak.strong_count() == 0 {
                return;
            }
        }
    });
}

/// `abcd…wxyz` form of a secret; never more than 8 characters of it.
pub(crate) fn mask(secret: &str) -> String {
    let n = secret.chars().count();
    if n <= 8 {
        return "••••".into();
    }
    let head: String = secret.chars().take(3).collect();
    let tail: String = secret.chars().skip(n - 4).collect();
    format!("{head}…{tail}")
}

/// Stable short id of a secret (first 8 hex of its SHA-256): lets the UI name a key without ever holding it.
pub(crate) fn fingerprint(secret: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(secret.as_bytes());
    d.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

pub(crate) async fn kv_object(ctx: &UiCtx, key: &str) -> Map<String, Value> {
    match ctx.deps.store.kv_get(key).await {
        Ok(Some(Value::Object(m))) => m,
        _ => Map::new(),
    }
}

pub(crate) async fn kv_put(ctx: &UiCtx, key: &str, v: Map<String, Value>) -> Result<(), RpcError> {
    ctx.deps.store.kv_set(key, &Value::Object(v)).await?;
    Ok(())
}

/// Folder this feature writes into (`<data dir>/<name>`, or a temp folder when the server has no data dir).
pub(crate) fn data_subdir(ctx: &UiCtx, name: &str) -> std::path::PathBuf {
    match &ctx.cfg.data_dir {
        Some(d) => d.join(name),
        None => std::env::temp_dir().join(format!("polymind-{name}")),
    }
}

pub(crate) fn changed(ctx: &UiCtx, what: &str) {
    ctx.emit_event("config.changed", json!({ "reason": what, "ts": now() }));
}
