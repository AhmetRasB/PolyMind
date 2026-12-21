//! Device registry: enrol (public keys only), list, rename, revoke. Revocation closes live sockets.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::{get, patch};
use axum::{Json, Router};
use ed25519_dalek::VerifyingKey;
use rusqlite::{params, OptionalExtension};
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
    if n.is_empty() || n.chars().count() > 64 || n.chars().any(|c| c.is_control()) {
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
        online: false,
    })
}

pub const DEVICE_COLS: &str = "id, name, kind, ed25519_pub, x25519_pub, created_at, last_seen, revoked_at";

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
    let (dev, created, email) = st
        .db
        .call(move |c| {
            let tx = c.transaction()?;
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
                return Ok((d, false, None));
            }
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM devices WHERE account_id = ?1 AND kind = ?2 AND revoked_at IS NULL", params![acc, kind], |r| r.get(0))?;
            let max = if kind == "desktop" { max_d } else { max_p };
            if count >= max {
                return Err(ApiError::conflict("LIMIT_REACHED", "device limit reached, revoke a device first")
                    .with_details(json!({ "kind": kind, "max": max })));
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
            Ok((d, true, email))
        })
        .await?;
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
    st.db
        .call(move |c| {
            let tx = c.transaction()?;
            let row: Option<(String, Option<i64>)> = tx
                .query_row("SELECT kind, revoked_at FROM devices WHERE id = ?1 AND account_id = ?2", params![did, acc], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((kind, revoked)) = row else {
                return Err(ApiError::not_found("DEVICE_NOT_FOUND", "no such device"));
            };
            if revoked.is_none() {
                tx.execute("UPDATE devices SET revoked_at = ?2 WHERE id = ?1", params![did, now])?;
                tx.execute("DELETE FROM push_tokens WHERE device_id = ?1", [&did])?;
                tx.execute("UPDATE offers SET destroyed_at = ?2 WHERE desktop_id = ?1 AND destroyed_at IS NULL", params![did, now])?;
                record_event(&tx, &acc, "device_revoked", Some(&kind), Some(&ip_s), now)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    // Live sockets and sessions close right away (well inside the 5 s target).
    st.hub.kick_device(&id);
    Ok(Json(json!({ "revoked": true, "id": id })))
}
