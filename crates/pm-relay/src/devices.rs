//! Device registry: enrol (public keys only), list, rename, revoke, mark a phone as paired. Revocation closes live sockets.
//!
//! Phones: only phones a desktop approved (`paired_at` set through `POST /v1/devices/{id}/paired`) count against the
//! account's phone limit. A phone that enrolled but never paired (abandoned sign-in, cleared browser data, a second
//! browser) is removed after [`UNPAIRED_PHONE_TTL_SECS`] and is evicted (oldest first) when too many are waiting, so it
//! can never lock the account out of pairing.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use ed25519_dalek::VerifyingKey;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::AppState;
use crate::error::{ApiError, ApiResult};
use crate::limits::Rule;
use crate::mailer::MailTemplate;
use crate::session::{record_event, Authed};
use crate::util::{b64, b64_decode, new_id, ApiJson, ClientIp};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/devices", get(list).post(enroll))
        .route("/v1/devices/{id}", patch(rename).delete(revoke))
        .route("/v1/devices/{id}/paired", post(mark_paired))
}

/// A phone that never paired is removed this long after it enrolled (or was last seen).
pub const UNPAIRED_PHONE_TTL_SECS: i64 = 15 * 60;

const UNPAIRED: &str = "kind = 'phone' AND paired_at IS NULL AND revoked_at IS NULL";

/// Delete never-paired phones whose enrolment (or last sign of life) is at or before `cutoff`; one account or all.
pub fn purge_unpaired(conn: &Connection, account: Option<&str>, cutoff: i64) -> rusqlite::Result<usize> {
    Ok(purge_unpaired_ids(conn, account, cutoff)?.len())
}

/// [`purge_unpaired`], returning the removed device ids so their live sockets can be closed (`Hub::kick_device`).
pub fn purge_unpaired_ids(conn: &Connection, account: Option<&str>, cutoff: i64) -> rusqlite::Result<Vec<String>> {
    let stale = "MAX(created_at, COALESCE(last_seen, 0)) <= ?1";
    let ids: Vec<String> = match account {
        Some(acc) => {
            let mut stmt = conn.prepare(&format!("SELECT id FROM devices WHERE account_id = ?2 AND {UNPAIRED} AND {stale}"))?;
            let v = stmt.query_map(params![cutoff, acc], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            v
        }
        None => {
            let mut stmt = conn.prepare(&format!("SELECT id FROM devices WHERE {UNPAIRED} AND {stale}"))?;
            let v = stmt.query_map(params![cutoff], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            v
        }
    };
    for id in &ids {
        conn.execute("DELETE FROM devices WHERE id = ?1", [id])?;
    }
    Ok(ids)
}

#[derive(Debug, Serialize)]
pub struct DeviceOut {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub ed25519_pub: String,
    pub x25519_pub: String,
    pub created_at: i64,
    pub last_seen: Option<i64>,
    pub revoked_at: Option<i64>,
    /// Phones: when a desktop approved the pairing; `None` while it waits (it does not count against the limit then).
    pub paired_at: Option<i64>,
    pub online: bool,
}

#[derive(Deserialize)]
struct EnrollReq {
    kind: String,
    name: String,
    ed25519_pub: String,
    x25519_pub: String,
}

#[derive(Deserialize)]
struct RenameReq {
    name: String,
}

#[derive(Deserialize)]
struct ListQuery {
    include_revoked: Option<bool>,
}

fn clean_name(name: &str) -> ApiResult<String> {
    let n = name.trim();
    // Bidi overrides and isolates are refused too: they could make the name in the "new device" mail and in
    // the device list read as something else (emoji joiners and other format characters stay allowed).
    let bidi = |c: char| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}');
    if n.is_empty() || n.chars().count() > 64 || n.chars().any(|c| c.is_control() || bidi(c)) {
        return Err(ApiError::bad_request("device name must be 1 to 64 printable characters"));
    }
    Ok(n.to_string())
}

fn key32(s: &str, what: &str) -> ApiResult<Vec<u8>> {
    match b64_decode(s) {
        Some(b) if b.len() == 32 => Ok(b),
        _ => Err(ApiError::bad_request(format!("{what} must be 32 bytes, base64url without padding"))),
    }
}

pub fn map_device(r: &rusqlite::Row<'_>) -> rusqlite::Result<DeviceOut> {
    Ok(DeviceOut {
        id: r.get(0)?,
        name: r.get(1)?,
        kind: r.get(2)?,
        ed25519_pub: b64(&r.get::<_, Vec<u8>>(3)?),
        x25519_pub: b64(&r.get::<_, Vec<u8>>(4)?),
        created_at: r.get(5)?,
        last_seen: r.get(6)?,
        revoked_at: r.get(7)?,
        paired_at: r.get(8)?,
        online: false,
    })
}

pub const DEVICE_COLS: &str = "id, name, kind, ed25519_pub, x25519_pub, created_at, last_seen, revoked_at, paired_at";

async fn list(State(st): State<Arc<AppState>>, auth: Authed, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    let acc = auth.account_id.clone();
    let all = q.include_revoked.unwrap_or(false);
    let mut devices: Vec<DeviceOut> = st
        .db
        .call(move |c| {
            let sql = format!("SELECT {DEVICE_COLS} FROM devices WHERE account_id = ?1 {} ORDER BY created_at", if all { "" } else { "AND revoked_at IS NULL" });
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map([acc], map_device)?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    for d in devices.iter_mut() {
        d.online = d.revoked_at.is_none() && st.hub.is_online(&d.id);
    }
    Ok(Json(json!({ "devices": devices })))
}

async fn enroll(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, auth: Authed, ApiJson(req): ApiJson<EnrollReq>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    if req.kind != "desktop" && req.kind != "phone" {
        return Err(ApiError::bad_request("kind must be desktop or phone"));
    }
    let name = clean_name(&req.name)?;
    let ed = key32(&req.ed25519_pub, "ed25519_pub")?;
    let x = key32(&req.x25519_pub, "x25519_pub")?;
    let ed_arr: [u8; 32] = ed.clone().try_into().map_err(|_| ApiError::bad_request("bad key"))?;
    VerifyingKey::from_bytes(&ed_arr).map_err(|_| ApiError::bad_request("ed25519_pub is not a valid public key"))?;
    let now = st.clock.now();
    let (acc, kind, ip_s) = (auth.account_id.clone(), req.kind.clone(), ip.to_string());
    let (max_d, max_p) = (st.cfg.max_desktops_per_account as i64, st.cfg.max_phones_per_account as i64);
    let ttl = st.cfg.unpaired_phone_ttl_secs as i64;
    let (dev, created, email, evicted) = st
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            // Stale waiting phones are removed here too; their sockets are closed with the evicted ones below.
            let mut evicted: Vec<String> = if kind == "phone" { purge_unpaired_ids(&tx, Some(&acc), now - ttl)? } else { Vec::new() };
            let existing = tx
                .query_row(
                    &format!("SELECT {DEVICE_COLS} FROM devices WHERE account_id = ?1 AND ed25519_pub = ?2"),
                    params![acc, ed],
                    map_device,
                )
                .optional()?;
            if let Some(d) = existing {
                if d.revoked_at.is_some() {
                    return Err(ApiError::forbidden("DEVICE_REVOKED", "this device key was revoked"));
                }
                if d.kind == "phone" && d.paired_at.is_none() {
                    // A phone that is still pairing shows a sign of life: its waiting time starts again.
                    tx.execute("UPDATE devices SET last_seen = ?2 WHERE id = ?1", params![d.id, now])?;
                }
                tx.commit()?;
                return Ok((d, false, None, evicted));
            }
            // Phones: only paired ones count (unpaired ones are evicted below instead of blocking the account).
            let filter = if kind == "phone" { "AND paired_at IS NOT NULL" } else { "" };
            let count: i64 = tx.query_row(
                &format!("SELECT COUNT(*) FROM devices WHERE account_id = ?1 AND kind = ?2 AND revoked_at IS NULL {filter}"),
                params![acc, kind],
                |r| r.get(0),
            )?;
            let max = if kind == "desktop" { max_d } else { max_p };
            if count >= max {
                return Err(ApiError::conflict("LIMIT_REACHED", "device limit reached, revoke a device first")
                    .with_details(json!({ "kind": kind, "max": max })));
            }
            if kind == "phone" {
                // At most `max` phones may wait for pairing at once: the oldest waiting one makes room.
                let waiting: Vec<String> = {
                    let mut stmt = tx.prepare(&format!("SELECT id FROM devices WHERE account_id = ?1 AND {UNPAIRED} ORDER BY created_at, rowid"))?;
                    let v = stmt.query_map([&acc], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
                    v
                };
                let excess = (waiting.len() as i64 + 1 - max.max(1)).max(0) as usize;
                for id in waiting.into_iter().take(excess) {
                    tx.execute("DELETE FROM devices WHERE id = ?1", [&id])?;
                    evicted.push(id);
                }
            }
            let id = new_id();
            tx.execute(
                "INSERT INTO devices (id, account_id, name, kind, ed25519_pub, x25519_pub, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, acc, name, kind, ed, x, now],
            )?;
            record_event(&tx, &acc, "device_added", Some(&kind), Some(&ip_s), now)?;
            let email: Option<String> = tx.query_row("SELECT email FROM accounts WHERE id = ?1", [&acc], |r| r.get(0))?;
            let d = tx.query_row(&format!("SELECT {DEVICE_COLS} FROM devices WHERE id = ?1"), [&id], map_device)?;
            tx.commit()?;
            Ok((d, true, email, evicted))
        })
        .await?;
    for id in &evicted {
        st.hub.kick_device(id);
    }
    if created && dev.kind == "phone" {
        notify_new_device(&st, email, dev.name.clone(), now);
    }
    Ok(Json(json!({ "device": dev, "created": created })))
}

/// Best effort "a new phone was added" mail. It only uses the global hourly budget and never fails the call.
fn notify_new_device(st: &Arc<AppState>, email: Option<String>, device_name: String, now: i64) {
    let (Some(email), Some(mailer)) = (email, st.mailer.clone()) else { return };
    if st
        .limiter
        .try_acquire(&[Rule { key: "mail:global", limit: st.cfg.mail_budget_per_hour, window_secs: 3600 }], now)
        .is_err()
    {
        return;
    }
    tokio::spawn(async move {
        let _ = mailer.send(&email, &MailTemplate::NewDevice { device_name }).await;
    });
}

/// The desktop approved this phone: from now on it counts against the phone limit and is never purged as unpaired.
/// Idempotent. `LIMIT_REACHED` when the account already has the most paired phones.
async fn mark_paired(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, auth: Authed, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    let now = st.clock.now();
    let max = st.cfg.max_phones_per_account as i64;
    let (acc, ip_s) = (auth.account_id.clone(), ip.to_string());
    let dev = st
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let d = tx
                .query_row(&format!("SELECT {DEVICE_COLS} FROM devices WHERE id = ?1 AND account_id = ?2 AND kind = 'phone' AND revoked_at IS NULL"), params![id, acc], map_device)
                .optional()?
                .ok_or_else(|| ApiError::not_found("DEVICE_NOT_FOUND", "no such phone"))?;
            if d.paired_at.is_some() {
                return Ok(d);
            }
            let paired: i64 = tx.query_row(
                "SELECT COUNT(*) FROM devices WHERE account_id = ?1 AND kind = 'phone' AND revoked_at IS NULL AND paired_at IS NOT NULL",
                [&acc],
                |r| r.get(0),
            )?;
            if paired >= max {
                return Err(ApiError::conflict("LIMIT_REACHED", "device limit reached, revoke a device first").with_details(json!({ "kind": "phone", "max": max })));
            }
            tx.execute("UPDATE devices SET paired_at = ?2 WHERE id = ?1", params![id, now])?;
            record_event(&tx, &acc, "device_paired", Some("phone"), Some(&ip_s), now)?;
            let d = tx.query_row(&format!("SELECT {DEVICE_COLS} FROM devices WHERE id = ?1"), [&id], map_device)?;
            tx.commit()?;
            Ok(d)
        })
        .await?;
    Ok(Json(json!({ "device": dev })))
}

async fn rename(State(st): State<Arc<AppState>>, auth: Authed, Path(id): Path<String>, ApiJson(req): ApiJson<RenameReq>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    let name = clean_name(&req.name)?;
    let acc = auth.account_id.clone();
    let n = st
        .db
        .call(move |c| Ok(c.execute("UPDATE devices SET name = ?3 WHERE id = ?1 AND account_id = ?2 AND revoked_at IS NULL", params![id, acc, name])?))
        .await?;
    if n == 0 {
        return Err(ApiError::not_found("DEVICE_NOT_FOUND", "no such device"));
    }
    Ok(Json(json!({ "ok": true })))
}

async fn revoke(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, auth: Authed, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    let now = st.clock.now();
    let (acc, did, ip_s) = (auth.account_id.clone(), id.clone(), ip.to_string());
    let newly_revoked_phone = st
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let row: Option<(String, Option<i64>)> = tx
                .query_row("SELECT kind, revoked_at FROM devices WHERE id = ?1 AND account_id = ?2", params![did, acc], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((kind, revoked)) = row else {
                return Err(ApiError::not_found("DEVICE_NOT_FOUND", "no such device"));
            };
            let newly = revoked.is_none();
            if newly {
                tx.execute("UPDATE devices SET revoked_at = ?2 WHERE id = ?1", params![did, now])?;
                tx.execute("DELETE FROM push_tokens WHERE device_id = ?1", [&did])?;
                tx.execute("UPDATE offers SET destroyed_at = ?2 WHERE desktop_id = ?1 AND destroyed_at IS NULL", params![did, now])?;
                record_event(&tx, &acc, "device_revoked", Some(&kind), Some(&ip_s), now)?;
            }
            tx.commit()?;
            Ok(newly && kind == "phone")
        })
        .await?;
    // Live sockets and sessions close right away (well inside the 5 s target).
    st.hub.kick_device(&id);
    if newly_revoked_phone {
        st.hub.notify_phone_revoked(&auth.account_id);
    }
    Ok(Json(json!({ "revoked": true, "id": id })))
}
