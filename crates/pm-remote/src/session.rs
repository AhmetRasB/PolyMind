//! A phone session: Noise IK responder, then the gateway session over a channel pair with chunking, reassembly, a paced
//! send path and a per-session byte-bounded send queue.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_remote_proto::constants::REMOTE_MAX_MESSAGE;
use pm_remote_proto::{CloseReason, Frame, FrameType, Handshake, Pattern, Session, Sid};
use pm_ui_server::{ChannelIo, Principal};
use tokio::sync::mpsc;

use crate::core::{lk, Dev, Inner, Live, LiveCtl};
use crate::link::{ConnState, Entry, OutHandle};

/// Token bucket for the frames a session sends (the relay refuses more than 20/s sustained, 100 burst).
struct Pacer {
    tokens: f64,
    rate: f64,
    burst: f64,
    last: tokio::time::Instant,
}

impl Pacer {
    fn new(rate: f64, burst: f64) -> Self {
        Self { tokens: burst, rate, burst, last: tokio::time::Instant::now() }
    }
    async fn take(&mut self) {
        loop {
            let now = tokio::time::Instant::now();
            self.tokens = (self.tokens + now.duration_since(self.last).as_secs_f64() * self.rate).min(self.burst);
            self.last = now;
            if self.tokens >= 1.0 {
                self.tokens -= 1.0;
                return;
            }
            tokio::time::sleep(Duration::from_secs_f64(((1.0 - self.tokens) / self.rate).max(0.001))).await;
        }
    }
}

/// OPEN with target kind 0: a paired phone reconnects (Noise IK, the phone key is looked up in the device store).
pub(crate) fn open_reconnect(cs: &mut ConnState, sid: Sid, target: [u8; 16], noise1: &[u8]) {
    if target != cs.desktop_id {
        return cs.out.close(sid, CloseReason::NotFound);
    }
    let Ok(mut hs) = Handshake::responder(Pattern::IK, &cs.identity.noise, None) else { return cs.out.close(sid, CloseReason::Protocol) };
    if hs.read_message(noise1).is_err() {
        return cs.out.close(sid, CloseReason::Protocol);
    }
    let Some(remote) = hs.remote_static() else { return cs.out.close(sid, CloseReason::Protocol) };
    // Unknown or revoked phone key: refuse before answering, even if the relay is compromised or lagging.
    let dev = match cs.inner.find_device_by_key(&remote) {
        Some(d) if d.revoked_ms.is_none() => d,
        Some(_) => return cs.out.close(sid, CloseReason::Revoked),
        None => return cs.out.close(sid, CloseReason::Unauthorized),
    };
    // The cap counts other phones: the same phone reconnecting replaces its old session.
    let others = lk(&cs.inner.live).values().filter(|l| l.device_id != dev.id).count();
    if others >= cs.inner.opts.max_sessions {
        return cs.out.close(sid, CloseReason::Overloaded);
    }
    let Ok(reply) = hs.write_message(b"") else { return cs.out.close(sid, CloseReason::Protocol) };
    if !hs.is_finished() {
        return cs.out.close(sid, CloseReason::Protocol);
    }
    let Ok(session) = hs.into_session() else { return cs.out.close(sid, CloseReason::Protocol) };

    // One live session per phone: a new connection replaces the old one.
    cs.inner.end_device_sessions(&dev.id, CloseReason::Replaced);

    let ctl = LiveCtl::new(cs.cancel.child_token());
    lk(&cs.inner.live).insert(sid.0, Live { device_id: dev.id.clone(), ctl: ctl.clone() });
    let (tx, rx) = mpsc::channel::<Vec<u8>>(64);
    cs.entries.insert(sid.0, Entry::Session { tx, live: ctl.clone() });
    if !cs.out.try_send(&Frame::new(FrameType::Accept, sid, reply)) {
        ctl.end(CloseReason::Normal);
    }
    let inner = cs.inner.clone();
    let out = cs.out.clone();
    tokio::spawn(run_session(inner, sid, dev, session, out, rx, ctl));
}

fn map_server_close(code: u16) -> CloseReason {
    match code {
        1013 => CloseReason::Overloaded,
        1008 => CloseReason::Unauthorized,
        1009 | 1002 | 1003 | 1007 | 1011 => CloseReason::Protocol,
        _ => CloseReason::Normal,
    }
}

async fn run_session(inner: Arc<Inner>, sid: Sid, dev: Dev, session: Session, out: OutHandle, mut rx: mpsc::Receiver<Vec<u8>>, ctl: Arc<LiveCtl>) {
    let id = dev.id.clone();
    inner.touch_device(&id).await;
    inner.emit("devices");
    inner.emit("status");

    let serve = inner.serve.read().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(serve) = serve else {
        out.close(sid, CloseReason::Overloaded);
        finish(&inner, sid, &id).await;
        return;
    };
    let (io, mut peer) = ChannelIo::pair(256);
    // The device principal starts with the grant of the moment; `live_grant` keeps it current.
    let principal = Principal::device(dev.id.clone(), dev.name.clone(), dev.grant());
    let served = tokio::spawn(serve(Box::new(io), principal));
    let session = Arc::new(Mutex::new(session));
    let counter = Arc::new(AtomicUsize::new(0));

    // phone -> gateway
    let to_gateway = peer.inbound.clone();
    let in_session = session.clone();
    let in_ctl = ctl.clone();
    let inbound = tokio::spawn(async move {
        loop {
            let ct = tokio::select! {
                _ = in_ctl.cancel.cancelled() => return,
                c = rx.recv() => match c { Some(c) => c, None => { in_ctl.end(CloseReason::Normal); return } },
            };
            let opened = in_session.lock().unwrap_or_else(|e| e.into_inner()).open(&ct);
            match opened {
                Ok(Some(msg)) => {
                    let Ok(text) = String::from_utf8(msg) else { return in_ctl.end(CloseReason::Protocol) };
                    tokio::select! {
                        _ = in_ctl.cancel.cancelled() => return,
                        r = to_gateway.send(text) => if r.is_err() { return in_ctl.end(CloseReason::Normal) },
                    }
                }
                Ok(None) => {}
                // tampered, replayed, reordered or oversized: the session is dead
                Err(_) => return in_ctl.end(CloseReason::Protocol),
            }
        }
    });

    // gateway -> phone
    let mut pacer = Pacer::new(inner.opts.send_rate, inner.opts.send_burst);
    let cap = inner.opts.send_queue_bytes;
    'outer: loop {
        let msg = tokio::select! {
            _ = ctl.cancel.cancelled() => break,
            m = peer.outbound.recv() => m,
        };
        let Some(text) = msg else {
            // the gateway ended the session
            let reason = peer.close_reason().map(|(c, _)| map_server_close(c)).unwrap_or(CloseReason::Normal);
            ctl.end(reason);
            break;
        };
        if text.len() > REMOTE_MAX_MESSAGE {
            tracing::warn!("remote: a gateway message over the remote size limit was dropped");
            continue;
        }
        let chunks = session.lock().unwrap_or_else(|e| e.into_inner()).seal(text.as_bytes());
        let Ok(chunks) = chunks else {
            ctl.end(CloseReason::Protocol);
            break;
        };
        for ct in chunks {
            tokio::select! {
                _ = ctl.cancel.cancelled() => break 'outer,
                _ = pacer.take() => {}
            }
            let frame = Frame::new(FrameType::Data, sid, ct);
            let len = frame.encoded_len();
            if counter.load(Ordering::SeqCst) + len > cap {
                // the phone (or the link) cannot keep up: close like a lagging local socket, the phone resyncs
                ctl.end(CloseReason::Overloaded);
                break 'outer;
            }
            counter.fetch_add(len, Ordering::SeqCst);
            if !out.send(&frame, Some(counter.clone())).await {
                counter.fetch_sub(len, Ordering::SeqCst);
                ctl.end(CloseReason::Normal);
                break 'outer;
            }
        }
    }

    ctl.cancel.cancel();
    out.close(sid, ctl.reason());
    drop(peer);
    inbound.abort();
    if tokio::time::timeout(Duration::from_secs(3), served).await.is_err() {
        tracing::warn!("remote: a gateway session did not end in time");
    }
    finish(&inner, sid, &id).await;
}

async fn finish(inner: &Arc<Inner>, sid: Sid, device_id: &str) {
    lk(&inner.live).remove(&sid.0);
    inner.touch_device(device_id).await;
    inner.emit("devices");
    inner.emit("status");
}
