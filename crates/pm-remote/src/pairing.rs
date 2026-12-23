//! Pairing a phone: offer at the relay, QR link, Noise XXpsk3 (or XX for the short code) as responder, the desktop user's
//! approval, and the stored device. The phone learns the result through one sealed JSON message inside the tunnel.

use pm_remote_proto::pairing::{b64url, format_comparison_number, format_short_code};
use pm_remote_proto::{CloseReason, DeviceGrant, Frame, FrameType, Handshake, Pattern, Session, Sid};
use pm_types::now_ms;
use pm_ui_server::{
    codes, LinkState, PairMode, PairingCandidate, PairingOffer as PublicOffer, PairingState, PairingStatus, RemoteDevice, RemoteError, RemoteResult,
};
use serde_json::{json, Value};

use crate::api::relay_authority;
use crate::core::{lk, Dev, Inner, K_PENDING_REVOKES};
use crate::link::{ConnState, Entry, OutHandle};

pub(crate) struct RelayPhone {
    pub id: String,
    pub name: String,
    pub ed25519_pub: String,
    pub x25519_pub: String,
}

pub(crate) struct Pending {
    pub sid: Sid,
    pub session: Session,
    pub out: OutHandle,
    pub phone: RelayPhone,
}

pub(crate) struct PairSlot {
    pub pair_id: String,
    pub offer: pm_remote_proto::PairingOffer,
    pub mode: PairMode,
    pub expires_ms: i64,
    pub state: PairingState,
    pub candidate: Option<PairingCandidate>,
    pub device: Option<RemoteDevice>,
    pub sid: Option<Sid>,
    pub pending: Option<Pending>,
}

fn is_loopback(authority: &str) -> bool {
    let h = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
    matches!(h, "localhost" | "127.0.0.1" | "[::1]")
}

/// Host of the phone web app for the QR link.
fn app_host(inner: &Inner) -> String {
    if let Some(h) = &inner.opts.app_host {
        return h.clone();
    }
    let a = relay_authority(&inner.relay_url());
    if is_loopback(&a) {
        return a;
    }
    match a.strip_prefix("polymind-relay.") {
        Some(rest) => format!("polymind-app.{rest}"),
        None => a,
    }
}

/// Characters a device name may not hold: control characters, the bidi overrides and isolates the relay refuses too
/// (they make a name read as something else, "\u{202E}enohp" shows as "phone"), and invisible spaces that make a name
/// look like another one. Emoji joiners (U+200D) stay allowed.
pub(crate) fn name_char_refused(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{FEFF}')
}

fn sanitize_name(raw: &str) -> String {
    let n: String = raw.chars().filter(|c| !name_char_refused(*c)).collect::<String>().trim().chars().take(64).collect();
    if n.is_empty() {
        "Phone".to_string()
    } else {
        n
    }
}

pub(crate) fn valid_name(raw: &str) -> Option<String> {
    let n = raw.trim();
    (!n.is_empty() && n.chars().count() <= 64 && !n.chars().any(name_char_refused)).then(|| n.to_string())
}

pub(crate) async fn start(inner: &Inner, mode: PairMode) -> RemoteResult<PublicOffer> {
    {
        let a = lk(&inner.acct);
        if !a.signed_in {
            return Err(RemoteError::new(codes::NOT_SIGNED_IN, "sign in first"));
        }
        if a.terms_required {
            return Err(RemoteError::new(codes::TERMS_REQUIRED, "accept the terms first"));
        }
    }
    if !inner.settings().enabled {
        return Err(RemoteError::new(codes::UNAVAILABLE, "turn remote access on first"));
    }
    let linked = lk(&inner.link).state == LinkState::Connected;
    let desktop_id = lk(&inner.acct).desktop_device_id.clone();
    let (true, Some(desktop_id)) = (linked, desktop_id) else {
        return Err(RemoteError::new(codes::UNAVAILABLE, "this computer is not connected to the relay"));
    };
    let ident = inner.identity().await?;
    cancel(inner, None).await.ok();

    let offer = pm_remote_proto::PairingOffer::generate(&relay_authority(&inner.relay_url()), ident.noise.public_bytes())
        .map_err(|e| RemoteError::new(codes::BAD_REQUEST, e.code().to_string()))?;
    let body = json!({ "desktop_device_id": desktop_id, "psk_hash": b64url(&offer.psk_hash()), "short_code": mode == PairMode::ShortCode });
    let v = inner.authed(reqwest::Method::POST, "/v1/offers", Some(body)).await?;
    let pair_id = v["pair_id"].as_str().unwrap_or_default().to_string();
    let Some(raw) = crate::core::hex_to_16(&pair_id) else {
        return Err(RemoteError::new(codes::RELAY_ERROR, "the relay answered without a pairing id"));
    };
    let mut offer = offer;
    offer.pair_id = raw;
    let (ttl, expires_ms) = offer_expiry(&v, now_ms());
    let url = match mode {
        PairMode::Qr => offer.to_url(&app_host(inner)).map(|u| u.to_string()).map_err(|e| RemoteError::new(codes::BAD_REQUEST, e.code().to_string()))?,
        // A short-code offer is answered with plain XX (the comparison number protects it); a QR link with the psk
        // would not match that pattern, so none is shown.
        PairMode::ShortCode => String::new(),
    };
    let short_code = match mode {
        PairMode::ShortCode => v["short_code"].as_str().map(format_short_code),
        PairMode::Qr => None,
    };
    if mode == PairMode::ShortCode && short_code.is_none() {
        // Nothing to show the user: the phone could never find this offer.
        let _ = inner.authed(reqwest::Method::DELETE, &format!("/v1/offers/{pair_id}"), None).await;
        return Err(RemoteError::new(codes::RELAY_ERROR, "the relay answered without a short code"));
    }
    *lk(&inner.pairing) = Some(PairSlot {
        pair_id: pair_id.clone(),
        offer,
        mode,
        expires_ms,
        state: PairingState::Waiting,
        candidate: None,
        device: None,
        sid: None,
        pending: None,
    });
    // expiry timer
    let weak = inner.me.clone();
    let pid = pair_id.clone();
    tokio::spawn(async move {
        let wait = (expires_ms - now_ms()).max(0) as u64;
        tokio::time::sleep(std::time::Duration::from_millis(wait + 50)).await;
        if let Some(inner) = weak.upgrade() {
            expire_if_due(&inner, &pid);
        }
    });
    inner.emit_with("pairing", json!({ "pairId": pair_id }));
    Ok(PublicOffer { pair_id, url, short_code, expires_at_ms: expires_ms, ttl_secs: ttl })
}

/// Lifetime of an offer on this computer's clock. The relative `ttl_secs` wins over the relay's absolute `expires_at`:
/// a computer clock that is a few minutes off would otherwise expire the code at once (or keep a dead one up).
fn offer_expiry(v: &Value, now: i64) -> (u64, i64) {
    let ttl = match v["ttl_secs"].as_u64() {
        Some(t) => t,
        None => v["expires_at"].as_i64().map(|at| (at - now / 1000).max(0) as u64).unwrap_or(300),
    }
    .clamp(1, 3600);
    (ttl, now + ttl as i64 * 1000)
}

fn expire_if_due(inner: &Inner, pair_id: &str) {
    let closing = {
        let mut g = lk(&inner.pairing);
        let Some(s) = g.as_mut() else { return };
        if s.pair_id != pair_id || now_ms() < s.expires_ms || !matches!(s.state, PairingState::Waiting | PairingState::Connecting | PairingState::NeedsApproval) {
            return;
        }
        s.state = PairingState::Expired;
        s.candidate = None;
        s.pending.take()
    };
    if let Some(p) = closing {
        p.out.close(p.sid, CloseReason::Timeout);
    }
    inner.emit_with("pairing", json!({ "pairId": pair_id }));
}

/// OPEN with target kind 1: a phone opens the offer.
pub(crate) fn open_pairing(cs: &mut ConnState, sid: Sid, target: [u8; 16], noise1: &[u8]) {
    let pair_hex = hex::encode(target);
    let (pattern, psk) = {
        let g = lk(&cs.inner.pairing);
        match g.as_ref() {
            Some(s) if s.pair_id == pair_hex && s.state == PairingState::Waiting && now_ms() < s.expires_ms => match s.mode {
                PairMode::Qr => (Pattern::XXpsk3, Some(s.offer.psk)),
                PairMode::ShortCode => (Pattern::XX, None),
            },
            _ => return cs.out.close(sid, CloseReason::NotFound),
        }
    };
    let Ok(mut hs) = Handshake::responder(pattern, &cs.identity.noise, psk.as_ref()) else { return cs.out.close(sid, CloseReason::Protocol) };
    if hs.read_message(noise1).is_err() {
        return cs.out.close(sid, CloseReason::Protocol);
    }
    let Ok(msg2) = hs.write_message(b"") else { return cs.out.close(sid, CloseReason::Protocol) };
    {
        let mut g = lk(&cs.inner.pairing);
        match g.as_mut() {
            Some(s) if s.pair_id == pair_hex && s.state == PairingState::Waiting => {
                s.state = PairingState::Connecting;
                s.sid = Some(sid);
            }
            _ => return cs.out.close(sid, CloseReason::NotFound),
        }
    }
    if !cs.out.try_send(&Frame::new(FrameType::Accept, sid, msg2)) {
        pair_failed(&cs.inner, &pair_hex, "LINK_LOST");
        return;
    }
    cs.entries.insert(sid.0, Entry::PairHs { hs: Box::new(hs), pair: pair_hex.clone() });
    cs.inner.emit_with("pairing", json!({ "pairId": pair_hex }));
}

/// Third handshake message arrived.
pub(crate) fn on_msg3(cs: &mut ConnState, sid: Sid, mut hs: Box<Handshake>, pair: String, payload: &[u8]) {
    if hs.read_message(payload).is_err() || !hs.is_finished() {
        pair_failed(&cs.inner, &pair, "HANDSHAKE");
        return cs.out.close(sid, CloseReason::Protocol);
    }
    let (Some(remote), Ok(sas)) = (hs.remote_static(), hs.comparison_number()) else {
        pair_failed(&cs.inner, &pair, "HANDSHAKE");
        return cs.out.close(sid, CloseReason::Protocol);
    };
    let Ok(session) = hs.into_session() else {
        pair_failed(&cs.inner, &pair, "HANDSHAKE");
        return cs.out.close(sid, CloseReason::Protocol);
    };
    cs.entries.insert(sid.0, Entry::PairWait);
    let inner = cs.inner.clone();
    let out = cs.out.clone();
    tokio::spawn(finish_msg3(inner, sid, pair, session, remote, sas, out));
}

/// Looks the phone up at the relay (its device id and name), then hands the decision to the desktop user.
async fn finish_msg3(inner: std::sync::Arc<Inner>, sid: Sid, pair: String, session: Session, remote: [u8; 32], sas: u32, out: OutHandle) {
    let x = b64url(&remote);
    let found = match inner.authed(reqwest::Method::GET, "/v1/devices", None).await {
        Ok(v) => v["devices"].as_array().and_then(|l| {
            l.iter()
                .find(|d| d["kind"] == "phone" && d["x25519_pub"] == x.as_str() && d["revoked_at"].is_null())
                .map(|d| RelayPhone {
                    id: d["id"].as_str().unwrap_or_default().to_string(),
                    name: sanitize_name(d["name"].as_str().unwrap_or("")),
                    ed25519_pub: d["ed25519_pub"].as_str().unwrap_or_default().to_string(),
                    x25519_pub: x.clone(),
                })
        }),
        Err(_) => None,
    };
    let Some(phone) = found.filter(|p| crate::core::hex_to_16(&p.id).is_some() && !p.ed25519_pub.is_empty()) else {
        pair_failed(&inner, &pair, "PHONE_NOT_ENROLLED");
        return out.close(sid, CloseReason::NotFound);
    };
    let mode = {
        let mut g = lk(&inner.pairing);
        match g.as_mut() {
            Some(s) if s.pair_id == pair && s.state == PairingState::Connecting && s.sid == Some(sid) => {
                s.state = PairingState::NeedsApproval;
                let mode = s.mode;
                // Both modes show the number: the phone shows it too, and comparing it also catches a QR code someone else scanned.
                s.candidate = Some(PairingCandidate { name: phone.name.clone(), comparison_number: Some(format_comparison_number(sas)) });
                s.pending = Some(Pending { sid, session, out: out.clone(), phone });
                mode
            }
            _ => {
                drop(g);
                return out.close(sid, CloseReason::NotFound);
            }
        }
    };
    let _ = mode;
    inner.emit_with("pairing", json!({ "pairId": pair }));
    // keep the relay session alive while the user decides (the relay drops a session silent for 90 s)
    let weak = inner.me.clone();
    let every = inner.opts.pairing_keepalive;
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(every).await;
            let Some(inner) = weak.upgrade() else { return };
            let alive = {
                let mut g = lk(&inner.pairing);
                match g.as_mut() {
                    Some(s) if s.pair_id == pair && s.state == PairingState::NeedsApproval => match s.pending.as_mut() {
                        Some(p) if p.sid == sid => {
                            for f in seal_json(p, &json!({ "polymind": "pairing", "status": "waiting" })) {
                                p.out.try_send(&f);
                            }
                            true
                        }
                        _ => false,
                    },
                    _ => false,
                }
            };
            if !alive {
                return;
            }
        }
    });
}

fn seal_json(p: &mut Pending, v: &Value) -> Vec<Frame> {
    match p.session.seal(v.to_string().as_bytes()) {
        Ok(chunks) => chunks.into_iter().map(|c| Frame::new(FrameType::Data, p.sid, c)).collect(),
        Err(_) => Vec::new(),
    }
}

async fn reply_and_close(mut p: Pending, v: Value) {
    for f in seal_json(&mut p, &v) {
        if !p.out.send(&f, None).await {
            return;
        }
    }
    p.out.close(p.sid, CloseReason::Normal);
}

pub(crate) fn pair_failed(inner: &Inner, pair: &str, _code: &str) {
    let changed = {
        let mut g = lk(&inner.pairing);
        match g.as_mut() {
            Some(s) if s.pair_id == pair && matches!(s.state, PairingState::Waiting | PairingState::Connecting | PairingState::NeedsApproval) => {
                s.state = PairingState::Failed;
                s.candidate = None;
                s.pending = None;
                true
            }
            _ => false,
        }
    };
    if changed {
        inner.emit_with("pairing", json!({ "pairId": pair }));
    }
}

/// The phone closed or misbehaved while the desktop was deciding.
pub(crate) fn phone_gone(inner: &Inner, sid: Sid) {
    let pair = {
        let g = lk(&inner.pairing);
        g.as_ref().filter(|s| s.sid == Some(sid) && matches!(s.state, PairingState::Connecting | PairingState::NeedsApproval)).map(|s| s.pair_id.clone())
    };
    if let Some(p) = pair {
        pair_failed(inner, &p, "PHONE_CLOSED");
    }
}

/// The relay connection went away: a handshake in progress cannot finish.
pub(crate) fn link_lost(inner: &Inner) {
    let pair = {
        let g = lk(&inner.pairing);
        g.as_ref().filter(|s| matches!(s.state, PairingState::Connecting | PairingState::NeedsApproval)).map(|s| s.pair_id.clone())
    };
    if let Some(p) = pair {
        pair_failed(inner, &p, "LINK_LOST");
    }
}

pub(crate) fn status(inner: &Inner, pair_id: &str) -> RemoteResult<PairingStatus> {
    expire_if_due(inner, pair_id);
    let g = lk(&inner.pairing);
    match g.as_ref() {
        Some(s) if s.pair_id == pair_id => Ok(PairingStatus { pair_id: s.pair_id.clone(), state: s.state, expires_at_ms: s.expires_ms, candidate: s.candidate.clone(), device: s.device.clone() }),
        _ => Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no such pairing")),
    }
}

pub(crate) async fn approve(inner: &Inner, pair_id: &str, grant: DeviceGrant, name: Option<String>) -> RemoteResult<RemoteDevice> {
    expire_if_due(inner, pair_id);
    // A bad name is refused before anything changes, so the user can fix it and approve again.
    let chosen = match name {
        Some(n) => Some(valid_name(&n).ok_or_else(|| RemoteError::new(codes::BAD_REQUEST, "the name must be 1 to 64 printable characters"))?),
        None => None,
    };
    let pending = {
        let mut g = lk(&inner.pairing);
        match g.as_mut() {
            Some(s) if s.pair_id == pair_id => {
                if s.state != PairingState::NeedsApproval {
                    return Err(RemoteError::new(codes::BAD_REQUEST, "this pairing is not waiting for approval"));
                }
                s.pending.take()
            }
            _ => return Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no such pairing")),
        }
    };
    let Some(p) = pending else { return Err(RemoteError::new(codes::BAD_REQUEST, "this pairing is not waiting for approval")) };
    let name = chosen.unwrap_or_else(|| p.phone.name.clone());
    let Some(x_bytes) = pm_remote_proto::pairing::b64url_decode_exact::<32>(&p.phone.x25519_pub) else {
        return Err(RemoteError::new(codes::BAD_REQUEST, "bad phone key"));
    };
    // The relay counts this phone against the account's limit from now on (a phone that never pairs expires there).
    if let Err(e) = inner.authed(reqwest::Method::POST, &format!("/v1/devices/{}/paired", p.phone.id), Some(json!({}))).await {
        // Put the phone back: the user can free a slot or deny, the dialog stays where it was.
        let mut g = lk(&inner.pairing);
        match g.as_mut() {
            Some(s) if s.pair_id == pair_id && s.state == PairingState::NeedsApproval && s.pending.is_none() => s.pending = Some(p),
            _ => p.out.close(p.sid, CloseReason::Normal),
        }
        return Err(e);
    }
    // The user may have denied or cancelled while the relay call ran, or the offer expired, the phone left or the link
    // dropped. Then that answer stands: the phone is told so and the relay forgets the pairing again.
    let ended = {
        let g = lk(&inner.pairing);
        match g.as_ref() {
            Some(s) if s.pair_id == pair_id && s.state == PairingState::NeedsApproval => None,
            Some(s) if s.pair_id == pair_id => Some(s.state),
            _ => Some(PairingState::Cancelled),
        }
    };
    if let Some(state) = ended {
        // The phone app knows `denied` and `cancelled` (anything else would read as approved).
        let word = if state == PairingState::Denied { "denied" } else { "cancelled" };
        let phone_id = p.phone.id.clone();
        tokio::spawn(reply_and_close(p, json!({ "polymind": "pairing", "status": word })));
        let _ = inner.authed(reqwest::Method::DELETE, &format!("/v1/devices/{phone_id}"), None).await;
        return Err(RemoteError::new(codes::BAD_REQUEST, "this pairing ended while it was being approved"));
    }
    let dev = Dev {
        id: p.phone.id.clone(),
        name,
        ed25519_pub: p.phone.ed25519_pub.clone(),
        x25519_pub: p.phone.x25519_pub.clone(),
        x_bytes,
        scope: grant.scope,
        approve_dangerous: grant.approve_dangerous,
        created_ms: now_ms(),
        last_seen_ms: None,
        revoked_ms: None,
    };
    if let Err(e) = inner.store.remote_device_upsert(&dev.row()).await {
        tracing::warn!("remote: could not save the paired phone: {e}");
        pair_failed(inner, pair_id, "STORE");
        p.out.close(p.sid, CloseReason::Overloaded);
        return Err(RemoteError::new(codes::UNAVAILABLE, "could not save the paired phone"));
    }
    {
        let mut g = inner.devices.write().unwrap_or_else(|e| e.into_inner());
        g.retain(|d| d.id != dev.id && d.x_bytes != dev.x_bytes);
        g.push(dev.clone());
    }
    // A phone removed here while the relay could not be told is queued for removal there. Paired again, it must leave
    // that queue, or the next connect would remove it at the relay and cut the new pairing (S2-182).
    if let Some(list) = inner.kv_get(K_PENDING_REVOKES) {
        let left = list.split(',').filter(|s| !s.is_empty() && *s != dev.id).collect::<Vec<_>>().join(",");
        if left.is_empty() {
            inner.kv_del(K_PENDING_REVOKES).await;
        } else if left != list {
            inner.kv_put(K_PENDING_REVOKES, &left).await;
        }
    }
    let public = inner.dev_to_public(&dev);
    {
        let mut g = lk(&inner.pairing);
        if let Some(s) = g.as_mut().filter(|s| s.pair_id == pair_id) {
            s.state = PairingState::Approved;
            s.candidate = None;
            s.device = Some(public.clone());
        }
    }
    let result = json!({
        "polymind": "pairing", "status": "approved", "deviceId": dev.id, "scope": dev.scope.as_str(),
        "approveDangerous": dev.approve_dangerous, "desktopName": inner.settings().device_name,
        "desktopId": lk(&inner.acct).desktop_device_id.clone(),
    });
    tokio::spawn(reply_and_close(p, result));
    inner.audit("paired", Some((&dev.id, &dev.name)));
    inner.emit("devices");
    inner.emit("status");
    inner.emit_with("pairing", json!({ "pairId": pair_id }));
    Ok(public)
}

pub(crate) async fn deny(inner: &Inner, pair_id: &str) -> RemoteResult<()> {
    finish_without_device(inner, pair_id, PairingState::Denied, "denied").await
}

/// Cancel one pairing (`Some(id)`) or whatever is in progress (`None`, used when a new offer starts).
pub(crate) async fn cancel(inner: &Inner, pair_id: Option<&str>) -> RemoteResult<()> {
    let id = match pair_id {
        Some(i) => i.to_string(),
        None => match lk(&inner.pairing).as_ref() {
            Some(s) if matches!(s.state, PairingState::Waiting | PairingState::Connecting | PairingState::NeedsApproval) => s.pair_id.clone(),
            _ => return Ok(()),
        },
    };
    let was_waiting = lk(&inner.pairing).as_ref().is_some_and(|s| s.pair_id == id && s.state == PairingState::Waiting);
    let r = finish_without_device(inner, &id, PairingState::Cancelled, "cancelled").await;
    if was_waiting {
        // best effort: the relay forgets the offer (it expires by itself otherwise)
        let _ = inner.authed(reqwest::Method::DELETE, &format!("/v1/offers/{id}"), None).await;
    }
    r
}

async fn finish_without_device(inner: &Inner, pair_id: &str, to: PairingState, word: &str) -> RemoteResult<()> {
    let pending = {
        let mut g = lk(&inner.pairing);
        match g.as_mut() {
            Some(s) if s.pair_id == pair_id => {
                if matches!(s.state, PairingState::Approved | PairingState::Denied | PairingState::Expired | PairingState::Cancelled | PairingState::Failed) {
                    return Ok(());
                }
                s.state = to;
                s.candidate = None;
                s.pending.take()
            }
            _ => return Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no such pairing")),
        }
    };
    if let Some(p) = pending {
        tokio::spawn(reply_and_close(p, json!({ "polymind": "pairing", "status": word })));
    }
    inner.emit_with("pairing", json!({ "pairId": pair_id }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_expiry_follows_the_local_clock() {
        let now = 1_000_000_000_000;
        // the relay's clock is an hour ahead: the relative ttl still gives five minutes from now
        let v = json!({ "ttl_secs": 300, "expires_at": now / 1000 + 3600 + 300 });
        assert_eq!(offer_expiry(&v, now), (300, now + 300_000));
        // only an absolute time: what is left of it
        assert_eq!(offer_expiry(&json!({ "expires_at": now / 1000 + 120 }), now), (120, now + 120_000));
        // nothing, nonsense or already past: sane bounds
        assert_eq!(offer_expiry(&json!({}), now).0, 300);
        assert_eq!(offer_expiry(&json!({ "ttl_secs": 0 }), now).0, 1);
        assert_eq!(offer_expiry(&json!({ "ttl_secs": u64::MAX }), now).0, 3600);
        assert_eq!(offer_expiry(&json!({ "expires_at": 5 }), now).0, 1);
    }

    #[test]
    fn names_and_hosts() {
        assert_eq!(valid_name("  Kitchen tablet "), Some("Kitchen tablet".to_string()));
        assert_eq!(valid_name(&"ş".repeat(64)), Some("ş".repeat(64)), "64 letters, not 64 bytes");
        assert_eq!(valid_name(&"ş".repeat(65)), None);
        assert_eq!(valid_name("a\nb"), None);
        assert_eq!(valid_name("   "), None);
        assert_eq!(sanitize_name("\u{7}Pixel\u{1b} 8"), "Pixel 8");
        // bidi overrides and invisible spaces would let a name pose as another one (the relay refuses them too)
        for spoof in ["\u{202E}enohp tseT", "Pix\u{200B}el 8", "a\u{2066}b", "\u{FEFF}Mac"] {
            assert_eq!(valid_name(spoof), None, "{spoof:?}");
        }
        assert_eq!(sanitize_name("\u{202E}Pix\u{200B}el"), "Pixel");
        assert_eq!(valid_name("👩\u{200D}💻 laptop").as_deref(), Some("👩\u{200D}💻 laptop"), "emoji joiners stay");
        assert_eq!(sanitize_name(""), "Phone");
        assert_eq!(sanitize_name(&"é".repeat(100)).chars().count(), 64);
        assert!(is_loopback("127.0.0.1:8100") && is_loopback("localhost") && is_loopback("[::1]:9"));
        assert!(!is_loopback("polymind-relay.example.org"));
    }
}
