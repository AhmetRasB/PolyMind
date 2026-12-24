//! One connection: challenge -> connect -> hello-ok -> request/event loop.
//!
//! The transport is a [`FrameIo`] (the loopback WebSocket, or a channel pair for a phone session that arrives through the
//! relay tunnel) and the caller is a [`Principal`]. `Principal::Local` behaves exactly as before.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::ws::WebSocket;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot, Notify};

use crate::ctx::UiCtx;
use crate::frameio::{FrameIo, Inbound, WsIo};
use crate::methods;
use crate::policy::{self, Principal, TokenBucket};
use crate::remote::{codes, AuditRecord};
use crate::wire::*;

const PROTOCOL: u64 = 4;
pub(crate) const MAX_PAYLOAD: usize = 26_214_400;
/// The largest file one `chat.send` frame can carry: files travel as base64 inside the frame.
const ATTACHMENT_BYTES: usize = crate::send::attachment_bytes_in(MAX_PAYLOAD);
/// A window tells which language it shows now (`{ locale }`). Answered here, because the language belongs to the
/// connection: `connect` names the first one.
pub(crate) const SET_LANGUAGE: &str = "polymind.window.setLanguage";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Sockets that send nothing (no request, no ping) for this long are closed; the UI reconnects on its own.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// A frame the peer has not taken within this time ends the connection: a stuck or very slow reader must not keep a
/// connection task (and everything queued for it) alive.
#[cfg(not(test))]
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);
#[cfg(test)]
const WRITE_TIMEOUT: Duration = Duration::from_millis(300);
/// Replies per connection that are being worked on or wait to be written. When it is full the connection reads no new
/// request until a reply is written, so a client that sends fast but reads slowly cannot make the server buffer
/// without limit.
const SEND_QUEUE: usize = 64;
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
    let mut advertised = methods::advertised_methods_for_principal(ctx, principal);
    advertised.push(SET_LANGUAGE);
    let mut v = json!({
        "type": "hello-ok",
        "protocol": PROTOCOL,
        "server": {
            "version": ctx.cfg.server_version,
            "buildId": ctx.boot_id,
            "connId": conn_id,
            "controlUiBuildSource": "configured",
        },
        "features": { "methods": advertised, "events": methods::EVENTS, "capabilities": [] },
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
            "attachments": { "maxCount": crate::send::MAX_ATTACHMENTS, "maxBytes": ATTACHMENT_BYTES, "maxImageBytes": ATTACHMENT_BYTES },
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
    let _ = tokio::time::timeout(WRITE_TIMEOUT, io.close(code, reason)).await;
}

/// Send one frame; `false` when the peer is gone or did not take it within [`WRITE_TIMEOUT`].
async fn send_text(io: &mut dyn FrameIo, s: String) -> bool {
    match tokio::time::timeout(WRITE_TIMEOUT, io.send_text(s)).await {
        Ok(ok) => ok,
        Err(_) => {
            tracing::warn!("UI connection did not take a frame within {WRITE_TIMEOUT:?}; closing it");
            false
        }
    }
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

/// Most local sockets that have not proved the token yet. They do not count against [`MAX_CONNECTIONS`] (S2-75: idle
/// sockets of another program must not lock the real window out). When the cap is reached the oldest one is closed, so a
/// program that keeps opening sockets cannot keep the real window out either; each one is also closed after
/// [`HANDSHAKE_TIMEOUT`]. Low enough for a process that may open only 256 files.
pub(crate) const MAX_PRE_AUTH: usize = 64;
/// How long a socket closed for a newer one may take to read the reason.
const EVICTED_CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
/// Largest `connect` frame read before the token is checked (a real one is a few hundred bytes).
pub(crate) const MAX_HANDSHAKE_FRAME: usize = 64 * 1024;

/// The sockets of one server that wait for the token, oldest first.
#[derive(Default)]
pub(crate) struct PreAuthSlots(Mutex<VecDeque<Arc<Notify>>>);

struct PreAuthGuard {
    ctx: Arc<UiCtx>,
    evicted: Arc<Notify>,
}
impl PreAuthGuard {
    fn take(ctx: &Arc<UiCtx>) -> PreAuthGuard {
        let evicted = Arc::new(Notify::new());
        let mut slots = crate::ctx::lk(&ctx.pre_auth.0);
        while slots.len() >= MAX_PRE_AUTH {
            if let Some(oldest) = slots.pop_front() {
                oldest.notify_one();
            }
        }
        slots.push_back(evicted.clone());
        drop(slots);
        PreAuthGuard { ctx: ctx.clone(), evicted }
    }
}
impl Drop for PreAuthGuard {
    fn drop(&mut self) {
        crate::ctx::lk(&self.ctx.pre_auth.0).retain(|n| !Arc::ptr_eq(n, &self.evicted));
    }
}

/// Requests of one connection that change one chat run in the order they were sent: a Stop sent right after a message
/// must find that message, and two messages keep their order. Requests about other chats do not wait.
#[derive(Default)]
struct ChatOrder(HashMap<String, oneshot::Receiver<()>>);

impl ChatOrder {
    fn chat_of(method: &str, params: &Value) -> Option<String> {
        let ordered = matches!(method, "chat.send" | "chat.abort" | "sessions.abort" | "sessions.patch" | "sessions.reset" | "sessions.delete");
        let key = ["sessionKey", "key"].iter().find_map(|k| params.get(*k).and_then(Value::as_str)).filter(|_| ordered)?.trim();
        // the short and the full form of a key name the same chat
        Some(key.strip_prefix("agent:").and_then(|r| r.split_once(':')).map_or(key, |(_, rest)| rest).to_string())
    }

    /// The request's turn: wait for the first part, then keep the second one until the request is answered.
    fn turn(&mut self, method: &str, params: &Value) -> Option<(Option<oneshot::Receiver<()>>, oneshot::Sender<()>)> {
        let chat = Self::chat_of(method, params)?;
        if self.0.len() >= SEND_QUEUE {
            self.0.retain(|_, done| matches!(done.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        }
        let (tx, rx) = oneshot::channel();
        Some((self.0.insert(chat, rx), tx))
    }
}

/// The grant the remote-access service holds for this device right now (a scope change applies at once), or the one the
/// session started with when it has no opinion. The name is the current one too: a phone can be renamed while connected.
fn effective_principal(ctx: &UiCtx, principal: &Principal) -> Principal {
    match principal {
        Principal::Device { id, name, scope, approve_dangerous } => {
            let name = crate::clients::phone_name(&ctx.boot_id, id).unwrap_or_else(|| name.clone());
            match ctx.remote().live_grant(id) {
                Some(g) => Principal::device(id.clone(), name, g),
                None => Principal::Device { id: id.clone(), name, scope: *scope, approve_dangerous: *approve_dangerous },
            }
        }
        Principal::Local => Principal::Local,
    }
}

fn audit(ctx: &UiCtx, principal: &Principal, event: &'static str) {
    if let Principal::Device { id, name, .. } = &effective_principal(ctx, principal) {
        ctx.remote().record_audit(AuditRecord { device_id: Some(id.clone()), device_name: Some(name.clone()), event, method: None, approval_id: None });
    }
}

struct Done {
    frame: String,
    release: Option<String>,
    bad_approval: bool,
}

/// Run one loopback WebSocket connection to completion.
pub(crate) async fn serve(ctx: Arc<UiCtx>, socket: WebSocket, gate: Arc<crate::read_gate::ReadGate>) {
    serve_io(ctx, Box::new(WsIo(socket, Some(gate))), Principal::Local).await;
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
        pre_auth = Some(PreAuthGuard::take(&ctx));
    }
    let conn_id = uuid::Uuid::new_v4().to_string();
    // Subscribe before hello so no event is missed between hello-ok and the first loop iteration.
    let mut events = ctx.deps.hub.subscribe();

    let challenge = json!({ "nonce": uuid::Uuid::new_v4().to_string(), "ts": now(), "capabilities": [] });
    if !send_text(io, event_frame("connect.challenge", &challenge)).await {
        return;
    }

    // ---- handshake
    let evicted = pre_auth.as_ref().map(|g| g.evicted.clone());
    let first = tokio::select! {
        first = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            loop {
                match io.recv().await {
                    Inbound::Text(t) => return Some(t),
                    Inbound::Ping(_) | Inbound::Pong => continue,
                    Inbound::Other | Inbound::Closed => return None,
                }
            }
        }) => Some(first),
        _ = async { match &evicted { Some(n) => n.notified().await, None => std::future::pending().await } } => None,
    };
    let Some(first) = first else {
        // not 1013: the UI words that as "too many windows are open", which is not what happened
        let _ = tokio::time::timeout(EVICTED_CLOSE_TIMEOUT, io.close(1001, "too many unfinished connections")).await;
        return;
    };
    let Ok(Some(text)) = first else {
        if io.cut_before_auth() {
            // more than the pre-auth read budget (read_gate.rs): best effort, the peer may already see the socket end
            close(io, 1009, "handshake too big").await;
        } else {
            close(io, 1008, "handshake timeout").await;
        }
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
        io.authenticated();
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
    let mut turkish = connection_turkish(info.locale.as_deref());
    let mut phone = None;
    if let Principal::Device { id: device_id, name, .. } = &principal {
        // the name the computer has for it now: the session may still carry the one from its pairing
        let known = ctx.remote().list_devices().await.unwrap_or_default().into_iter().find(|d| d.id == *device_id).map(|d| d.name);
        phone = Some(known.filter(|n| !n.is_empty()).unwrap_or_else(|| name.clone()));
        info.mode = "remote".into();
        info.device_id = device_id.clone();
    }
    let client = crate::clients::register_as(&ctx.boot_id, info, phone);
    if !send_text(io, res_ok(&id, hello_ok(&ctx, &conn_id, &principal))).await {
        return;
    }
    crate::clients::broadcast_presence(&ctx); // POLYMIND: devices
    audit(&ctx, &principal, "connected");

    // ---- main loop
    // never full: at most SEND_QUEUE replies are in flight (`queued`), and no request is read while that many are
    let (done_tx, mut done_rx) = mpsc::channel::<Done>(SEND_QUEUE);
    let mut queued = 0usize;
    let mut tick = tokio::time::interval(Duration::from_millis(ctx.cfg.tick_interval_ms.max(50)));
    tick.tick().await;
    let mut approval_failures = 0u32;
    let mut bucket = is_device.then(|| TokenBucket::new(policy::RATE_PER_SEC, policy::RATE_BURST, Instant::now()));
    let mut last_rate_audit: Option<Instant> = None;
    let mut order = ChatOrder::default();
    let idle = tokio::time::sleep(IDLE_TIMEOUT);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            incoming = io.recv(), if queued < SEND_QUEUE => {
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
                                queued += 1;
                                let _ = done_tx.try_send(Done { frame: res_err(&id, &e), release: None, bad_approval: false });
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
                                let text = if turkish { "bu cihaz bilgisayarda kaldırıldı" } else { "this device was removed on the computer" };
                                let e = RpcError::new(codes::METHOD_DENIED, text).with_detail_code("device_revoked");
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
                                queued += 1;
                                let _ = done_tx.try_send(Done { frame: res_err(&id, &e), release: None, bad_approval: false });
                                continue;
                            }
                        }
                        if method == SET_LANGUAGE {
                            let frame = match crate::clients::clean(&params, "locale") {
                                Some(locale) => {
                                    turkish = connection_turkish(Some(&locale));
                                    client.set_locale(&locale);
                                    crate::clients::broadcast_presence(&ctx);
                                    res_ok(&id, json!({ "locale": locale }))
                                }
                                None => {
                                    let text = if turkish { "Pencere dili belirtilmeli." } else { "locale required" };
                                    res_err(&id, &RpcError::invalid(text).with_detail_code("locale_required"))
                                }
                            };
                            queued += 1;
                            let _ = done_tx.try_send(Done { frame, release: None, bad_approval: false });
                            continue;
                        }
                        let turn = order.turn(&method, &params);
                        let ctx2 = ctx.clone();
                        let tx = done_tx.clone();
                        queued += 1;
                        let who = effective_principal(&ctx, &principal);
                        let conn = conn_id.clone();
                        tokio::spawn(async move {
                            let _turn = match turn {
                                Some((before, mine)) => {
                                    if let Some(before) = before {
                                        let _ = before.await;
                                    }
                                    Some(mine)
                                }
                                None => None,
                            };
                            let is_approval = method == "approval.resolve";
                            let d = match crate::translate::with_request_connection(conn, crate::translate::with_request_language(turkish, methods::dispatch_as(&ctx2, &who, &method, params.clone()))).await {
                                Ok(r) => {
                                    crate::logcap::note_rpc_ok(&ctx2.boot_id); // POLYMIND: logs (Debug page)
                                    // other windows learn about the change (grants, templates, worktrees)
                                    crate::changes::after_method(&ctx2, &method, &params, &r.payload);
                                    Done { frame: res_ok(&id, r.payload), release: r.release, bad_approval: false }
                                }
                                Err(e) => {
                                    crate::logcap::note_rpc_error(&ctx2.boot_id, &methods::logged_method(&method, &params), &e.code, &e.message); // POLYMIND: logs (Debug page)
                                    // waiting for the desktop is not a failed attempt
                                    Done { frame: res_err(&id, &e), release: None, bad_approval: is_approval && e.code != codes::NEEDS_DESKTOP_CONFIRM }
                                }
                            };
                            if let Err(mpsc::error::SendError(d)) = tx.send(d).await {
                                // connection is gone: still release held run frames
                                if let Some(k) = d.release {
                                    ctx2.release_hold(&k);
                                }
                            }
                        });
                    }
                    Inbound::Ping(p) => {
                        if tokio::time::timeout(WRITE_TIMEOUT, io.send_pong(p)).await.is_err() { break; }
                    }
                    Inbound::Closed => break,
                    Inbound::Pong | Inbound::Other => {}
                }
            }
            Some(d) = done_rx.recv() => {
                queued = queued.saturating_sub(1);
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
                        if !policy::event_allowed(&principal, &f.event) || !f.is_for(&conn_id) { continue; }
                        if !send_text(io, event_frame(&f.event, f.payload_for(turkish))).await { break; }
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
    audit(&ctx, &principal, "disconnected");
    drop(client);
    crate::clients::broadcast_presence(&ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    /// Providers that offer their catalog models and refuse every chat (these tests make no model call).
    struct Offline(pm_types::ProviderConfig);
    #[async_trait::async_trait]
    impl pm_types::Provider for Offline {
        fn config(&self) -> &pm_types::ProviderConfig {
            &self.0
        }
        async fn list_models(&self) -> Result<Vec<pm_types::ModelInfo>, pm_types::ProviderError> {
            Ok(self.0.default_models.clone())
        }
        async fn chat_stream(&self, _req: pm_types::ChatRequest, _c: pm_types::CancellationToken) -> Result<pm_types::ChatStream, pm_types::ProviderError> {
            Err(pm_types::ProviderError::Network { message: "offline test provider".into() })
        }
    }
    struct NoProviders;
    impl pm_types::ProviderFactory for NoProviders {
        fn build(&self, cfg: &pm_types::ProviderConfig, _key: Option<String>) -> Arc<dyn pm_types::Provider> {
            Arc::new(Offline(cfg.clone()))
        }
    }

    async fn test_ctx() -> Arc<UiCtx> {
        let store = pm_store::SqliteStore::open_in_memory().unwrap();
        let hub = crate::UiEventHub::new();
        let gate = Arc::new(crate::UiPermissionGate::new());
        let router = pm_router::Router::new(store.clone(), Arc::new(pm_router::MemorySecrets::new()), Arc::new(NoProviders), pm_router::Router::builtin_catalog()).await.unwrap();
        let tools: Arc<dyn pm_types::ToolRegistry> = Arc::new(pm_types::StaticTools(vec![]));
        let engine = pm_engine::Engine::new(
            pm_engine::EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
            pm_engine::EngineConfig::default(),
        );
        let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
        let deps = crate::UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
        UiCtx::new(deps, crate::UiConfig { tick_interval_ms: 60_000, ..Default::default() }, "probe-token".into())
    }

    /// How the probe's peer reads: at once, slowly, or not at all once the handshake is done.
    #[derive(Clone, Copy)]
    enum Reader {
        Slow(Duration),
        Stuck,
    }

    #[derive(Default)]
    struct Seen {
        received: AtomicUsize,
        replies: AtomicUsize,
        max_outstanding: AtomicUsize,
        closed: Mutex<Option<u16>>,
        frames: Mutex<Vec<String>>,
    }

    /// A transport whose reader is slow or stuck after `hello-ok`, counting requests read and replies written.
    struct ProbeIo {
        rx: mpsc::Receiver<String>,
        reader: Reader,
        sent: usize,
        seen: Arc<Seen>,
    }

    #[async_trait::async_trait]
    impl FrameIo for ProbeIo {
        async fn recv(&mut self) -> Inbound {
            match self.rx.recv().await {
                Some(t) => {
                    self.seen.received.fetch_add(1, Ordering::SeqCst);
                    Inbound::Text(t)
                }
                None => std::future::pending().await,
            }
        }
        async fn send_text(&mut self, text: String) -> bool {
            self.sent += 1;
            self.seen.frames.lock().unwrap().push(text.clone());
            // challenge and hello-ok go through at once
            if self.sent > 2 {
                match self.reader {
                    Reader::Slow(d) => tokio::time::sleep(d).await,
                    Reader::Stuck => std::future::pending::<()>().await,
                }
                if text.contains("\"type\":\"res\"") {
                    let replies = self.seen.replies.fetch_add(1, Ordering::SeqCst) + 1;
                    // requests of the probe (the connect is not counted in either) read but not yet answered
                    let open = self.seen.received.load(Ordering::SeqCst).saturating_sub(1 + replies);
                    self.seen.max_outstanding.fetch_max(open, Ordering::SeqCst);
                }
            }
            true
        }
        async fn send_pong(&mut self, _payload: Vec<u8>) {}
        async fn close(&mut self, code: u16, _reason: &str) {
            self.seen.closed.lock().unwrap().get_or_insert(code);
        }
    }

    fn probe(reader: Reader, requests: usize) -> (ProbeIo, Arc<Seen>, mpsc::Sender<String>) {
        probe_in(reader, requests, "en")
    }

    fn probe_in(reader: Reader, requests: usize, locale: &str) -> (ProbeIo, Arc<Seen>, mpsc::Sender<String>) {
        let (tx, rx) = mpsc::channel(requests + 2);
        let seen = Arc::new(Seen::default());
        let connect = json!({ "type": "req", "id": "c", "method": "connect", "params": { "minProtocol": 4, "maxProtocol": 4, "locale": locale, "auth": { "token": "probe-token" } } });
        tx.try_send(connect.to_string()).unwrap();
        for i in 0..requests {
            tx.try_send(json!({ "type": "req", "id": format!("r{i}"), "method": "health", "params": {} }).to_string()).unwrap();
        }
        (ProbeIo { rx, reader, sent: 0, seen: seen.clone() }, seen, tx)
    }

    /// A client that sends many requests and reads slowly: the server stops reading at SEND_QUEUE replies in flight
    /// instead of buffering every reply, and still answers all of them.
    #[tokio::test]
    async fn a_slow_reader_gets_backpressure_not_a_growing_queue() {
        let ctx = test_ctx().await;
        let n = 300;
        let (io, seen, _tx) = probe(Reader::Slow(Duration::from_millis(2)), n);
        let task = tokio::spawn(serve_io(ctx, Box::new(io), Principal::Local));
        for _ in 0..1000 {
            if seen.replies.load(Ordering::SeqCst) >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(seen.replies.load(Ordering::SeqCst), n, "every request is answered");
        let max = seen.max_outstanding.load(Ordering::SeqCst);
        assert!(max <= SEND_QUEUE + 1, "{max} replies were waiting (limit {SEND_QUEUE})");
        task.abort();
    }

    /// A change in one window reaches the others: tab A deletes a template, tab B is told without asking.
    #[tokio::test]
    async fn a_template_deleted_in_one_window_is_announced_to_the_other() {
        let ctx = test_ctx().await;
        let (b_io, b_seen, _b_tx) = probe(Reader::Slow(Duration::ZERO), 0);
        let b = tokio::spawn(serve_io(ctx.clone(), Box::new(b_io), Principal::Local));
        let (a_io, a_seen, a_tx) = probe(Reader::Slow(Duration::ZERO), 0);
        let a = tokio::spawn(serve_io(ctx, Box::new(a_io), Principal::Local));
        for _ in 0..200 {
            if a_seen.frames.lock().unwrap().len() >= 2 && b_seen.frames.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        a_tx.send(json!({ "type": "req", "id": "d", "method": "polymind.templates.delete", "params": { "id": "t1" } }).to_string()).await.unwrap();
        let mut told = None;
        for _ in 0..300 {
            told = b_seen.frames.lock().unwrap().iter().find(|f| f.contains(&format!("\"event\":\"{}\"", crate::changes::TEMPLATES_CHANGED))).cloned();
            if told.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let told: Value = serde_json::from_str(&told.expect("window B was not told")).unwrap();
        assert_eq!(told["event"], crate::changes::TEMPLATES_CHANGED, "{told}");
        assert_eq!((told["payload"]["reason"].as_str(), told["payload"]["id"].as_str()), (Some("delete"), Some("t1")));
        a.abort();
        b.abort();
    }

    /// A Turkish window stays Turkish after an English one connects: each gets a broadcast in its own language.
    #[tokio::test]
    async fn broadcasts_follow_each_windows_language() {
        let ctx = test_ctx().await;
        let (tr_io, tr_seen, _t) = probe_in(Reader::Slow(Duration::ZERO), 0, "tr-TR");
        let tr_task = tokio::spawn(serve_io(ctx.clone(), Box::new(tr_io), Principal::Local));
        let (en_io, en_seen, _e) = probe_in(Reader::Slow(Duration::ZERO), 0, "en-US");
        let en_task = tokio::spawn(serve_io(ctx.clone(), Box::new(en_io), Principal::Local));
        for _ in 0..200 {
            if tr_seen.frames.lock().unwrap().len() >= 2 && en_seen.frames.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // a broadcast built in English (as when the English window connected last): the Turkish one still reads Turkish
        let f = crate::OutFrame::new("agent", json!({ "data": { "message": "Checkpoint restored" } }));
        ctx.emit(crate::translate::in_both(f, false, |p| p["data"]["message"] = json!("Kontrol noktası geri yüklendi")));
        let got = |seen: &Seen| seen.frames.lock().unwrap().iter().find(|f| f.contains("\"event\":\"agent\"")).cloned();
        for _ in 0..200 {
            if got(&tr_seen).is_some() && got(&en_seen).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(got(&tr_seen).expect("TR window got nothing").contains("Kontrol noktası geri yüklendi"));
        assert!(got(&en_seen).expect("EN window got nothing").contains("Checkpoint restored"));
        tr_task.abort();
        en_task.abort();
    }

    /// Waits until a frame that contains all of `parts` was sent to the probe.
    async fn frame_with(seen: &Seen, parts: &[&str]) -> Value {
        for _ in 0..1000 {
            if let Some(f) = seen.frames.lock().unwrap().iter().find(|f| parts.iter().all(|p| f.contains(p))) {
                return serde_json::from_str(f).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no frame with {parts:?}: {:?}", seen.frames.lock().unwrap());
    }

    fn req(id: &str, method: &str, params: Value) -> String {
        json!({ "type": "req", "id": id, "method": method, "params": params }).to_string()
    }

    /// qa7 system 5: a window that switches its language gets the server's texts in the new one on the same socket.
    #[tokio::test]
    async fn a_language_switch_applies_to_the_open_connection() {
        let ctx = test_ctx().await;
        let (io, seen, tx) = probe(Reader::Slow(Duration::ZERO), 0);
        let task = tokio::spawn(serve_io(ctx.clone(), Box::new(io), Principal::Local));
        let hello = frame_with(&seen, &["hello-ok"]).await;
        assert!(hello["payload"]["features"]["methods"].as_array().unwrap().contains(&json!(SET_LANGUAGE)));
        tx.send(req("a", "sessions.create", json!({}))).await.unwrap();
        frame_with(&seen, &["\"id\":\"a\"", "New chat"]).await;
        tx.send(req("bad", SET_LANGUAGE, json!({ "locale": 5 }))).await.unwrap();
        assert_eq!(frame_with(&seen, &["\"id\":\"bad\""]).await["ok"], false);
        tx.send(req("l", SET_LANGUAGE, json!({ "locale": "tr" }))).await.unwrap();
        tx.send(req("b", "sessions.create", json!({}))).await.unwrap();
        assert_eq!(frame_with(&seen, &["\"id\":\"l\""]).await["ok"], true);
        frame_with(&seen, &["\"id\":\"b\"", "Yeni sohbet"]).await;
        // the refusal of a missing language is worded in the window's own
        tx.send(req("bad2", SET_LANGUAGE, json!({}))).await.unwrap();
        frame_with(&seen, &["\"id\":\"bad2\"", "locale_required", "Pencere dili"]).await;
        let f = crate::OutFrame::new("agent", json!({ "data": { "message": "Checkpoint restored" } }));
        ctx.emit(crate::translate::in_both(f, false, |p| p["data"]["message"] = json!("Kontrol noktası geri yüklendi")));
        frame_with(&seen, &["\"event\":\"agent\"", "Kontrol noktası"]).await;
        task.abort();
    }

    /// qa7 system 2: sockets that never prove the token cannot keep a window with the token out.
    #[tokio::test]
    async fn the_oldest_unproved_socket_makes_room_for_a_new_one() {
        let ctx = test_ctx().await;
        let mut waiting = Vec::new();
        for _ in 0..MAX_PRE_AUTH + 3 {
            let (io, mut peer) = crate::frameio::ChannelIo::pair(8);
            let task = tokio::spawn(serve_io(ctx.clone(), Box::new(io), Principal::Local));
            peer.outbound.recv().await.expect("challenge");
            waiting.push((peer, task));
        }
        for (peer, task) in waiting.drain(..3) {
            task.await.unwrap();
            assert_eq!(peer.close_reason().map(|r| r.0), Some(1001), "the oldest ones are closed, not as too many windows");
        }
        let (io, seen, _tx) = probe(Reader::Slow(Duration::ZERO), 0);
        let window = tokio::spawn(serve_io(ctx.clone(), Box::new(io), Principal::Local));
        frame_with(&seen, &["hello-ok"]).await;
        window.abort();
        waiting.iter().for_each(|(_, t)| t.abort());
    }

    /// qa7 chat 5: requests about one chat take turns in the order they came, whatever form of the key they use.
    #[tokio::test]
    async fn requests_about_one_chat_take_turns() {
        let mut o = ChatOrder::default();
        let (none, first) = o.turn("chat.send", &json!({ "sessionKey": "agent:main:x" })).unwrap();
        assert!(none.is_none());
        let (before, _second) = o.turn("chat.abort", &json!({ "sessionKey": "x" })).unwrap();
        let mut before = before.expect("waits for the send");
        assert!(before.try_recv().is_err_and(|e| e == oneshot::error::TryRecvError::Empty));
        assert!(o.turn("chat.send", &json!({ "sessionKey": "agent:main:y" })).unwrap().0.is_none(), "another chat does not wait");
        assert!(o.turn("chat.history", &json!({ "sessionKey": "agent:main:x" })).is_none());
        drop(first);
        assert!(before.await.is_err(), "the first request is answered");
        for i in 0..SEND_QUEUE * 3 {
            drop(o.turn("chat.send", &json!({ "sessionKey": format!("k{i}") })));
        }
        assert!(o.0.len() <= SEND_QUEUE, "finished turns are forgotten");
    }

    /// A client that stops reading: the connection ends after the write timeout instead of living on.
    #[tokio::test]
    async fn a_stuck_reader_is_dropped_after_the_write_timeout() {
        let ctx = test_ctx().await;
        let (io, seen, _tx) = probe(Reader::Stuck, 500);
        let task = tokio::spawn(serve_io(ctx, Box::new(io), Principal::Local));
        tokio::time::timeout(Duration::from_secs(10), task).await.expect("connection still open with a stuck reader").unwrap();
        assert!(seen.received.load(Ordering::SeqCst) <= SEND_QUEUE + 2, "kept reading requests nobody will get answers to");
    }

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
