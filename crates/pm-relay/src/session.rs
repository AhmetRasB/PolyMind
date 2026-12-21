//! Account sessions: opaque access (15 min) and refresh (30 days, rotating) tokens, stored hashed.
//! Also the security-event writer and the bearer-token extractor.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::HeaderMap;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::app::AppState;
use crate::error::{ApiError, ApiResult};
use crate::util::{hash_token, new_id, new_token};

pub const ACCESS_TTL_SECS: i64 = 15 * 60;
pub const REFRESH_TTL_SECS: i64 = 30 * 24 * 3600;

#[derive(Debug, Serialize)]
pub struct SessionOut {
    pub account_id: String,
    pub token_type: &'static str,
    pub access_token: String,
    pub access_expires_in: i64,
    pub refresh_token: String,
    pub refresh_expires_in: i64,
    /// True until the account has accepted the current terms (`POST /v1/auth/terms`).
    pub terms_required: bool,
    pub terms_version: String,
}

pub fn record_event(conn: &Connection, account_id: &str, kind: &str, detail: Option<&str>, ip: Option<&str>, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO security_events (account_id, kind, detail, ip, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![account_id, kind, detail, ip, now],
    )?;
    Ok(())
}

pub fn terms_ok(conn: &Connection, account_id: &str, current: &str) -> rusqlite::Result<bool> {
    let v: Option<Option<String>> =
        conn.query_row("SELECT terms_version FROM accounts WHERE id = ?1", [account_id], |r| r.get(0)).optional()?;
    Ok(v.flatten().as_deref() == Some(current))
}

/// Mint a new access/refresh pair. `family` is `None` for a fresh sign-in.
pub fn issue(conn: &Connection, account_id: &str, family: Option<&str>, now: i64, current_terms: &str) -> rusqlite::Result<SessionOut> {
    let family_id = match family {
        Some(f) => f.to_string(),
        None => {
            let id = new_id();
            conn.execute("INSERT INTO session_families (id, account_id, created_at) VALUES (?1, ?2, ?3)", params![id, account_id, now])?;
            id
        }
    };
    let access = new_token("pma_");
    let refresh = new_token("pmr_");
    conn.execute(
        "INSERT INTO access_tokens (hash, family_id, account_id, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![hash_token(&access), family_id, account_id, now + ACCESS_TTL_SECS],
    )?;
    conn.execute(
        "INSERT INTO refresh_tokens (hash, family_id, account_id, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![hash_token(&refresh), family_id, account_id, now + REFRESH_TTL_SECS],
    )?;
    Ok(SessionOut {
        account_id: account_id.to_string(),
        token_type: "Bearer",
        access_token: access,
        access_expires_in: ACCESS_TTL_SECS,
        refresh_token: refresh,
        refresh_expires_in: REFRESH_TTL_SECS,
        terms_required: !terms_ok(conn, account_id, current_terms)?,
        terms_version: current_terms.to_string(),
    })
}

pub fn revoke_family(conn: &Connection, family_id: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE session_families SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL", params![family_id, now])?;
    conn.execute("DELETE FROM access_tokens WHERE family_id = ?1", [family_id])?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Authed {
    pub account_id: String,
    pub family_id: String,
    pub terms_ok: bool,
}

impl Authed {
    /// Device, offer and WebSocket use is refused until the current terms are accepted.
    pub fn require_terms(&self, current: &str) -> ApiResult<()> {
        if self.terms_ok {
            Ok(())
        } else {
            Err(ApiError::terms_required(current))
        }
    }
}

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty() {
        Some(token.trim())
    } else {
        None
    }
}

pub async fn authenticate(state: &AppState, headers: &HeaderMap) -> ApiResult<Authed> {
    let token = bearer(headers).ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
    let hash = hash_token(token);
    let now = state.clock.now();
    let current = state.cfg.terms_version.clone();
    state
        .db
        .call(move |conn| {
            let row = conn
                .query_row(
                    "SELECT t.family_id, t.account_id, t.expires_at, f.revoked_at, a.suspended, a.terms_version \
                     FROM access_tokens t JOIN session_families f ON f.id = t.family_id JOIN accounts a ON a.id = t.account_id \
                     WHERE t.hash = ?1",
                    [&hash],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, Option<i64>>(3)?,
                            r.get::<_, i64>(4)?,
                            r.get::<_, Option<String>>(5)?,
                        ))
                    },
                )
                .optional()?;
            let Some((family_id, account_id, exp, revoked, suspended, terms)) = row else {
                return Err(ApiError::unauthorized("invalid token"));
            };
            if revoked.is_some() {
                return Err(ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "SESSION_REVOKED", "session was revoked"));
            }
            if exp <= now {
                return Err(ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "TOKEN_EXPIRED", "access token expired, refresh it"));
            }
            if suspended != 0 {
                return Err(ApiError::forbidden("ACCOUNT_SUSPENDED", "account is suspended"));
            }
            Ok(Authed { account_id, family_id, terms_ok: terms.as_deref() == Some(current.as_str()) })
        })
        .await
}

impl FromRequestParts<Arc<AppState>> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> Result<Self, Self::Rejection> {
        authenticate(state, &parts.headers).await
    }
}
