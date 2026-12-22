//! Account info, export and deletion, security events.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::params;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::error::{ApiError, ApiResult};
use crate::session::{record_event, Authed};
use crate::util::{b64, ClientIp};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/account", get(info).delete(delete))
        .route("/v1/account/export", get(export))
        .route("/v1/account/events", get(events))
}

async fn info(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let acc = auth.account_id.clone();
    let v = st
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT id, email, github_id, created_at, terms_version, terms_accepted_at FROM accounts WHERE id = ?1",
                [&acc],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "email": r.get::<_, Option<String>>(1)?,
                        "github_linked": r.get::<_, Option<i64>>(2)?.is_some(),
                        "created_at": r.get::<_, i64>(3)?,
                        "terms_version": r.get::<_, Option<String>>(4)?,
                        "terms_accepted_at": r.get::<_, Option<i64>>(5)?,
                    }))
                },
            )?)
        })
        .await?;
    let mut v = v;
    v["current_terms_version"] = json!(st.cfg.terms_version);
    v["terms_required"] = json!(!auth.terms_ok);
    Ok(Json(v))
}

/// Deletes the account, devices, push tokens, sessions, terms history and security events at once,
/// then closes every live socket of the account.
async fn delete(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let acc = auth.account_id.clone();
    let n = st.db.call(move |c| Ok(c.execute("DELETE FROM accounts WHERE id = ?1", [&acc])?)).await?;
    if n == 0 {
        return Err(ApiError::not_found("NOT_FOUND", "no such account"));
    }
    st.hub.kick_account(&auth.account_id);
    tracing::info!(event = "account_deleted", "account deleted");
    Ok(Json(json!({ "deleted": true })))
}

async fn export(State(st): State<Arc<AppState>>, ClientIp(ip): ClientIp, auth: Authed) -> ApiResult<Json<Value>> {
    let acc = auth.account_id.clone();
    let now = st.clock.now();
    let ip_s = ip.to_string();
    let out = st
        .db
        .call(move |c| {
            let account = c.query_row(
                "SELECT id, email, github_id, created_at, terms_version, terms_accepted_at FROM accounts WHERE id = ?1",
                [&acc],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "email": r.get::<_, Option<String>>(1)?,
                        "github_id": r.get::<_, Option<i64>>(2)?,
                        "created_at": r.get::<_, i64>(3)?,
                        "terms_version": r.get::<_, Option<String>>(4)?,
                        "terms_accepted_at": r.get::<_, Option<i64>>(5)?,
                    }))
                },
            )?;
            let mut stmt = c.prepare("SELECT version, accepted_at FROM terms_acceptances WHERE account_id = ?1 ORDER BY id")?;
            let terms: Vec<Value> = stmt
                .query_map([&acc], |r| Ok(json!({ "version": r.get::<_, String>(0)?, "accepted_at": r.get::<_, i64>(1)? })))?
                .collect::<Result<_, _>>()?;
            let mut stmt = c.prepare("SELECT id, name, kind, ed25519_pub, x25519_pub, created_at, last_seen, revoked_at, paired_at FROM devices WHERE account_id = ?1 ORDER BY created_at")?;
            let devices: Vec<Value> = stmt
                .query_map([&acc], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
                        "ed25519_pub": b64(&r.get::<_, Vec<u8>>(3)?), "x25519_pub": b64(&r.get::<_, Vec<u8>>(4)?),
                        "created_at": r.get::<_, i64>(5)?, "last_seen": r.get::<_, Option<i64>>(6)?, "revoked_at": r.get::<_, Option<i64>>(7)?,
                        "paired_at": r.get::<_, Option<i64>>(8)?,
                    }))
                })?
                .collect::<Result<_, _>>()?;
            let mut stmt = c.prepare("SELECT kind, detail, ip, created_at FROM security_events WHERE account_id = ?1 ORDER BY id")?;
            let events: Vec<Value> = stmt
                .query_map([&acc], |r| {
                    Ok(json!({ "kind": r.get::<_, String>(0)?, "detail": r.get::<_, Option<String>>(1)?, "ip": r.get::<_, Option<String>>(2)?, "at": r.get::<_, i64>(3)? }))
                })?
                .collect::<Result<_, _>>()?;
            record_event(c, &acc, "data_exported", None, Some(&ip_s), now)?;
            Ok(json!({ "format": "polymind-relay-export-v1", "exported_at": now, "account": account, "terms_history": terms, "devices": devices, "security_events": events }))
        })
        .await?;
    Ok(Json(out))
}

async fn events(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let acc = auth.account_id.clone();
    let list: Vec<Value> = st
        .db
        .call(move |c| {
            let mut stmt = c.prepare("SELECT kind, detail, ip, created_at FROM security_events WHERE account_id = ?1 ORDER BY id DESC LIMIT 200")?;
            let rows = stmt
                .query_map(params![acc], |r| {
                    Ok(json!({ "kind": r.get::<_, String>(0)?, "detail": r.get::<_, Option<String>>(1)?, "ip": r.get::<_, Option<String>>(2)?, "at": r.get::<_, i64>(3)? }))
                })?
                .collect::<Result<_, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(json!({ "events": list })))
}
