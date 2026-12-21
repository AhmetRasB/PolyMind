//! One WebSocket connection: challenge -> connect -> hello-ok -> request/event loop.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};

use crate::ctx::UiCtx;
use crate::methods;
use crate::wire::*;

const PROTOCOL: u64 = 4;
pub(crate) const MAX_PAYLOAD: usize = 26_214_400;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Sockets that send nothing (no request, no ping) for this long are closed; the UI reconnects on its own.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Maximum simultaneous WebSocket connections.
pub(crate) const MAX_CONNECTIONS: usize = 16;
/// Failed `approval.resolve` calls tolerated per connection before it is closed.
const MAX_APPROVAL_FAILURES: u32 = 10;
const SCOPES: [&str; 6] = ["operator.admin", "operator.read", "operator.write", "operator.approvals", "operator.pairing", "operator.talk.secrets"];

/// Constant-time byte comparison.
pub(crate) fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u8;
    for i in 0..a.len().max(b.len()) {
        diff |= a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0);
    }
    diff == 0
}

fn auth_error(code: &str, msg: &str) -> RpcError {
    RpcError::new("INVALID_REQUEST", msg).with_details(json!({ "code": code, "reason": code, "canRetryWithDeviceToken": false }))
}

fn check_auth(ctx: &UiCtx, params: &Value) -> Result<(), RpcError> {
    let auth = params.get("auth").cloned().unwrap_or(Value::Null);
    let supplied = auth.get("token").and_then(Value::as_str).or_else(|| auth.get("password").and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty());
    match supplied {
        None => Err(auth_error("AUTH_TOKEN_MISSING", "unauthorized: gateway token missing (open the dashboard URL with #token=...)")),
        Some(t) if ct_eq(t, &ctx.token) => Ok(()),
        Some(_) => Err(auth_error("AUTH_TOKEN_MISMATCH", "unauthorized: gateway token mismatch")),
    }
}

fn hello_ok(ctx: &UiCtx, conn_id: &str) -> Value {
    let default_agent = ctx.default_agent_id();
    let addr = ctx.local_addr();
    let state_dir = ctx.cfg.data_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
    json!({
        "type": "hello-ok",
        "protocol": PROTOCOL,
        "server": {
            "version": ctx.cfg.server_version,
            "buildId": ctx.boot_id,
            "connId": conn_id,
            "controlUiBuildSource": "configured",
        },
        "features": { "methods": methods::advertised_methods_for(ctx), "events": methods::EVENTS, "capabilities": [] },
        "snapshot": {
            "presence": [],
            "health": methods::health_snapshot(ctx),
            "stateVersion": { "presence": 0, "health": 0 },
            "uptimeMs": ctx.started.elapsed().as_millis() as u64,
            "sessionDefaults": {
                "defaultAgentId": default_agent,
                "mainKey": "main",
                "mainSessionKey": format!("agent:{default_agent}:main"),
                "scope": "per-sender",
                "modelConfigured": true,
            },
            "authMode": "token",
            "bindHost": addr.map(|a| a.ip().to_string()).unwrap_or_else(|| "127.0.0.1".into()),
            "configPath": ctx.cfg.data_dir.as_ref().map(|d| d.join("config.json").display().to_string()).unwrap_or_default(),
            "stateDir": state_dir,
        },
        "auth": { "method": "token", "role": "operator", "scopes": SCOPES, "roleAllowsAdmin": true, "recoveryScope": "polymind-local" },
        "policy": {
            "maxPayload": MAX_PAYLOAD,
            "maxBufferedBytes": 52_428_800,
            "tickIntervalMs": ctx.cfg.tick_interval_ms,
            "attachments": { "maxCount": 8, "maxBytes": 20_971_520 },
        },
    })
}

async fn close(socket: &mut WebSocket, code: u16, reason: &str) {
    let _ = socket.send(Message::Close(Some(CloseFrame { code, reason: reason.to_string().into() }))).await;
}

async fn send_text(socket: &mut WebSocket, s: String) -> bool {
    socket.send(Message::Text(s.into())).await.is_ok()
}

fn parse_req(text: &str) -> Option<(String, String, Value)> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("req") {
        return None;
    }
    let id = v.get("id").and_then(Value::as_str)?.to_string();
    let method = v.get("method").and_then(Value::as_str)?.to_string();
    Some((id, method, v.get("params").cloned().unwrap_or(Value::Null)))
}

struct ConnGuard(Arc<UiCtx>);
impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.conns.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Done {
    frame: String,
    release: Option<String>,
    bad_approval: bool,
}

/// Run one connection to completion. Returns immediately (closing the socket) when the connection cap is reached.
pub(crate) async fn serve(ctx: Arc<UiCtx>, mut socket: WebSocket) {
    if ctx.conns.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
        ctx.conns.fetch_sub(1, Ordering::SeqCst);
        close(&mut socket, 1013, "too many connections").await;
        return;
    }
    let _guard = ConnGuard(ctx.clone());
    let conn_id = uuid::Uuid::new_v4().to_string();
    // Subscribe before hello so no event is missed between hello-ok and the first loop iteration.
    let mut events = ctx.deps.hub.subscribe();

    let challenge = json!({ "nonce": uuid::Uuid::new_v4().to_string(), "ts": now(), "capabilities": [] });
    if !send_text(&mut socket, event_frame("connect.challenge", &challenge)).await {
        return;
    }

    // ---- handshake
    let first = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        loop {
            match socket.recv().await {
                Some(Ok(Message::Text(t))) => return Some(t.to_string()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => return None,
            }
        }
    })
    .await;
    let Ok(Some(text)) = first else {
        close(&mut socket, 1008, "handshake timeout").await;
        return;
    };
    let Some((id, method, params)) = parse_req(&text) else {
        close(&mut socket, 1008, "invalid handshake").await;
        return;
    };
    if method != "connect" {
        let _ = send_text(&mut socket, res_err(&id, &RpcError::invalid("invalid handshake: first request must be connect"))).await;
        close(&mut socket, 1008, "invalid handshake").await;
        return;
    }
    if let Err(e) = check_auth(&ctx, &params) {
        // Slow down guessing; the token has 256 bits, this only keeps a local process from hammering the socket.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = send_text(&mut socket, res_err(&id, &e)).await;
        close(&mut socket, 1008, "unauthorized").await;
        return;
    }
    let min = params.get("minProtocol").and_then(Value::as_u64).unwrap_or(PROTOCOL);
    let max = params.get("maxProtocol").and_then(Value::as_u64).unwrap_or(PROTOCOL);
    if min > PROTOCOL || max < PROTOCOL {
        let _ = send_text(&mut socket, res_err(&id, &RpcError::invalid(format!("protocol mismatch: server speaks {PROTOCOL}")))).await;
        close(&mut socket, 1002, "protocol mismatch").await;
        return;
    }
    ctx.load_agents().await;
    // POLYMIND: devices (list of connected UI clients; the Devices page can ask one to leave)
    let client = crate::clients::register(&ctx.boot_id, crate::clients::info_from_connect(&conn_id, &params, None, now()));
    if !send_text(&mut socket, res_ok(&id, hello_ok(&ctx, &conn_id))).await {
        return;
    }
    crate::clients::broadcast_presence(&ctx); // POLYMIND: devices

    // ---- main loop
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Done>();
    let mut tick = tokio::time::interval(Duration::from_millis(ctx.cfg.tick_interval_ms.max(50)));
    tick.tick().await;
    let mut approval_failures = 0u32;
    let idle = tokio::time::sleep(IDLE_TIMEOUT);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                idle.as_mut().reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
                match incoming {
                    Some(Ok(Message::Text(t))) => {
                        let Some((id, method, params)) = parse_req(&t) else {
                            continue;
                        };
                        let ctx2 = ctx.clone();
                        let tx = done_tx.clone();
                        tokio::spawn(async move {
                            let is_approval = method == "approval.resolve";
                            let d = match methods::dispatch(&ctx2, &method, params).await {
                                Ok(r) => {
                                    crate::logcap::note_rpc_ok(&ctx2.boot_id); // POLYMIND: logs (Debug page)
                                    Done { frame: res_ok(&id, r.payload), release: r.release, bad_approval: false }
                                }
                                Err(e) => {
                                    crate::logcap::note_rpc_error(&ctx2.boot_id, &method, &e.code, &e.message); // POLYMIND: logs (Debug page)
                                    Done { frame: res_err(&id, &e), release: None, bad_approval: is_approval }
                                }
                            };
                            if let Err(mpsc::error::SendError(d)) = tx.send(d) {
                                // connection is gone: still release held run frames
                                if let Some(k) = d.release {
                                    ctx2.release_hold(&k);
                                }
                            }
                        });
                    }
                    Some(Ok(Message::Ping(p))) => { let _ = socket.send(Message::Pong(p)).await; }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
            Some(d) = done_rx.recv() => {
                let ok = send_text(&mut socket, d.frame).await;
                if let Some(k) = d.release {
                    ctx.release_hold(&k);
                }
                if d.bad_approval {
                    approval_failures += 1;
                    if approval_failures >= MAX_APPROVAL_FAILURES {
                        close(&mut socket, 1008, "too many failed approvals").await;
                        break;
                    }
                }
                if !ok { break; }
            }
            ev = events.recv() => {
                match ev {
                    Ok(f) => {
                        if !send_text(&mut socket, event_frame(&f.event, &f.payload)).await { break; }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!("UI connection lagged by {n} events; closing so the UI resyncs");
                        close(&mut socket, 1013, "slow consumer").await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = client.kicked() => {
                // POLYMIND: devices (removed on the Devices page)
                close(&mut socket, 1000, "removed on the Devices page").await;
                break;
            }
            _ = tick.tick() => {
                if !send_text(&mut socket, event_frame("tick", &json!({ "ts": now() }))).await { break; }
            }
            _ = &mut idle => {
                close(&mut socket, 1001, "idle timeout").await;
                break;
            }
        }
    }
    // POLYMIND: devices (the screen is gone: tell the other pages)
    drop(client);
    crate::clients::broadcast_presence(&ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_compare() {
        assert!(ct_eq("abc", "abc"));
        assert!(!ct_eq("abc", "abd"));
        assert!(!ct_eq("abc", "abcd"));
        assert!(!ct_eq("", "a"));
    }

    #[test]
    fn parses_requests() {
        let (id, m, p) = parse_req(r#"{"type":"req","id":"1","method":"health","params":{"a":1}}"#).unwrap();
        assert_eq!((id.as_str(), m.as_str(), p["a"].as_i64()), ("1", "health", Some(1)));
        assert!(parse_req(r#"{"type":"res"}"#).is_none());
        assert!(parse_req("nope").is_none());
    }
}
