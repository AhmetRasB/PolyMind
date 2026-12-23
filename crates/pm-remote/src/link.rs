//! The outbound relay link: connect, authenticate with the device key, answer pings, route session frames, reconnect
//! with jittered backoff. Runs only while signed in, switched on and the terms are accepted.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use pm_remote_proto::auth::AuthRole;
use pm_remote_proto::{CloseReason, Frame, FrameType, Handshake, Sid};
use pm_ui_server::{codes, LinkState, RemoteError};
use rand::Rng;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::api::ws_url;
use crate::core::{lk, hex_to_16, Inner, K_ACCOUNT_LABEL, K_DESKTOP_ID, K_PENDING_REVOKES};
use crate::identity::Identity;

/// One encoded relay frame on its way to the socket, with the per-session queue counter to release when it is written.
pub(crate) struct Outgoing {
    pub bytes: Vec<u8>,
    pub counter: Option<Arc<AtomicUsize>>,
}

/// Writer side of the current relay connection.
#[derive(Clone)]
pub(crate) struct OutHandle {
    tx: mpsc::Sender<Outgoing>,
}

impl OutHandle {
    /// Queue a frame (waits when the socket is slow). `false` = the connection is gone.
    pub async fn send(&self, frame: &Frame, counter: Option<Arc<AtomicUsize>>) -> bool {
        match frame.encode() {
            Ok(bytes) => self.tx.send(Outgoing { bytes, counter }).await.is_ok(),
            Err(_) => false,
        }
    }

    /// Queue a small control frame without waiting.
    pub fn try_send(&self, frame: &Frame) -> bool {
        match frame.encode() {
            Ok(bytes) => self.tx.try_send(Outgoing { bytes, counter: None }).is_ok(),
            Err(_) => false,
        }
    }

    pub fn close(&self, sid: Sid, reason: CloseReason) {
        let _ = self.try_send(&Frame::close(sid, reason));
    }
}

pub(crate) enum Entry {
    Session { tx: mpsc::Sender<Vec<u8>>, live: Arc<crate::core::LiveCtl> },
    /// Pairing handshake: message 3 is still to come.
    PairHs { hs: Box<Handshake>, pair: String },
    /// Pairing handshake done, the desktop user decides.
    PairWait,
}

pub(crate) struct ConnState {
    pub inner: Arc<Inner>,
    pub out: OutHandle,
    pub cancel: CancellationToken,
    pub desktop_id: [u8; 16],
    pub identity: Arc<Identity>,
    pub entries: HashMap<[u8; 16], Entry>,
}

enum Outcome {
    /// Cancelled by the owner.
    Stop,
    /// Do not retry until the owner restarts the link (terms, revoked device).
    Fatal(String),
    Retry(String),
    TermsRequired,
    AccountDeleted,
}

pub(crate) async fn run(inner: Arc<Inner>, cancel: CancellationToken) {
    let o = inner.opts.clone();
    let mut backoff = o.backoff_min;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        let started = Instant::now();
        let out = connect_once(&inner, &cancel).await;
        *lk(&inner.conn_out) = None;
        crate::pairing::link_lost(&inner);
        match out {
            Outcome::Stop => break,
            Outcome::Fatal(code) => {
                inner.set_link(LinkState::Error, Some(code));
                cancel.cancelled().await;
                break;
            }
            Outcome::TermsRequired => {
                inner.mark_terms_required().await;
                break;
            }
            Outcome::AccountDeleted => {
                inner.wipe_all().await;
                break;
            }
            Outcome::Retry(code) => inner.set_link(LinkState::Error, Some(code)),
        }
        if started.elapsed() >= o.stable_after {
            backoff = o.backoff_min;
        }
        let wait = jitter(backoff);
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(wait) => {}
        }
        backoff = (backoff * 2).min(o.backoff_max);
        let last_error = lk(&inner.link).error.clone();
        inner.set_link(LinkState::Connecting, last_error);
    }
}

/// Between half and all of `d`, never below 1 ms.
fn jitter(d: Duration) -> Duration {
    let f: f64 = rand::rng().random_range(0.5..=1.0);
    d.mul_f64(f).max(Duration::from_millis(1))
}

async fn enroll(inner: &Arc<Inner>, ident: &Identity) -> Result<String, Outcome> {
    let name = inner.settings().device_name;
    let body = json!({ "kind": "desktop", "name": name, "ed25519_pub": ident.ed25519_pub_b64(), "x25519_pub": ident.x25519_pub_b64() });
    match inner.authed(reqwest::Method::POST, "/v1/devices", Some(body)).await {
        Ok(v) => {
            let id = v["device"]["id"].as_str().unwrap_or_default().to_string();
            if hex_to_16(&id).is_none() {
                return Err(Outcome::Retry("REMOTE_RELAY_ERROR".into()));
            }
            lk(&inner.acct).desktop_device_id = Some(id.clone());
            inner.kv_put(K_DESKTOP_ID, &id).await;
            Ok(id)
        }
        Err(e) if e.code == codes::RELAY_ERROR && e.message.starts_with("DEVICE_REVOKED") => {
            // This computer's key was removed from the account (account page). The relay never takes a revoked key back,
            // so the advice "sign out, then sign in again" only works with new keys: make them and enroll on the next try.
            // Phones paired with the old key have to pair again.
            crate::identity::wipe(inner.secrets.as_ref()).await;
            *inner.identity.lock().await = None;
            Err(Outcome::Retry("DEVICE_REVOKED".into()))
        }
        Err(e) => Err(remote_error_outcome(&e)),
    }
}

fn remote_error_outcome(e: &RemoteError) -> Outcome {
    match e.code.as_str() {
        codes::TERMS_REQUIRED => Outcome::TermsRequired,
        codes::LIMIT_REACHED => Outcome::Fatal(e.code.clone()),
        codes::NOT_SIGNED_IN => Outcome::Stop,
        c => Outcome::Retry(c.to_string()),
    }
}

async fn connect_once(inner: &Arc<Inner>, cancel: &CancellationToken) -> Outcome {
    let ident = match inner.identity().await {
        Ok(i) => i,
        Err(e) => return Outcome::Retry(e.code),
    };
    let cached = lk(&inner.acct).desktop_device_id.clone();
    let desktop_id = match cached {
        Some(id) => id,
        None => match enroll(inner, &ident).await {
            Ok(id) => id,
            Err(o) => return o,
        },
    };
    let Some(desktop_raw) = hex_to_16(&desktop_id) else { return Outcome::Retry("REMOTE_RELAY_ERROR".into()) };

    let url = ws_url(&inner.relay_url(), "desktop");
    let connect = tokio::time::timeout(inner.opts.connect_timeout, tokio_tungstenite::connect_async(url));
    let (ws, _) = tokio::select! {
        _ = cancel.cancelled() => return Outcome::Stop,
        r = connect => match r {
            Ok(Ok(x)) => x,
            _ => return Outcome::Retry("REMOTE_UNAVAILABLE".into()),
        },
    };
    let (mut sink, mut stream) = ws.split();

    // HELLO -> AUTH -> AUTH echo
    let hello = tokio::select! {
        _ = cancel.cancelled() => return Outcome::Stop,
        r = read_frame(&mut stream, inner.opts.connect_timeout) => r,
    };
    let nonce = match hello {
        Ok(f) if f.ty == FrameType::Hello => f.payload,
        Ok(_) => return Outcome::Retry("PROTOCOL".into()),
        Err(o) => return o,
    };
    let sig = match ident.signing.sign_hello(AuthRole::Desktop, &nonce) {
        Ok(s) => s,
        Err(_) => return Outcome::Retry("PROTOCOL".into()),
    };
    let mut payload = desktop_raw.to_vec();
    payload.extend_from_slice(&sig);
    let auth = Frame::new(FrameType::Auth, Sid::ZERO, payload).encode().unwrap_or_default();
    if sink.send(Message::Binary(auth.into())).await.is_err() {
        return Outcome::Retry("REMOTE_UNAVAILABLE".into());
    }
    let ack = tokio::select! {
        _ = cancel.cancelled() => return Outcome::Stop,
        r = read_frame(&mut stream, inner.opts.connect_timeout) => r,
    };
    match ack {
        Ok(f) if f.ty == FrameType::Auth && f.payload == [1] => {}
        Ok(_) => return Outcome::Retry("PROTOCOL".into()),
        Err(o) => {
            // The relay does not know this device (database lost): enroll again on the next try.
            if matches!(&o, Outcome::Retry(c) if c == "UNAUTHORIZED") {
                lk(&inner.acct).desktop_device_id = None;
            }
            return o;
        }
    }

    // ---- connected
    let (tx, mut rx) = mpsc::channel::<Outgoing>(1024);
    let out = OutHandle { tx };
    let mut writer = tokio::spawn(async move {
        while let Some(o) = rx.recv().await {
            let len = o.bytes.len();
            let r = sink.send(Message::Binary(o.bytes.into())).await;
            if let Some(c) = o.counter {
                c.fetch_sub(len, Ordering::SeqCst);
            }
            if r.is_err() {
                return;
            }
        }
        let _ = sink.close().await;
    });
    let conn_cancel = cancel.child_token();
    *lk(&inner.conn_out) = Some(out.clone());
    inner.set_link(LinkState::Connected, None);
    inner.emit("status");
    {
        let inner2 = inner.clone();
        let c = conn_cancel.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = c.cancelled() => {}
                _ = sync_after_connect(&inner2) => {}
            }
        });
    }
    let mut cs = ConnState { inner: inner.clone(), out, cancel: conn_cancel.clone(), desktop_id: desktop_raw, identity: ident, entries: HashMap::new() };
    let mut last_rx = tokio::time::Instant::now();
    let idle = inner.opts.idle_timeout;
    let outcome = loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break Outcome::Stop,
            _ = &mut writer => break Outcome::Retry("LINK_LOST".into()),
            _ = tokio::time::sleep_until(last_rx + idle) => break Outcome::Retry("LINK_TIMEOUT".into()),
            m = stream.next() => match m {
                None | Some(Err(_)) => break Outcome::Retry("LINK_LOST".into()),
                Some(Ok(Message::Binary(b))) => {
                    last_rx = tokio::time::Instant::now();
                    match Frame::decode(&b) {
                        Ok(f) => on_frame(&mut cs, f),
                        Err(_) => break Outcome::Retry("PROTOCOL".into()),
                    }
                }
                Some(Ok(Message::Close(c))) => break close_outcome(c.map(|c| u16::from(c.code))),
                Some(Ok(_)) => { last_rx = tokio::time::Instant::now(); }
            }
        }
    };
    conn_cancel.cancel();
    drop(cs);
    let _ = tokio::time::timeout(Duration::from_millis(500), &mut writer).await;
    writer.abort();
    outcome
}

fn close_outcome(code: Option<u16>) -> Outcome {
    match code {
        Some(4003) => Outcome::TermsRequired,
        Some(4004) => Outcome::Fatal("DEVICE_REVOKED".into()),
        Some(4010) => Outcome::AccountDeleted,
        Some(4009) => Outcome::Retry("REPLACED".into()),
        Some(4001) => Outcome::Retry("UNAUTHORIZED".into()),
        Some(1001) => Outcome::Retry("RELAY_GOING_AWAY".into()),
        _ => Outcome::Retry("LINK_LOST".into()),
    }
}

async fn read_frame<S>(stream: &mut S, timeout: Duration) -> Result<Frame, Outcome>
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match tokio::time::timeout(timeout, stream.next()).await {
            Err(_) => return Err(Outcome::Retry("TIMEOUT".into())),
            Ok(None) | Ok(Some(Err(_))) => return Err(Outcome::Retry("LINK_LOST".into())),
            Ok(Some(Ok(Message::Binary(b)))) => return Frame::decode(&b).map_err(|_| Outcome::Retry("PROTOCOL".into())),
            Ok(Some(Ok(Message::Close(c)))) => return Err(close_outcome(c.map(|c| u16::from(c.code)))),
            Ok(Some(Ok(_))) => continue,
        }
    }
}

fn on_frame(cs: &mut ConnState, f: Frame) {
    match f.ty {
        FrameType::Ping => {
            cs.out.try_send(&Frame::new(FrameType::Pong, Sid::ZERO, f.payload));
        }
        FrameType::Open => on_open(cs, f),
        FrameType::Data => on_data(cs, f),
        FrameType::Close => on_close(cs, f),
        _ => {}
    }
}

fn on_open(cs: &mut ConnState, f: Frame) {
    let sid = f.sid;
    cs.entries.retain(|_, e| !matches!(e, Entry::Session { live, .. } if live.cancel.is_cancelled()));
    // [target_kind u8][target 16 bytes][Noise message 1]
    if f.payload.len() < 18 || cs.entries.contains_key(&sid.0) {
        return cs.out.close(sid, CloseReason::Protocol);
    }
    let kind = f.payload[0];
    let mut target = [0u8; 16];
    target.copy_from_slice(&f.payload[1..17]);
    let noise = &f.payload[17..];
    match kind {
        0 => crate::session::open_reconnect(cs, sid, target, noise),
        1 => crate::pairing::open_pairing(cs, sid, target, noise),
        _ => cs.out.close(sid, CloseReason::Protocol),
    }
}

fn on_data(cs: &mut ConnState, f: Frame) {
    let sid = f.sid;
    match cs.entries.remove(&sid.0) {
        Some(Entry::Session { tx, live }) => match tx.try_send(f.payload) {
            Ok(()) => {
                cs.entries.insert(sid.0, Entry::Session { tx, live });
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                // the gateway cannot keep up with this phone
                live.end(CloseReason::Overloaded);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        },
        Some(Entry::PairHs { hs, pair }) => crate::pairing::on_msg3(cs, sid, hs, pair, &f.payload),
        Some(Entry::PairWait) => {
            // the phone must wait for the answer; anything else is a protocol error
            crate::pairing::phone_gone(&cs.inner, sid);
            cs.out.close(sid, CloseReason::Protocol);
        }
        None => cs.out.close(sid, CloseReason::NotFound),
    }
}

fn on_close(cs: &mut ConnState, f: Frame) {
    match cs.entries.remove(&f.sid.0) {
        Some(Entry::Session { live, .. }) => {
            let revoked = matches!(f.close_reason(), Ok(CloseReason::Revoked));
            live.end(CloseReason::Normal);
            if revoked {
                // revoked at the relay (account page or another computer): mirror it here
                let inner = cs.inner.clone();
                tokio::spawn(async move { sync_revoked_from_relay(&inner).await });
            }
        }
        Some(Entry::PairHs { pair, .. }) => crate::pairing::pair_failed(&cs.inner, &pair, "PHONE_CLOSED"),
        Some(Entry::PairWait) => crate::pairing::phone_gone(&cs.inner, f.sid),
        None => {
            if is_revocation_notice(&f) {
                // a phone was removed at the relay while it had no session here: mirror it now
                let inner = cs.inner.clone();
                tokio::spawn(async move { sync_revoked_from_relay(&inner).await });
            }
        }
    }
}

/// The relay's "a phone of this account was removed" notice: CLOSE with the zero session id and reason REVOKED.
fn is_revocation_notice(f: &Frame) -> bool {
    f.sid == Sid::ZERO && matches!(f.close_reason(), Ok(CloseReason::Revoked))
}

/// After every (re)connect: retry relay revocations that failed earlier and learn about phones revoked elsewhere.
async fn sync_after_connect(inner: &Arc<Inner>) {
    retry_pending_revokes(inner).await;
    sync_revoked_from_relay(inner).await;
    fill_missing_account_label(inner).await;
}

async fn retry_pending_revokes(inner: &Arc<Inner>) {
    let Some(list) = inner.kv_get(K_PENDING_REVOKES) else { return };
    let mut done = Vec::new();
    for id in list.split(',').filter(|s| !s.is_empty()) {
        if inner.find_device(id).is_some_and(|d| d.revoked_ms.is_none()) {
            // paired again since the removal: removing it at the relay now would cut the new pairing
            done.push(id.to_string());
            continue;
        }
        match inner.authed(reqwest::Method::DELETE, &format!("/v1/devices/{id}"), None).await {
            Ok(_) => done.push(id.to_string()),
            Err(e) if e.code == codes::DEVICE_NOT_FOUND => done.push(id.to_string()),
            Err(_) => {}
        }
    }
    // Re-read the list: a phone revoked while these calls ran was added meanwhile and must stay queued.
    let left = pending_without(&inner.kv_get(K_PENDING_REVOKES).unwrap_or_default(), &done);
    if left.is_empty() {
        inner.kv_del(K_PENDING_REVOKES).await;
    } else {
        inner.kv_put(K_PENDING_REVOKES, &left).await;
    }
}

/// The comma list `list` without the ids in `done`.
fn pending_without(list: &str, done: &[String]) -> String {
    list.split(',').filter(|s| !s.is_empty() && !done.iter().any(|d| d == s)).collect::<Vec<_>>().join(",")
}

/// The account label stays empty when the relay could not be asked right after sign-in: ask again once connected.
async fn fill_missing_account_label(inner: &Arc<Inner>) {
    let missing = {
        let a = lk(&inner.acct);
        a.signed_in && a.label.is_empty()
    };
    if !missing {
        return;
    }
    let Ok(v) = inner.authed(reqwest::Method::GET, "/v1/account", None).await else { return };
    let label = match v["email"].as_str().filter(|e| !e.is_empty()) {
        Some(e) => e.to_string(),
        None => "GitHub account".to_string(),
    };
    {
        let mut a = lk(&inner.acct);
        if !a.signed_in || !a.label.is_empty() {
            return;
        }
        a.label = label.clone();
    }
    inner.kv_put(K_ACCOUNT_LABEL, &label).await;
    inner.emit("status");
}

/// Marks every local phone that the relay lists as revoked as revoked here too.
pub(crate) async fn sync_revoked_from_relay(inner: &Arc<Inner>) {
    let Ok(v) = inner.authed(reqwest::Method::GET, "/v1/devices?include_revoked=true", None).await else { return };
    let Some(list) = v["devices"].as_array() else { return };
    for d in list {
        if d["revoked_at"].is_null() {
            continue;
        }
        let Some(id) = d["id"].as_str() else { continue };
        if inner.find_device(id).is_some_and(|x| x.revoked_ms.is_none()) {
            crate::control::revoke_local(inner, id, "revoked").await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_revokes_keep_ids_added_meanwhile() {
        let done = vec!["a".to_string(), "c".to_string()];
        assert_eq!(pending_without("a,b,c,d", &done), "b,d");
        assert_eq!(pending_without("a,c", &done), "");
        assert_eq!(pending_without("", &done), "");
        assert_eq!(pending_without(",a,,e,", &done), "e");
    }

    #[test]
    fn only_a_revoked_close_on_the_zero_session_is_a_revocation_notice() {
        assert!(is_revocation_notice(&Frame::close(Sid::ZERO, CloseReason::Revoked)));
        assert!(!is_revocation_notice(&Frame::close(Sid::ZERO, CloseReason::Normal)));
        assert!(!is_revocation_notice(&Frame::close(Sid([7; pm_remote_proto::constants::SID_LEN]), CloseReason::Revoked)));
    }

    #[test]
    fn close_codes_map_to_outcomes() {
        assert!(matches!(close_outcome(Some(4003)), Outcome::TermsRequired));
        assert!(matches!(close_outcome(Some(4004)), Outcome::Fatal(c) if c == "DEVICE_REVOKED"));
        assert!(matches!(close_outcome(Some(4010)), Outcome::AccountDeleted));
        assert!(matches!(close_outcome(Some(4009)), Outcome::Retry(c) if c == "REPLACED"));
        assert!(matches!(close_outcome(None), Outcome::Retry(c) if c == "LINK_LOST"));
    }

    #[test]
    fn jitter_stays_within_half_and_full() {
        for _ in 0..200 {
            let j = jitter(Duration::from_millis(1000));
            assert!(j >= Duration::from_millis(500) && j <= Duration::from_millis(1000), "{j:?}");
        }
        assert_eq!(jitter(Duration::ZERO), Duration::from_millis(1));
    }
}
