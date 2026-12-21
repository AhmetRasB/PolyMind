//! Pairing offers: single use, 5 minutes, destroyed after 5 failed OPEN attempts, short-code lookups
//! limited to 5 per offer. The relay stores only `hash(psk)` (opaque to it) and a hash of the short code.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::routing::{delete, post};
use axum::{Json, Router};
use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::error::{ApiError, ApiResult};
use crate::limits::Rule;
use crate::session::Authed;
use crate::util::{b64, b64_decode, new_id, sha256_hex, ApiJson};

pub const OFFER_TTL_SECS: i64 = 5 * 60;
pub const MAX_FAILED_OPENS: i64 = 5;
pub const MAX_SHORT_CODE_LOOKUPS: i64 = 5;
use pm_remote_proto::constants::{SHORT_CODE_ALPHABET, SHORT_CODE_LEN};
use pm_remote_proto::pairing::normalize_short_code;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/offers", post(create))
        .route("/v1/offers/lookup", post(lookup))
        .route("/v1/offers/{pair_id}", delete(cancel))
}

#[derive(Deserialize)]
struct CreateReq {
    desktop_device_id: String,
    /// 32 bytes, base64url: `hash(psk)`; the relay never sees the psk.
    psk_hash: String,
    #[serde(default)]
    short_code: bool,
}

#[derive(Deserialize)]
struct LookupReq {
    pair_id: Option<String>,
    short_code: Option<String>,
}

fn gen_short_code() -> String {
    let mut rng = rand::rng();
    (0..SHORT_CODE_LEN).map(|_| SHORT_CODE_ALPHABET[rng.random_range(0..SHORT_CODE_ALPHABET.len())] as char).collect()
}

/// Hash of the canonical code; `None` when the input is not a well-formed short code.
fn short_code_hash(code: &str) -> Option<String> {
    let norm = normalize_short_code(code)?;
    Some(sha256_hex(format!("polymind-short-code-v1:{norm}").as_bytes()))
}

async fn create(State(st): State<Arc<AppState>>, auth: Authed, ApiJson(req): ApiJson<CreateReq>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    let psk_hash = match b64_decode(&req.psk_hash) {
        Some(b) if b.len() == 32 => b,
        _ => return Err(ApiError::bad_request("psk_hash must be 32 bytes, base64url without padding")),
    };
    let now = st.clock.now();
    let key = format!("offers:acct:{}", auth.account_id);
    st.limiter
        .try_acquire(&[Rule { key: &key, limit: st.cfg.offers_per_account_hour, window_secs: 3600 }], now)
        .map_err(|d| ApiError::rate_limited("account", d.retry_after))?;
    let (acc, desktop, want_code) = (auth.account_id.clone(), req.desktop_device_id.clone(), req.short_code);
    let (pair_id, code) = st
        .db
        .call(move |c| {
            let ok: Option<i64> = c
                .query_row(
                    "SELECT 1 FROM devices WHERE id = ?1 AND account_id = ?2 AND kind = 'desktop' AND revoked_at IS NULL",
                    params![desktop, acc],
                    |r| r.get(0),
                )
                .optional()?;
            if ok.is_none() {
                return Err(ApiError::not_found("DEVICE_NOT_FOUND", "no such desktop in this account"));
            }
            // A desktop has one live offer at a time.
            c.execute("UPDATE offers SET destroyed_at = ?2 WHERE desktop_id = ?1 AND destroyed_at IS NULL AND consumed_at IS NULL", params![desktop, now])?;
            let pair_id = new_id();
            let code = want_code.then(gen_short_code);
            let ch = code.as_deref().and_then(short_code_hash);
            c.execute(
                "INSERT INTO offers (pair_id, account_id, desktop_id, psk_hash, short_code_hash, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![pair_id, acc, desktop, psk_hash, ch, now, now + OFFER_TTL_SECS],
            )?;
            Ok((pair_id, code))
        })
        .await?;
    let mut out = json!({ "pair_id": pair_id, "expires_at": now + OFFER_TTL_SECS, "ttl_secs": OFFER_TTL_SECS });
    if let Some(code) = code {
        out["short_code"] = json!(code);
    }
    Ok(Json(out))
}

const VALID: &str = "consumed_at IS NULL AND destroyed_at IS NULL AND expires_at > ?1 AND failed_opens < 5";

async fn lookup(State(st): State<Arc<AppState>>, auth: Authed, ApiJson(req): ApiJson<LookupReq>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    let now = st.clock.now();
    let by_code = match (&req.pair_id, &req.short_code) {
        (Some(_), None) => false,
        (None, Some(_)) => true,
        _ => return Err(ApiError::bad_request("give exactly one of pair_id or short_code")),
    };
    // Guessing short codes: a per-account cap on top of the per-offer cap below.
    let key = format!("offers:lookup:{}", auth.account_id);
    st.limiter
        .try_acquire(&[Rule { key: &key, limit: 30, window_secs: 3600 }], now)
        .map_err(|d| ApiError::rate_limited("account", d.retry_after))?;
    let acc = auth.account_id.clone();
    let (pair, code) = (req.pair_id.clone().unwrap_or_default(), req.short_code.clone().unwrap_or_default());
    let code_hash = if by_code {
        Some(short_code_hash(&code).ok_or_else(|| ApiError::bad_request("short_code is not a valid code"))?)
    } else {
        None
    };
    let out = st
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let invalid = || ApiError::not_found("OFFER_INVALID", "the pairing offer is invalid or expired");
            let row: Option<(String, String, i64)> = if by_code {
                tx.query_row(
                    &format!("SELECT pair_id, account_id, lookups FROM offers WHERE short_code_hash = ?2 AND {VALID}"),
                    params![now, code_hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
            } else {
                tx.query_row(
                    &format!("SELECT pair_id, account_id, lookups FROM offers WHERE pair_id = ?2 AND {VALID}"),
                    params![now, pair],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
            };
            let Some((pair_id, owner, lookups)) = row else { return Err(invalid()) };
            if by_code {
                if lookups >= MAX_SHORT_CODE_LOOKUPS {
                    return Err(ApiError::rate_limited("offer", 60));
                }
                tx.execute("UPDATE offers SET lookups = lookups + 1 WHERE pair_id = ?1", [&pair_id])?;
            }
            // Cross-account lookups look exactly like an unknown offer.
            if owner != acc {
                tx.commit()?;
                return Err(invalid());
            }
            let v = tx.query_row(
                "SELECT o.pair_id, o.expires_at, d.id, d.name, d.ed25519_pub, d.x25519_pub FROM offers o JOIN devices d ON d.id = o.desktop_id WHERE o.pair_id = ?1",
                [&pair_id],
                |r| {
                    Ok(json!({
                        "pair_id": r.get::<_, String>(0)?,
                        "expires_at": r.get::<_, i64>(1)?,
                        "desktop_device_id": r.get::<_, String>(2)?,
                        "desktop_name": r.get::<_, String>(3)?,
                        "desktop_ed25519_pub": b64(&r.get::<_, Vec<u8>>(4)?),
                        "desktop_x25519_pub": b64(&r.get::<_, Vec<u8>>(5)?),
                    }))
                },
            )?;
            tx.commit()?;
            Ok(v)
        })
        .await?;
    Ok(Json(out))
}

async fn cancel(State(st): State<Arc<AppState>>, auth: Authed, Path(pair_id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require_terms(&st.cfg.terms_version)?;
    let now = st.clock.now();
    let acc = auth.account_id.clone();
    let n = st
        .db
        .call(move |c| Ok(c.execute("UPDATE offers SET destroyed_at = ?3 WHERE pair_id = ?1 AND account_id = ?2 AND destroyed_at IS NULL", params![pair_id, acc, now])?))
        .await?;
    if n == 0 {
        return Err(ApiError::not_found("OFFER_INVALID", "the pairing offer is invalid or expired"));
    }
    Ok(Json(json!({ "ok": true })))
}

// ---- used by the WebSocket router -------------------------------------------------------------

/// Why an OPEN on a pairing offer cannot proceed.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenCheck {
    /// Offer is valid and belongs to this account; carries the desktop device id.
    Ok(String),
    /// Unknown, expired, consumed or destroyed.
    Invalid,
    /// Valid offer of another account (counts as a failed attempt).
    WrongAccount,
}

pub fn check_open(conn: &Connection, account_id: &str, pair_id: &str, now: i64) -> rusqlite::Result<OpenCheck> {
    let row: Option<(String, String)> = conn
        .query_row(&format!("SELECT account_id, desktop_id FROM offers WHERE pair_id = ?2 AND {VALID}"), params![now, pair_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(match row {
        None => OpenCheck::Invalid,
        Some((owner, desktop)) if owner == account_id => OpenCheck::Ok(desktop),
        Some(_) => OpenCheck::WrongAccount,
    })
}

/// Count a failed OPEN; the fifth one destroys the offer.
pub fn record_failed_open(conn: &Connection, pair_id: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE offers SET failed_opens = failed_opens + 1 WHERE pair_id = ?1 AND consumed_at IS NULL AND destroyed_at IS NULL", [pair_id])?;
    conn.execute("UPDATE offers SET destroyed_at = ?2 WHERE pair_id = ?1 AND failed_opens >= ?3 AND destroyed_at IS NULL", params![pair_id, now, MAX_FAILED_OPENS])?;
    Ok(())
}

/// Single use: the offer is spent when the desktop ACCEPTs.
pub fn consume(conn: &Connection, pair_id: &str, now: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("UPDATE offers SET consumed_at = ?2 WHERE pair_id = ?1 AND consumed_at IS NULL AND destroyed_at IS NULL", params![pair_id, now])? > 0)
}
