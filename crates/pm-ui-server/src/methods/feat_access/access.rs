//! `polymind.access.*`: how this Polymind can be reached.

use std::sync::Arc;

use pm_types::GatewayConfig;
use serde_json::{json, Value};

use super::{fingerprint, mask, own_receivers};
use crate::ctx::UiCtx;
use crate::wire::*;

pub(super) async fn get(ctx: &Arc<UiCtx>) -> RpcResult {
    let port = ctx.local_addr().map(|a| a.port());
    let builtin: Vec<String> = match port {
        Some(p) => vec![format!("http://127.0.0.1:{p}"), format!("http://localhost:{p}"), format!("http://[::1]:{p}")],
        None => vec![],
    }
    .into_iter()
    .chain(["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"].map(String::from))
    .collect();
    let windows = ctx.deps.hub.client_count().saturating_sub(own_receivers(ctx));
    Ok(json!({
        "ui": {
            "url": port.map(|p| format!("http://127.0.0.1:{p}")),
            "port": port,
            "bind": ctx.cfg.bind.to_string(),
            "tokenMasked": mask(&ctx.token),
            "tokenLength": ctx.token.chars().count(),
            // A token given by the host (kept in the keychain) survives restarts, a random one is new on every start.
            "tokenPersistent": ctx.cfg.token.is_some(),
            "windows": windows,
            "uptimeMs": ctx.started.elapsed().as_millis() as u64,
        },
        "origins": { "builtin": builtin, "extra": ctx.cfg.allowed_origins },
        "api": api_value(ctx).await,
        "remote": remote_summary(ctx).await,
    }))
}

/// Short remote-access summary beside `ui`, `origins` and `api` (details: `polymind.remote.status`).
async fn remote_summary(ctx: &UiCtx) -> Value {
    let st = ctx.remote().status().await;
    json!({
        "available": st.available,
        "signedIn": st.signed_in,
        "enabled": st.enabled,
        "link": st.link,
        "phonesTotal": st.phones_total,
        "phonesOnline": st.phones_online,
        "pendingConfirmations": crate::methods::pending_confirmation_count(ctx),
    })
}

/// The UI already holds the token (it connected with it); this lets the user copy it on purpose. Asking for it is
/// a separate call so the page never carries it until the user confirms.
pub(super) fn reveal(ctx: &Arc<UiCtx>) -> RpcResult {
    Ok(json!({ "token": ctx.token }))
}

fn keys_value(cfg: &GatewayConfig) -> Vec<Value> {
    cfg.api_keys.iter().map(|k| json!({ "id": fingerprint(k), "masked": mask(k) })).collect()
}

pub(super) async fn api_value(ctx: &UiCtx) -> Value {
    let Some(gw) = &ctx.deps.gateway else {
        return json!({ "available": false });
    };
    let cfg = gw.config().await;
    let st = gw.status().await;
    let mut endpoints = vec![
        json!({ "id": "openai", "path": "/v1/chat/completions" }),
        json!({ "id": "anthropic", "path": "/v1/messages" }),
        json!({ "id": "models", "path": "/v1/models" }),
    ];
    if cfg.mcp_server {
        endpoints.push(json!({ "id": "mcp", "path": "/mcp" }));
    }
    json!({
        "available": true,
        "enabled": cfg.enabled,
        "host": cfg.host,
        "port": cfg.port,
        "mcpServer": cfg.mcp_server,
        "running": st.running,
        "url": st.url,
        "requestsServed": st.requests_served,
        "error": st.error,
        "keys": keys_value(&cfg),
        "endpoints": endpoints,
    })
}

fn loopback(host: &str) -> bool {
    matches!(host.trim().to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// Turn the local API on or off, move it to another port or toggle its MCP endpoint. Only loopback addresses are
/// accepted: this is a desktop app, the API must never be reachable from the network.
pub(super) async fn api_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = ctx.deps.gateway.clone().ok_or_else(|| RpcError::unavailable("The local API server is not part of this build."))?;
    let _g = ctx.config_lock.lock().await;
    let mut cfg = gw.config().await;
    if let Some(b) = p_bool(p, "enabled") {
        cfg.enabled = b;
    }
    if let Some(b) = p_bool(p, "mcpServer") {
        cfg.mcp_server = b;
    }
    if p_has(p, "port") {
        let port = p_u64(p, "port").filter(|n| (1024..=65535).contains(n)).ok_or_else(|| RpcError::invalid("port must be between 1024 and 65535"))?;
        cfg.port = port as u16;
    }
    if let Some(h) = p_str(p, "host") {
        if !loopback(h) {
            return Err(RpcError::invalid("only a loopback address (127.0.0.1, localhost, ::1) is allowed").with_detail_code("API_HOST_NOT_LOOPBACK"));
        }
        cfg.host = h.to_string();
    }
    // The old listener may need a moment to let go of the port when a client still holds a connection open.
    let mut tries = 0;
    loop {
        match gw.start(cfg.clone(), None).await {
            Ok(_) => break,
            Err(e) if tries < 8 && e.to_string().contains("in use") => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
            Err(e) => {
                // Starting failed (port taken...): the config row is already saved, tell the user why it is not running.
                return Err(RpcError::unavailable(e.to_string()).with_detail_code("API_START_FAILED"));
            }
        }
    }
    super::changed(ctx, "api");
    Ok(json!({ "api": api_value(ctx).await }))
}

/// Make a new API key. The key is returned once and never again: the list only ever shows a masked form.
pub(super) async fn key_create(ctx: &Arc<UiCtx>) -> RpcResult {
    let gw = ctx.deps.gateway.clone().ok_or_else(|| RpcError::unavailable("The local API server is not part of this build."))?;
    let _g = ctx.config_lock.lock().await;
    let mut cfg = gw.config().await;
    if cfg.api_keys.len() >= 20 {
        return Err(RpcError::invalid("20 API keys is the limit, remove one first"));
    }
    let key = format!("pm-{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    cfg.api_keys.push(key.clone());
    gw.set_api_keys(cfg.api_keys).await.map_err(|e| RpcError::unavailable(e.to_string()))?;
    super::changed(ctx, "api");
    Ok(json!({ "key": key, "api": api_value(ctx).await }))
}

pub(super) async fn key_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = ctx.deps.gateway.clone().ok_or_else(|| RpcError::unavailable("The local API server is not part of this build."))?;
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let _g = ctx.config_lock.lock().await;
    let mut cfg = gw.config().await;
    let before = cfg.api_keys.len();
    cfg.api_keys.retain(|k| fingerprint(k) != id);
    if cfg.api_keys.len() == before {
        return Err(RpcError::invalid("unknown key"));
    }
    gw.set_api_keys(cfg.api_keys).await.map_err(|e| RpcError::unavailable(e.to_string()))?;
    super::changed(ctx, "api");
    Ok(json!({ "api": api_value(ctx).await }))
}
