//! WebSocket router (`/v1/ws?role=desktop|phone`). The relay copies opaque bytes between a
//! phone session and its desktop; it never decrypts, never inspects DATA payloads and keeps no
//! content. Routing state is in memory only.
//!
//! Wire contract: docs/REMOTE_CONTRACTS.md section 2 (relay-owned payloads) and `pm-remote-proto`
//! (frame layout, constants, close reasons).

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use pm_remote_proto::auth::{verify_hello, AuthRole};
use pm_remote_proto::constants::MAX_FRAME;
use pm_remote_proto::{CloseReason, Frame, FrameType, Sid};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::app::AppState;
use crate::config::WsLimits;
use crate::error::ApiError;
use crate::limits::Bucket;
use crate::obs::Metrics;
use crate::offers::{self, OpenCheck};
use crate::util::{log_tag, rand_bytes, ClientIp};

/// `AUTH` payload: `[device_id 16 bytes][Ed25519 signature 64 bytes]`, the signature as defined by
/// `pm_remote_proto::auth` (domain, role byte, HELLO nonce). `HELLO` payload: the raw 32-byte nonce.
pub const AUTH_PAYLOAD_LEN: usize = 16 + 64;
/// OPEN payload target kinds: `[kind u8][target 16 bytes][noise message 1...]`.
pub const OPEN_TARGET_DESKTOP: u8 = 0;
pub const OPEN_TARGET_PAIR: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Desktop,
    Phone,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Desktop => "desktop",
            Role::Phone => "phone",
        }
    }
}

/// Why a socket is being closed: WebSocket status, stable reason text and the CLOSE reason byte
/// that peers of its sessions receive.
#[derive(Debug, Clone, Copy)]
pub struct Kill {
    pub code: u16,
    pub reason: &'static str,
    pub close: CloseReason,
}

impl Kill {
    pub const NORMAL: Kill = Kill { code: 1000, reason: "NORMAL", close: CloseReason::Normal };
    pub const GOING_AWAY: Kill = Kill { code: 1001, reason: "GOING_AWAY", close: CloseReason::NotFound };
    pub const PROTOCOL: Kill = Kill { code: 4000, reason: "PROTOCOL", close: CloseReason::Protocol };
    pub const UNAUTHORIZED: Kill = Kill { code: 4001, reason: "UNAUTHORIZED", close: CloseReason::Unauthorized };
    pub const TIMEOUT: Kill = Kill { code: 4002, reason: "TIMEOUT", close: CloseReason::Timeout };
    pub const TERMS_REQUIRED: Kill = Kill { code: 4003, reason: "TERMS_REQUIRED", close: CloseReason::Unauthorized };
    pub const REVOKED: Kill = Kill { code: 4004, reason: "DEVICE_REVOKED", close: CloseReason::Revoked };
    pub const RATE_LIMITED: Kill = Kill { code: 4008, reason: "RATE_LIMITED", close: CloseReason::RateLimited };
    pub const REPLACED: Kill = Kill { code: 4009, reason: "REPLACED", close: CloseReason::Replaced };
    pub const ACCOUNT_DELETED: Kill = Kill { code: 4010, reason: "ACCOUNT_DELETED", close: CloseReason::Revoked };
    pub const OVERLOADED: Kill = Kill { code: 1013, reason: "OVERLOADED", close: CloseReason::Overloaded };
}

enum Out {
    Frame { data: Bytes, acct: Option<(Arc<AtomicUsize>, usize)> },
    Close(Kill),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SState {
    Opening,
    Open,
}

struct Sess {
    phone: u64,
    desktop: u64,
    state: SState,
    pair: Option<String>,
    last: Instant,
    bucket: Bucket,
    to_desktop: Arc<AtomicUsize>,
    to_phone: Arc<AtomicUsize>,
}

struct ConnEntry {
    account: String,
    device_id: String,
    role: Role,
    tx: mpsc::Sender<Out>,
    cancel: CancellationToken,
    kill: Arc<Mutex<Option<Kill>>>,
    sids: HashSet<Sid>,
    idle_since: Option<Instant>,
}

#[derive(Default)]
struct Inner {
    conns: HashMap<u64, ConnEntry>,
    desktops: HashMap<String, u64>,
    sessions: HashMap<Sid, Sess>,
}

pub struct Hub {
    limits: WsLimits,
    inner: Mutex<Inner>,
    next_conn: AtomicU64,
    unauth_by_ip: Mutex<HashMap<IpAddr, usize>>,
}

/// Handle a connection task keeps for itself.
struct ConnHandle {
    id: u64,
    cancel: CancellationToken,
    kill: Arc<Mutex<Option<Kill>>>,
}

impl Hub {
    pub fn new(limits: WsLimits) -> Hub {
        Hub { limits, inner: Mutex::new(Inner::default()), next_conn: AtomicU64::new(1), unauth_by_ip: Mutex::new(HashMap::new()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_online(&self, device_id: &str) -> bool {
        self.lock().conns.values().any(|c| c.device_id == device_id)
    }

    pub fn session_count(&self) -> usize {
        self.lock().sessions.len()
    }

    pub fn conn_count(&self) -> usize {
        self.lock().conns.len()
    }

    fn set_kill(c: &ConnEntry, kill: Kill) {
        let mut k = c.kill.lock().unwrap_or_else(|p| p.into_inner());
        if k.is_none() {
            *k = Some(kill);
        }
        c.cancel.cancel();
    }

    /// Close every live socket of a device (revocation). Their sessions are closed by `unregister`.
    pub fn kick_device(&self, device_id: &str) {
        let g = self.lock();
        for c in g.conns.values().filter(|c| c.device_id == device_id) {
            Self::set_kill(c, Kill::REVOKED);
        }
    }

    /// Tells the account's computer that one of its phones was removed here (account page, the phone itself), so it can
    /// mirror the removal within seconds even when that phone has no live session. Sent as a CLOSE frame with the zero
    /// session id and reason REVOKED: no session ever uses that id, and older computers ignore a CLOSE for an unknown id.
    pub fn notify_phone_revoked(&self, account_id: &str) {
        let g = self.lock();
        let Some(c) = g.desktops.get(account_id).and_then(|id| g.conns.get(id)) else { return };
        let _ = c.tx.try_send(Out::Frame { data: close_bytes(Sid::ZERO, CloseReason::Revoked), acct: None });
    }

    pub fn kick_account(&self, account_id: &str) {
        let g = self.lock();
        for c in g.conns.values().filter(|c| c.account == account_id) {
            Self::set_kill(c, Kill::ACCOUNT_DELETED);
        }
    }

    /// Close everything (graceful shutdown).
    pub fn kick_all(&self) {
        let g = self.lock();
        for c in g.conns.values() {
            Self::set_kill(c, Kill::GOING_AWAY);
        }
    }

    pub fn unauth_acquire(self: &Arc<Self>, ip: IpAddr) -> Option<UnauthGuard> {
        let mut m = self.unauth_by_ip.lock().unwrap_or_else(|p| p.into_inner());
        let n = m.entry(ip).or_insert(0);
        if *n >= self.limits.max_unauth_ws_per_ip {
            return None;
        }
        *n += 1;
        Some(UnauthGuard { hub: self.clone(), ip })
    }

    fn register(&self, account: &str, device_id: &str, role: Role, tx: mpsc::Sender<Out>, cancel: CancellationToken) -> Result<ConnHandle, Kill> {
        let mut g = self.lock();
        // The desktop socket this one replaces does not count: it is closed below, but only once the new
        // socket is certain to be accepted (a refused newcomer must not take the working desktop down).
        let replaced = if role == Role::Desktop { g.desktops.get(account).copied() } else { None };
        let live = g.conns.iter().filter(|(id, c)| c.account == account && !c.cancel.is_cancelled() && Some(**id) != replaced).count();
        if live >= self.limits.max_ws_per_account {
            return Err(Kill::RATE_LIMITED);
        }
        if let Some(c) = replaced.and_then(|old| g.conns.get(&old)) {
            Self::set_kill(c, Kill::REPLACED);
        }
        let id = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let kill = Arc::new(Mutex::new(None));
        g.conns.insert(
            id,
            ConnEntry {
                account: account.to_string(),
                device_id: device_id.to_string(),
                role,
                tx,
                cancel: cancel.clone(),
                kill: kill.clone(),
                sids: HashSet::new(),
                idle_since: (role == Role::Phone).then(Instant::now),
            },
        );
        if role == Role::Desktop {
            g.desktops.insert(account.to_string(), id);
        }
        Ok(ConnHandle { id, cancel, kill })
    }

    /// Remove a connection and close its sessions towards the peers.
    fn unregister(&self, id: u64, kill: Kill) {
        let mut g = self.lock();
        let Some(conn) = g.conns.remove(&id) else { return };
        if g.desktops.get(&conn.account).copied() == Some(id) {
            g.desktops.remove(&conn.account);
        }
        // Peers learn why: revoked stays revoked, a vanished desktop is "not found".
        let reason = match kill.close {
            CloseReason::Revoked => CloseReason::Revoked,
            _ if conn.role == Role::Desktop => CloseReason::NotFound,
            other => other,
        };
        for sid in conn.sids {
            if let Some(s) = g.sessions.remove(&sid) {
                let peer = if s.phone == id { s.desktop } else { s.phone };
                if let Some(p) = g.conns.get_mut(&peer) {
                    p.sids.remove(&sid);
                    if p.sids.is_empty() && p.role == Role::Phone {
                        p.idle_since = Some(Instant::now());
                    }
                    let _ = p.tx.try_send(Out::Frame { data: close_bytes(sid, reason), acct: None });
                }
            }
        }
    }

    /// Phone OPEN. `Err` carries the CLOSE reason to send back to the phone.
    fn open(&self, phone: u64, sid: Sid, raw: Bytes, desktop_device: &str, pair: Option<String>) -> Result<(), CloseReason> {
        let mut g = self.lock();
        let (account, phone_sids) = match g.conns.get(&phone) {
            Some(c) if c.role == Role::Phone => (c.account.clone(), c.sids.len()),
            _ => return Err(CloseReason::Protocol),
        };
        // Sid zero is the control channel (HELLO, AUTH, PING); it never names a session.
        if sid == Sid::ZERO || g.sessions.contains_key(&sid) {
            return Err(CloseReason::Protocol);
        }
        if phone_sids >= self.limits.max_sessions_per_phone_conn {
            return Err(CloseReason::RateLimited);
        }
        let Some(desktop) = g.desktops.get(&account).copied() else { return Err(CloseReason::NotFound) };
        let (dev_ok, dsids) = match g.conns.get(&desktop) {
            Some(d) => (d.device_id == desktop_device && !d.cancel.is_cancelled(), d.sids.len()),
            None => return Err(CloseReason::NotFound),
        };
        if !dev_ok {
            return Err(CloseReason::NotFound);
        }
        if dsids >= self.limits.max_phone_sessions_per_desktop {
            return Err(CloseReason::RateLimited);
        }
        let to_desktop = Arc::new(AtomicUsize::new(raw.len()));
        let sess = Sess {
            phone,
            desktop,
            state: SState::Opening,
            pair,
            last: Instant::now(),
            bucket: Bucket::new(self.limits.session_rate_per_sec, self.limits.session_burst),
            to_desktop: to_desktop.clone(),
            to_phone: Arc::new(AtomicUsize::new(0)),
        };
        let n = raw.len();
        let tx = g.conns.get(&desktop).map(|d| d.tx.clone()).ok_or(CloseReason::NotFound)?;
        if tx.try_send(Out::Frame { data: raw, acct: Some((to_desktop, n)) }).is_err() {
            return Err(CloseReason::Overloaded);
        }
        g.sessions.insert(sid, sess);
        if let Some(c) = g.conns.get_mut(&phone) {
            c.sids.insert(sid);
            c.idle_since = None;
        }
        if let Some(c) = g.conns.get_mut(&desktop) {
            c.sids.insert(sid);
        }
        Ok(())
    }

    /// Pairing offer of a session that `from` (its desktop) may still ACCEPT. Anyone else (another account's
    /// desktop guessing the sid, a second ACCEPT) gets `None` and is refused by `route` without spending the offer.
    fn session_pair(&self, sid: &Sid, from: u64) -> Option<String> {
        self.lock().sessions.get(sid).filter(|s| s.desktop == from && s.state == SState::Opening).and_then(|s| s.pair.clone())
    }

    /// Close a session on both sides with `reason`.
    fn close_session(&self, sid: Sid, reason: CloseReason) {
        let mut g = self.lock();
        close_session_locked(&mut g, sid, reason);
    }

    /// Route ACCEPT, DATA and CLOSE from `from`. Never looks inside the payload.
    fn route(&self, from: u64, frame: &Frame, raw: Bytes) -> Routed {
        let mut g = self.lock();
        let sid = frame.sid;
        let Some(s) = g.sessions.get_mut(&sid) else {
            return if frame.ty == FrameType::Close { Routed::Nothing } else { Routed::Unknown };
        };
        let from_phone = s.phone == from;
        let from_desktop = s.desktop == from;
        if !from_phone && !from_desktop {
            return if frame.ty == FrameType::Close { Routed::Nothing } else { Routed::Unknown };
        }
        match frame.ty {
            FrameType::Accept => {
                if !from_desktop || s.state != SState::Opening {
                    close_session_locked(&mut g, sid, CloseReason::Protocol);
                    return Routed::Violation;
                }
                s.state = SState::Open;
                s.last = Instant::now();
                let (dst, counter) = (s.phone, s.to_phone.clone());
                forward(&mut g, dst, sid, raw, counter)
            }
            FrameType::Data => {
                if s.state != SState::Open {
                    close_session_locked(&mut g, sid, CloseReason::Protocol);
                    return Routed::Violation;
                }
                if !s.bucket.take() {
                    close_session_locked(&mut g, sid, CloseReason::RateLimited);
                    return Routed::Violation;
                }
                s.last = Instant::now();
                let (dst, counter) = if from_phone { (s.desktop, s.to_desktop.clone()) } else { (s.phone, s.to_phone.clone()) };
                if counter.load(Ordering::Relaxed) + raw.len() > self.limits.session_queue_bytes {
                    close_session_locked(&mut g, sid, CloseReason::Overloaded);
                    return Routed::Violation;
                }
                forward(&mut g, dst, sid, raw, counter)
            }
            FrameType::Close => {
                let was_opening = s.state == SState::Opening;
                let pair = s.pair.clone();
                let dst = if from_phone { s.desktop } else { s.phone };
                if let Some(p) = g.conns.get(&dst) {
                    let _ = p.tx.try_send(Out::Frame { data: raw, acct: None });
                }
                remove_session_locked(&mut g, sid);
                match (from_desktop && was_opening, pair) {
                    (true, Some(p)) => Routed::FailedOpen(p),
                    _ => Routed::Closed,
                }
            }
            _ => Routed::Nothing,
        }
    }

    /// Periodic: idle sessions (90 s), phone sockets without a session (30 s).
    pub fn sweep(&self) {
        let now = Instant::now();
        let mut g = self.lock();
        let idle: Vec<Sid> = g.sessions.iter().filter(|(_, s)| now.duration_since(s.last) >= self.limits.idle_timeout).map(|(k, _)| *k).collect();
        for sid in idle {
            close_session_locked(&mut g, sid, CloseReason::Timeout);
        }
        for c in g.conns.values() {
            if c.role == Role::Phone && c.sids.is_empty() && c.idle_since.is_some_and(|t| now.duration_since(t) >= self.limits.unpaired_timeout) {
                Self::set_kill(c, Kill::TIMEOUT);
            }
        }
    }
}

pub struct UnauthGuard {
    hub: Arc<Hub>,
    ip: IpAddr,
}

impl Drop for UnauthGuard {
    fn drop(&mut self) {
        let mut m = self.hub.unauth_by_ip.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = m.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

enum Routed {
    Nothing,
    /// Frame for a session this socket is not part of.
    Unknown,
    /// Session was closed because of a protocol, rate or queue violation.
    Violation,
    Closed,
    FailedOpen(String),
    Forwarded,
}

fn close_bytes(sid: Sid, reason: CloseReason) -> Bytes {
    Frame::close(sid, reason).encode().map(Bytes::from).unwrap_or_default()
}

fn forward(g: &mut Inner, dst: u64, sid: Sid, raw: Bytes, counter: Arc<AtomicUsize>) -> Routed {
    let n = raw.len();
    let Some(c) = g.conns.get(&dst) else {
        close_session_locked(g, sid, CloseReason::NotFound);
        return Routed::Violation;
    };
    counter.fetch_add(n, Ordering::Relaxed);
    if c.tx.try_send(Out::Frame { data: raw, acct: Some((counter.clone(), n)) }).is_err() {
        counter.fetch_sub(n, Ordering::Relaxed);
        close_session_locked(g, sid, CloseReason::Overloaded);
        return Routed::Violation;
    }
    Routed::Forwarded
}

fn remove_session_locked(g: &mut Inner, sid: Sid) -> Option<Sess> {
    let s = g.sessions.remove(&sid)?;
    for id in [s.phone, s.desktop] {
        if let Some(c) = g.conns.get_mut(&id) {
            c.sids.remove(&sid);
            if c.role == Role::Phone && c.sids.is_empty() {
                c.idle_since = Some(Instant::now());
            }
        }
    }
    Some(s)
}

fn close_session_locked(g: &mut Inner, sid: Sid, reason: CloseReason) {
    if let Some(s) = remove_session_locked(g, sid) {
        for id in [s.phone, s.desktop] {
            if let Some(c) = g.conns.get(&id) {
                let _ = c.tx.try_send(Out::Frame { data: close_bytes(sid, reason), acct: None });
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------
// HTTP upgrade and per-connection task

#[derive(Deserialize)]
pub struct WsQuery {
    role: Option<String>,
}

pub async fn upgrade(
    State(st): State<Arc<AppState>>,
    ClientIp(ip): ClientIp,
    Query(q): Query<WsQuery>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    // A plain GET (or a broken upgrade) gets the documented error format, not the framework's text.
    let Ok(ws) = ws else {
        return ApiError::bad_request("this endpoint only accepts a WebSocket upgrade").into_response();
    };
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if !st.origin_allowed(origin) {
            return ApiError::forbidden("ORIGIN_NOT_ALLOWED", "this origin may not open a relay socket").into_response();
        }
    }
    let role = match q.role.as_deref() {
        Some("desktop") => Role::Desktop,
        Some("phone") => Role::Phone,
        _ => return ApiError::bad_request("role must be desktop or phone").into_response(),
    };
    let Some(guard) = st.hub.unauth_acquire(ip) else {
        Metrics::inc(&st.metrics.rate_limited_total);
        return ApiError::rate_limited("ip", 30).into_response();
    };
    ws.max_message_size(MAX_FRAME).max_frame_size(MAX_FRAME).on_upgrade(move |socket| run(st, socket, role, guard))
}

type WsSink = SplitSink<WebSocket, Message>;
type WsStream = SplitStream<WebSocket>;

async fn writer_task(mut sink: WsSink, mut rx: mpsc::Receiver<Out>) {
    while let Some(out) = rx.recv().await {
        match out {
            Out::Frame { data, acct } => {
                let n = data.len();
                let res = sink.send(Message::Binary(data)).await;
                if let Some((counter, len)) = acct {
                    counter.fetch_sub(len, Ordering::Relaxed);
                }
                if res.is_err() {
                    break;
                }
                let _ = n;
            }
            Out::Close(k) => {
                let _ = sink.send(Message::Close(Some(CloseFrame { code: k.code, reason: k.reason.into() }))).await;
                break;
            }
        }
    }
    let _ = sink.close().await;
}

fn frame_bytes(ty: FrameType, sid: Sid, payload: Vec<u8>) -> Bytes {
    Frame::new(ty, sid, payload).encode().map(Bytes::from).unwrap_or_default()
}

struct Authenticated {
    account: String,
    device_id: String,
}

fn auth_role(role: Role) -> AuthRole {
    match role {
        Role::Desktop => AuthRole::Desktop,
        Role::Phone => AuthRole::Phone,
    }
}

async fn authenticate(st: &Arc<AppState>, role: Role, nonce: &[u8; 32], payload: &[u8]) -> Result<Authenticated, Kill> {
    if payload.len() != AUTH_PAYLOAD_LEN {
        return Err(Kill::PROTOCOL);
    }
    let did = hex::encode(&payload[..16]);
    let sig = &payload[16..];
    let current = st.cfg.terms_version.clone();
    let d2 = did.clone();
    let row = st
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT d.account_id, d.kind, d.ed25519_pub, d.revoked_at, a.suspended, a.terms_version FROM devices d JOIN accounts a ON a.id = d.account_id WHERE d.id = ?1",
                [&d2],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, i64>(4)?, r.get::<_, Option<String>>(5)?)),
            )
            .optional()?)
        })
        .await
        .map_err(|_| Kill::OVERLOADED)?;
    let Some((account, kind, pubkey, revoked, suspended, terms)) = row else { return Err(Kill::UNAUTHORIZED) };
    if kind != role.as_str() {
        return Err(Kill::UNAUTHORIZED);
    }
    let key = <[u8; 32]>::try_from(pubkey.as_slice()).map_err(|_| Kill::UNAUTHORIZED)?;
    verify_hello(&key, auth_role(role), nonce, sig).map_err(|_| Kill::UNAUTHORIZED)?;
    // Only a holder of the device key learns the state of the device below.
    if revoked.is_some() {
        return Err(Kill::REVOKED);
    }
    if suspended != 0 {
        return Err(Kill::UNAUTHORIZED);
    }
    if terms.as_deref() != Some(current.as_str()) {
        return Err(Kill::TERMS_REQUIRED);
    }
    Ok(Authenticated { account, device_id: did })
}

async fn read_auth(stream: &mut WsStream) -> Result<Frame, Kill> {
    loop {
        match stream.next().await {
            Some(Ok(Message::Binary(b))) => {
                let f = Frame::decode(&b).map_err(|_| Kill::PROTOCOL)?;
                return if f.ty == FrameType::Auth { Ok(f) } else { Err(Kill::PROTOCOL) };
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            _ => return Err(Kill::PROTOCOL),
        }
    }
}

async fn run(st: Arc<AppState>, socket: WebSocket, role: Role, guard: UnauthGuard) {
    let limits = st.cfg.ws.clone();
    let (sink, mut stream) = socket.split();
    let (tx, rx) = mpsc::channel::<Out>(limits.out_channel_capacity);
    let writer = tokio::spawn(writer_task(sink, rx));
    Metrics::inc(&st.metrics.ws_connections_total);

    let nonce = rand_bytes::<32>();
    let _ = tx.send(Out::Frame { data: frame_bytes(FrameType::Hello, Sid::ZERO, nonce.to_vec()), acct: None }).await;

    // Unauthenticated sockets live at most `unpaired_timeout`.
    let authed = match tokio::time::timeout(limits.unpaired_timeout, async {
        let f = read_auth(&mut stream).await?;
        authenticate(&st, role, &nonce, &f.payload).await
    })
    .await
    {
        Ok(Ok(a)) => a,
        Ok(Err(k)) => return finish_unauth(tx, writer, k).await,
        Err(_) => return finish_unauth(tx, writer, Kill::TIMEOUT).await,
    };
    drop(guard);

    let cancel = st.shutdown.child_token();
    let handle = match st.hub.register(&authed.account, &authed.device_id, role, tx.clone(), cancel) {
        Ok(h) => h,
        Err(k) => return finish_unauth(tx, writer, k).await,
    };
    st.metrics.ws_active.fetch_add(1, Ordering::Relaxed);
    tracing::info!(event = "ws_connected", role = role.as_str(), acct = %log_tag(&authed.account), dev = %log_tag(&authed.device_id), "socket authenticated");
    touch_last_seen(&st, &authed.device_id);
    // AUTH echo, one byte 0x01: "authenticated". Failures are a WebSocket close with a stable reason.
    let _ = tx.send(Out::Frame { data: frame_bytes(FrameType::Auth, Sid::ZERO, vec![1]), acct: None }).await;

    let kill = conn_loop(&st, &handle, role, &authed, &mut stream, &tx).await;
    st.hub.unregister(handle.id, kill);
    st.metrics.ws_active.fetch_sub(1, Ordering::Relaxed);
    touch_last_seen(&st, &authed.device_id);
    tracing::info!(event = "ws_closed", role = role.as_str(), acct = %log_tag(&authed.account), reason = kill.reason, "socket closed");
    finish_unauth(tx, writer, kill).await
}

async fn finish_unauth(tx: mpsc::Sender<Out>, mut writer: tokio::task::JoinHandle<()>, kill: Kill) {
    let _ = tokio::time::timeout(Duration::from_secs(2), tx.send(Out::Close(kill))).await;
    drop(tx);
    if tokio::time::timeout(Duration::from_secs(3), &mut writer).await.is_err() {
        // The writer is stuck on a peer that stopped reading. Dropping a JoinHandle only detaches the task, which
        // would keep the socket and up to `out_channel_capacity` queued frames alive: stop it for real.
        writer.abort();
    }
}

fn touch_last_seen(st: &Arc<AppState>, device_id: &str) {
    let (st, id) = (st.clone(), device_id.to_string());
    tokio::spawn(async move {
        let now = st.clock.now();
        let _ = st.db.call(move |c| Ok(c.execute("UPDATE devices SET last_seen = ?2 WHERE id = ?1", params![id, now])?)).await;
    });
}

async fn conn_loop(st: &Arc<AppState>, h: &ConnHandle, role: Role, who: &Authenticated, stream: &mut WsStream, tx: &mpsc::Sender<Out>) -> Kill {
    let limits = &st.cfg.ws;
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + limits.ping_interval, limits.ping_interval);
    let mut pong_deadline: Option<tokio::time::Instant> = None;
    let mut last_rx = tokio::time::Instant::now();
    let mut bucket = Bucket::new(limits.conn_rate_per_sec, limits.conn_burst);
    loop {
        let pong_wait = async {
            match pong_deadline {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            biased;
            _ = h.cancel.cancelled() => {
                return h.kill.lock().unwrap_or_else(|p| p.into_inner()).unwrap_or(Kill::GOING_AWAY);
            }
            _ = pong_wait => return Kill::TIMEOUT,
            _ = tokio::time::sleep_until(last_rx + limits.idle_timeout) => return Kill::TIMEOUT,
            _ = ping.tick() => {
                if tx.try_send(Out::Frame { data: frame_bytes(FrameType::Ping, Sid::ZERO, Vec::new()), acct: None }).is_err() {
                    return Kill::OVERLOADED;
                }
                if pong_deadline.is_none() {
                    pong_deadline = Some(tokio::time::Instant::now() + limits.pong_deadline);
                }
            }
            msg = stream.next() => {
                let Some(Ok(msg)) = msg else { return Kill::NORMAL };
                last_rx = tokio::time::Instant::now();
                let raw = match msg {
                    Message::Binary(b) => b,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    Message::Close(_) => return Kill::NORMAL,
                    Message::Text(_) => return Kill::PROTOCOL,
                };
                if !bucket.take() {
                    return Kill::RATE_LIMITED;
                }
                let frame = match Frame::decode(&raw) {
                    Ok(f) => f,
                    Err(_) => return Kill::PROTOCOL,
                };
                match frame.ty {
                    FrameType::Ping => {
                        let _ = tx.try_send(Out::Frame { data: frame_bytes(FrameType::Pong, Sid::ZERO, frame.payload), acct: None });
                    }
                    FrameType::Pong => pong_deadline = None,
                    FrameType::Hello | FrameType::Auth => return Kill::PROTOCOL,
                    FrameType::PushHint => {
                        if role != Role::Desktop || frame.payload.len() > 1024 || serde_json::from_slice::<serde_json::Value>(&frame.payload).is_err() {
                            return Kill::PROTOCOL;
                        }
                        // Push delivery is phase 2; the hint is validated and dropped.
                        Metrics::inc(&st.metrics.push_hints_dropped_total);
                    }
                    FrameType::Open => {
                        if role != Role::Phone {
                            return Kill::PROTOCOL;
                        }
                        on_open(st, h.id, who, frame, raw, tx).await;
                    }
                    FrameType::Accept | FrameType::Data | FrameType::Close => {
                        if frame.ty == FrameType::Accept && role != Role::Desktop {
                            return Kill::PROTOCOL;
                        }
                        on_route(st, h.id, frame, raw, tx).await;
                    }
                }
            }
        }
    }
}

async fn on_open(st: &Arc<AppState>, conn: u64, who: &Authenticated, frame: Frame, raw: Bytes, tx: &mpsc::Sender<Out>) {
    let sid = frame.sid;
    let reject = |reason: CloseReason| {
        let _ = tx.try_send(Out::Frame { data: close_bytes(sid, reason), acct: None });
    };
    // [kind u8][target 16 bytes][noise message 1, at least 1 byte]
    if frame.payload.len() < 1 + 16 + 1 {
        return reject(CloseReason::Protocol);
    }
    let kind = frame.payload[0];
    let target = hex::encode(&frame.payload[1..17]);
    let (desktop_device, pair) = match kind {
        OPEN_TARGET_DESKTOP => (target, None),
        OPEN_TARGET_PAIR => {
            let now = st.clock.now();
            let (acc, pair_id) = (who.account.clone(), target);
            let p2 = pair_id.clone();
            let chk = st.db.call(move |c| Ok(offers::check_open(c, &acc, &p2, now)?)).await;
            match chk {
                Ok(OpenCheck::Ok(desktop)) => (desktop, Some(pair_id)),
                Ok(OpenCheck::WrongAccount) => {
                    let _ = st.db.call(move |c| Ok(offers::record_failed_open(c, &pair_id, now)?)).await;
                    return reject(CloseReason::NotFound);
                }
                Ok(OpenCheck::Invalid) => return reject(CloseReason::NotFound),
                Err(_) => return reject(CloseReason::Overloaded),
            }
        }
        _ => return reject(CloseReason::Protocol),
    };
    match st.hub.open(conn, sid, raw, &desktop_device, pair) {
        Ok(()) => Metrics::inc(&st.metrics.sessions_opened_total),
        Err(r) => reject(r),
    }
}

async fn on_route(st: &Arc<AppState>, conn: u64, frame: Frame, raw: Bytes, tx: &mpsc::Sender<Out>) {
    let sid = frame.sid;
    let n = raw.len() as u64;
    if frame.ty == FrameType::Accept {
        // Single use: the offer is spent by the first ACCEPT; a second one is refused.
        if let Some(pair) = st.hub.session_pair(&sid, conn) {
            let now = st.clock.now();
            let spent = st.db.call(move |c| Ok(offers::consume(c, &pair, now)?)).await.unwrap_or(false);
            if !spent {
                return st.hub.close_session(sid, CloseReason::NotFound);
            }
        }
    }
    match st.hub.route(conn, &frame, raw) {
        Routed::Forwarded => {
            if frame.ty == FrameType::Data {
                st.metrics.bytes_routed_total.fetch_add(n, Ordering::Relaxed);
            }
        }
        Routed::FailedOpen(pair) => {
            let now = st.clock.now();
            let _ = st.db.call(move |c| Ok(offers::record_failed_open(c, &pair, now)?)).await;
        }
        Routed::Unknown => {
            let _ = tx.try_send(Out::Frame { data: close_bytes(sid, CloseReason::NotFound), acct: None });
        }
        Routed::Violation | Routed::Closed | Routed::Nothing => {}
    }
}

/// Background sweeper (idle sessions, sessionless phone sockets). Stops with the shutdown token.
pub fn spawn_sweeper(st: Arc<AppState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(st.cfg.ws.sweep_interval);
        loop {
            tokio::select! {
                _ = st.shutdown.cancelled() => { st.hub.kick_all(); break; }
                _ = tick.tick() => st.hub.sweep(),
            }
        }
    })
}
