//! One connection: challenge -> connect -> hello-ok -> request/event loop.
//!
//! The transport is a [`FrameIo`] (the loopback WebSocket, or a channel pair for a phone session that arrives through the
//! relay tunnel) and the caller is a [`Principal`]. `Principal::Local` behaves exactly as before.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::WebSocket;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};

use crate::ctx::UiCtx;
use crate::frameio::{FrameIo, Inbound, WsIo};
use crate::methods;
use crate::policy::{self, Principal, TokenBucket};
use crate::remote::{codes, AuditRecord};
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
/// Simultaneous phone sessions (`MAX_PHONE_SESSIONS_PER_DESKTOP`); they do not count against [`MAX_CONNECTIONS`].
pub(crate) const MAX_REMOTE_SESSIONS: usize = 8;
const SCOPES: [&str; 6] = ["operator.admin", "operator.read", "operator.write", "operator.approvals", "operator.pairing", "operator.talk.secrets"];

/// Constant-time byte comparison.
pub(crate) fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    // `(a.len() ^ b.len()) as u8` would drop the high bits: lengths 64 and 320 would compare "equal" on length.
    let mut diff = u8::from(a.len() != b.len());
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

fn hello_ok(ctx: &UiCtx, conn_id: &str, principal: &Principal) -> Value {
    let default_agent = ctx.default_agent_id();
    let addr = ctx.local_addr();
    let state_dir = ctx.cfg.data_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
    let mut v = json!({
        "type": "hello-ok",
        "protocol": PROTOCOL,
        "server": {
            "version": ctx.cfg.server_version,
            "buildId": ctx.boot_id,
            "connId": conn_id,
            "controlUiBuildSource": "configured",
        },
        "features": { "methods": methods::advertised_methods_for_principal(ctx, principal), "events": methods::EVENTS, "capabilities": [] },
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
    });
    if let Principal::Device { scope, .. } = principal {
        // a phone learns nothing about local paths, is told its real scopes and only the events it receives
        v["snapshot"]["bindHost"] = json!("");
        v["snapshot"]["configPath"] = json!("");
        v["snapshot"]["stateDir"] = json!("");
        v["auth"] = json!({ "method": "device", "role": "operator", "scopes": policy::gateway_scopes(*scope), "roleAllowsAdmin": false, "recoveryScope": "polymind-remote" });
        v["features"]["events"] = json!(policy::DEVICE_EVENTS);
    }
    v
}

async fn close(io: &mut dyn FrameIo, code: u16, reason: &str) {
    io.close(code, reason).await;
}

async fn send_text(io: &mut dyn FrameIo, s: String) -> bool {
    io.send_text(s).await
}

fn parse_req(text: &str) -> Option<(String, String, Value)> {
    match classify_frame(text) {
        Frame::Req(id, method, params) => Some((id, method, params)),
        _ => None,
    }
}

/// What a text frame from the client is.
#[derive(Debug, PartialEq)]
enum Frame {
    Req(String, String, Value),
    /// Valid JSON that is not a usable request but names its id: answered with INVALID_REQUEST.
    BadReq(String),
    /// Valid JSON that is not a request and has no id (a stray `res`/`event` frame): ignored.
    Other,
    /// Not JSON at all (or a lone surrogate): the connection is closed with 1007.
    Malformed,
}

fn classify_frame(text: &str) -> Frame {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Frame::Malformed };
    let id = v.get("id").and_then(Value::as_str).map(str::to_string);
    let is_req = v.get("type").and_then(Value::as_str) == Some("req");
    match (id, v.get("method").and_then(Value::as_str)) {
        (Some(id), Some(m)) if is_req && !m.is_empty() => Frame::Req(id, m.to_string(), v.get("params").cloned().unwrap_or(Value::Null)),
        (Some(id), _) if is_req || v.get("type").is_none() => Frame::BadReq(id),
        _ => Frame::Other,
    }
}

/// Does this screen run in Turkish (from the `connect` params)?
fn connection_turkish(locale: Option<&str>) -> bool {
    locale.is_some_and(|l| l.to_ascii_lowercase().starts_with("tr"))
}

struct ConnGuard(Arc<UiCtx>, bool);
impl Drop for ConnGuard {
    fn drop(&mut self) {
        let counter = if self.1 { &self.0.remote_conns } else { &self.0.conns };
        counter.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ConnGuard {
    /// Take one of the `cap` slots of the counter, or `None` when they are all used.
    fn take(ctx: &Arc<UiCtx>, is_device: bool) -> Option<ConnGuard> {
        let (counter, cap) = if is_device { (&ctx.remote_conns, MAX_REMOTE_SESSIONS) } else { (&ctx.conns, MAX_CONNECTIONS) };
        if counter.fetch_add(1, Ordering::SeqCst) >= cap {
            counter.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(ConnGuard(ctx.clone(), is_device))
    }
}

/// Local sockets that have not proved the token yet, over all servers of this process. They do not count against
/// [`MAX_CONNECTIONS`] (S2-75: idle sockets of another program must not lock the real window out), so they have a cap of
/// their own; each one is also closed after [`HANDSHAKE_TIMEOUT`].
static PRE_AUTH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub(crate) const MAX_PRE_AUTH: usize = 256;
/// Largest `connect` frame read before the token is checked (a real one is a few hundred bytes).
pub(crate) const MAX_HANDSHAKE_FRAME: usize = 64 * 1024;

struct PreAuthGuard;
impl PreAuthGuard {
    fn take() -> Option<PreAuthGuard> {
        if PRE_AUTH.fetch_add(1, Ordering::SeqCst) >= MAX_PRE_AUTH {
            PRE_AUTH.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(PreAuthGuard)
    }
}
impl Drop for PreAuthGuard {
    fn drop(&mut self) {
        PRE_AUTH.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The grant the remote-access service holds for this device right now (a scope change applies at once); the one the
/// session started with when it has no opinion.
fn effective_principal(ctx: &UiCtx, principal: &Principal) -> Principal {
    match principal {
        Principal::Device { id, name, .. } => match ctx.remote().live_grant(id) {
            Some(g) => Principal::device(id.clone(), name.clone(), g),
            None => principal.clone(),
        },
        Principal::Local => Principal::Local,
    }
}

fn audit(ctx: &UiCtx, principal: &Principal, event: &'static str) {
    if let Principal::Device { id, name, .. } = principal {
        ctx.remote().record_audit(AuditRecord { device_id: Some(id.clone()), device_name: Some(name.clone()), event, method: None, approval_id: None });
    }
}

struct Done {
    frame: String,
    release: Option<String>,
    bad_approval: bool,
}

/// Run one loopback WebSocket connection to completion.
pub(crate) async fn serve(ctx: Arc<UiCtx>, socket: WebSocket) {
    serve_io(ctx, Box::new(WsIo(socket)), Principal::Local).await;
}

/// Run one connection over any [`FrameIo`] for `principal`. Returns immediately (closing the transport) when the
/// connection cap is reached.
pub(crate) async fn serve_io(ctx: Arc<UiCtx>, mut io: Box<dyn FrameIo>, principal: Principal) {
    let io: &mut dyn FrameIo = &mut *io;
    let mut closing = ctx.closing.subscribe();
    if *closing.borrow_and_update() {
        close(io, 1001, "server stopping").await;
        return;
    }
    let is_device = principal.is_device();
    // A phone proved who it is in the Noise handshake and takes its slot now; a local socket only once it proved the
    // token (below), until then it holds a pre-auth slot.
    let mut _guard = None;
    let mut pre_auth = None;
    if is_device {
        let Some(g) = ConnGuard::take(&ctx, true) else {
            close(io, 1013, "too many connections").await;
            return;
        };
        _guard = Some(g);
    } else {
        let Some(g) = PreAuthGuard::take() else {
            close(io, 1013, "too many connections").await;
            return;
        };
        pre_auth = Some(g);
    }
    let conn_id = uuid::Uuid::new_v4().to_string();
    // Subscribe before hello so no event is missed between hello-ok and the first loop iteration.
    let mut events = ctx.deps.hub.subscribe();

    let challenge = json!({ "nonce": uuid::Uuid::new_v4().to_string(), "ts": now(), "capabilities": [] });
    if !send_text(io, event_frame("connect.challenge", &challenge)).await {
        return;
    }

    // ---- handshake
    let first = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        loop {
            match io.recv().await {
                Inbound::Text(t) => return Some(t),
                Inbound::Ping(_) | Inbound::Pong => continue,
                Inbound::Other | Inbound::Closed => return None,
            }
        }
    })
    .await;
    let Ok(Some(text)) = first else {
        close(io, 1008, "handshake timeout").await;
        return;
    };
    if !is_device && text.len() > MAX_HANDSHAKE_FRAME {
        close(io, 1009, "handshake too big").await;
        return;
    }
    let Some((id, method, params)) = parse_req(&text) else {
        close(io, 1008, "invalid handshake").await;
        return;
    };
    if method != "connect" {
        let _ = send_text(io, res_err(&id, &RpcError::invalid("invalid handshake: first request must be connect"))).await;
        close(io, 1008, "invalid handshake").await;
        return;
    }
    // A device authenticated in the Noise handshake; its `auth.token` is ignored.
    if is_device {
        // (nothing to check)
    } else if let Err(e) = check_auth(&ctx, &params) {
        // Slow down guessing; the token has 256 bits, this only keeps a local process from hammering the socket.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = send_text(io, res_err(&id, &e)).await;
        close(io, 1008, "unauthorized").await;
        return;
    }
    if !is_device {
        drop(pre_auth.take());
        let Some(g) = ConnGuard::take(&ctx, false) else {
            close(io, 1013, "too many connections").await;
            return;
        };
        _guard = Some(g);
    }
    let min = params.get("minProtocol").and_then(Value::as_u64).unwrap_or(PROTOCOL);
    let max = params.get("maxProtocol").and_then(Value::as_u64).unwrap_or(PROTOCOL);
    if min > PROTOCOL || max < PROTOCOL {
        let _ = send_text(io, res_err(&id, &RpcError::invalid(format!("protocol mismatch: server speaks {PROTOCOL}")))).await;
        close(io, 1002, "protocol mismatch").await;
        return;
    }
    ctx.load_agents().await;
    // POLYMIND: devices (list of connected UI clients; the Devices page can ask one to leave)
    let mut info = crate::clients::info_from_connect(&conn_id, &params, None, now());
    if let Principal::Device { id: device_id, name, .. } = &principal {
        let turkish = connection_turkish(info.locale.as_deref());
        info.label = if turkish { format!("{name} (aktarıcı üzerinden)") } else { format!("{name} (via relay)") };
        info.mode = "remote".into();
        info.device_id = device_id.clone();
    }
    let turkish = connection_turkish(info.locale.as_deref());
    let client = crate::clients::register(&ctx.boot_id, info);
    if !send_text(io, res_ok(&id, hello_ok(&ctx, &conn_id, &principal))).await {
        return;
    }
    crate::clients::broadcast_presence(&ctx); // POLYMIND: devices
    audit(&ctx, &principal, "connected");

    // ---- main loop
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Done>();
    let mut tick = tokio::time::interval(Duration::from_millis(ctx.cfg.tick_interval_ms.max(50)));
    tick.tick().await;
    let mut approval_failures = 0u32;
    let mut bucket = is_device.then(|| TokenBucket::new(policy::RATE_PER_SEC, policy::RATE_BURST, Instant::now()));
    let mut last_rate_audit: Option<Instant> = None;
    let idle = tokio::time::sleep(IDLE_TIMEOUT);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            incoming = io.recv() => {
                idle.as_mut().reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
                match incoming {
                    Inbound::Text(t) => {
                        if is_device && t.len() > policy::REMOTE_MAX_MESSAGE {
                            close(io, 1009, "message too big").await;
                            break;
                        }
                        let (id, method, params) = match classify_frame(&t) {
                            Frame::Req(id, method, params) => (id, method, params),
                            Frame::BadReq(id) => {
                                let e = RpcError::invalid("malformed request: a request needs type \"req\", an id and a method").with_detail_code("malformed_request");
                                let _ = done_tx.send(Done { frame: res_err(&id, &e), release: None, bad_approval: false });
                                continue;
                            }
                            Frame::Other => continue,
                            Frame::Malformed => {
                                close(io, 1007, "malformed frame").await;
                                break;
                            }
                        };
                        // a phone revoked on this computer runs nothing more, not even in the moment before its
                        // session is closed
                        if let Principal::Device { id: device_id, .. } = &principal {
                            if ctx.remote().device_revoked(device_id) {
                                let e = RpcError::new(codes::METHOD_DENIED, "this device was removed on the computer").with_detail_code("device_revoked");
                                let _ = send_text(io, res_err(&id, &e)).await;
                                audit(&ctx, &principal, "method_denied");
                                close(io, 1008, "device revoked").await;
                                break;
                            }
                        }
                        if let Some(b) = bucket.as_mut() {
                            if let Err(wait) = b.take(Instant::now()) {
                                let mut e = RpcError::new(codes::RATE_LIMITED, "too many requests, slow down").with_detail_code(codes::RATE_LIMITED);
                                e.retryable = Some(true);
                                e.retry_after_ms = Some(wait.as_millis() as u64 + 1);
                                if last_rate_audit.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
                                    last_rate_audit = Some(Instant::now());
                                    audit(&ctx, &principal, "rate_limited");
                                }
                                let _ = done_tx.send(Done { frame: res_err(&id, &e), release: None, bad_approval: false });
                                continue;
                            }
                        }
                        let ctx2 = ctx.clone();
                        let tx = done_tx.clone();
                        let who = effective_principal(&ctx, &principal);
                        tokio::spawn(async move {
                            let is_approval = method == "approval.resolve";
                            let d = match crate::translate::with_request_language(turkish, methods::dispatch_as(&ctx2, &who, &method, params)).await {
                                Ok(r) => {
                                    crate::logcap::note_rpc_ok(&ctx2.boot_id); // POLYMIND: logs (Debug page)
                                    Done { frame: res_ok(&id, r.payload), release: r.release, bad_approval: false }
                                }
                                Err(e) => {
                                    crate::logcap::note_rpc_error(&ctx2.boot_id, &method, &e.code, &e.message); // POLYMIND: logs (Debug page)
                                    // waiting for the desktop is not a failed attempt
                                    Done { frame: res_err(&id, &e), release: None, bad_approval: is_approval && e.code != codes::NEEDS_DESKTOP_CONFIRM }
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
                    Inbound::Ping(p) => { io.send_pong(p).await; }
                    Inbound::Closed => break,
                    Inbound::Pong | Inbound::Other => {}
                }
            }
            Some(d) = done_rx.recv() => {
                let ok = send_text(io, d.frame).await;
                if let Some(k) = d.release {
                    ctx.release_hold(&k);
                }
                if d.bad_approval {
                    approval_failures += 1;
                    if approval_failures >= MAX_APPROVAL_FAILURES {
                        close(io, 1008, "too many failed approvals").await;
                        break;
                    }
                }
                if !ok { break; }
            }
            ev = events.recv() => {
                match ev {
                    Ok(f) => {
                        if !policy::event_allowed(&principal, &f.event) { continue; }
                        if !send_text(io, event_frame(&f.event, &f.payload)).await { break; }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!("UI connection lagged by {n} events; closing so the UI resyncs");
                        close(io, 1013, "slow consumer").await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = client.kicked() => {
                // a phone removed in Remote access (S2-83) closes as revoked, like the relay link's own close
                if let Principal::Device { id: device_id, .. } = &principal {
                    if ctx.remote().device_revoked(device_id) {
                        close(io, 1008, "device revoked").await;
                        break;
                    }
                }
                // POLYMIND: devices (removed on the Devices page)
                close(io, 1000, "removed on the Devices page").await;
                break;
            }
            _ = tick.tick() => {
                if !send_text(io, event_frame("tick", &json!({ "ts": now() }))).await { break; }
            }
            _ = &mut idle => {
                close(io, 1001, "idle timeout").await;
                break;
            }
            _ = async { let _ = closing.wait_for(|c| *c).await; } => {
                close(io, 1001, "server stopping").await;
                break;
            }
        }
    }
    // POLYMIND: devices (the screen is gone: tell the other pages)
    drop(client);
    crate::clients::broadcast_presence(&ctx);
    audit(&ctx, &principal, "disconnected");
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
        // a length difference that is a multiple of 256 must still differ (NUL padding after the real token)
        let token = "0123456789abcdef0123456789abcdef";
        let padded = format!("{token}{}", "\0".repeat(256));
        assert!(!ct_eq(&padded, token));
        assert!(!ct_eq(token, &padded));
    }

    #[test]
    fn parses_requests() {
        let (id, m, p) = parse_req(r#"{"type":"req","id":"1","method":"health","params":{"a":1}}"#).unwrap();
        assert_eq!((id.as_str(), m.as_str(), p["a"].as_i64()), ("1", "health", Some(1)));
        assert!(parse_req(r#"{"type":"res"}"#).is_none());
        assert!(parse_req("nope").is_none());
    }

    #[test]
    fn malformed_frames_are_told_apart() {
        assert_eq!(classify_frame("{nope"), Frame::Malformed);
        // a lone surrogate is not valid JSON text
        assert_eq!(classify_frame(r#"{"type":"req","id":"1","method":"\ud800"}"#), Frame::Malformed);
        assert_eq!(classify_frame(r#"{"type":"req","id":"7"}"#), Frame::BadReq("7".into()));
        assert_eq!(classify_frame(r#"{"type":"req","id":"7","method":""}"#), Frame::BadReq("7".into()));
        assert_eq!(classify_frame(r#"{"id":"8","method":42}"#), Frame::BadReq("8".into()));
        assert_eq!(classify_frame(r#"{"type":"res","id":"9"}"#), Frame::Other);
        assert_eq!(classify_frame("[]"), Frame::Other);
        assert!(matches!(classify_frame(r#"{"type":"req","id":"1","method":"health"}"#), Frame::Req(..)));
        assert!(connection_turkish(Some("tr-TR")) && !connection_turkish(Some("en")) && !connection_turkish(None));
    }
}
