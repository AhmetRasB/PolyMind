//! Retention: security events 90 days, IPs 7 days and then truncated, expired sign-in requests,
//! offers and tokens purged, phones that enrolled but never paired removed. `run_once` takes `now` so tests can age data.

use std::sync::Arc;

use rusqlite::{params, Connection};

use crate::app::AppState;
use crate::util::truncate_ip;

pub const EVENT_RETENTION_SECS: i64 = 90 * 24 * 3600;
pub const IP_RETENTION_SECS: i64 = 7 * 24 * 3600;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct JanitorReport {
    pub events_deleted: usize,
    pub ips_truncated: usize,
    pub requests_deleted: usize,
    pub offers_deleted: usize,
    pub tokens_deleted: usize,
    pub devices_deleted: usize,
    /// Phones that enrolled but were never approved by a desktop (`paired_at` still empty after the TTL).
    pub unpaired_deleted: usize,
    /// Ids of those phones: [`run`] closes any socket they still hold.
    pub unpaired_ids: Vec<String>,
}

pub fn run_once(conn: &mut Connection, now: i64) -> rusqlite::Result<JanitorReport> {
    run_once_with(conn, now, crate::devices::UNPAIRED_PHONE_TTL_SECS)
}

pub fn run_once_with(conn: &mut Connection, now: i64, unpaired_ttl_secs: i64) -> rusqlite::Result<JanitorReport> {
    let tx = conn.transaction()?;
    let events_deleted = tx.execute("DELETE FROM security_events WHERE created_at <= ?1", [now - EVENT_RETENTION_SECS])?;
    let mut rep = JanitorReport { events_deleted, ..Default::default() };

    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT id, ip FROM security_events WHERE ip IS NOT NULL AND ip_truncated = 0 AND created_at <= ?1")?;
        let v = stmt.query_map([now - IP_RETENTION_SECS], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        v
    };
    for (id, ip) in rows {
        tx.execute("UPDATE security_events SET ip = ?2, ip_truncated = 1 WHERE id = ?1", params![id, truncate_ip(&ip)])?;
        rep.ips_truncated += 1;
    }

    rep.requests_deleted = tx.execute("DELETE FROM auth_requests WHERE expires_at <= ?1", [now - 3600])?;
    rep.offers_deleted = tx.execute("DELETE FROM offers WHERE expires_at <= ?1", [now - 3600])?;
    rep.tokens_deleted = tx.execute("DELETE FROM access_tokens WHERE expires_at <= ?1", [now])?
        + tx.execute("DELETE FROM refresh_tokens WHERE expires_at <= ?1", [now])?;
    tx.execute("DELETE FROM session_families WHERE revoked_at IS NOT NULL AND revoked_at <= ?1", [now - EVENT_RETENTION_SECS])?;
    tx.execute("DELETE FROM email_blocklist WHERE blocked_until <= ?1", [now])?;
    rep.devices_deleted = tx.execute("DELETE FROM devices WHERE revoked_at IS NOT NULL AND revoked_at <= ?1", [now - EVENT_RETENTION_SECS])?;
    rep.unpaired_ids = crate::devices::purge_unpaired_ids(&tx, None, now - unpaired_ttl_secs)?;
    rep.unpaired_deleted = rep.unpaired_ids.len();
    tx.commit()?;
    Ok(rep)
}

/// One janitor pass on the live state: rate-limiter cleanup, [`run_once_with`], then the sockets of the removed
/// never-paired phones are closed (a deleted device must not keep routing through a socket it opened earlier).
pub async fn run(state: &Arc<AppState>, now: i64) -> Result<JanitorReport, crate::error::ApiError> {
    state.limiter.gc(now);
    let ttl = state.cfg.unpaired_phone_ttl_secs as i64;
    let rep = state.db.call(move |c| Ok(run_once_with(c, now, ttl)?)).await?;
    for id in &rep.unpaired_ids {
        state.hub.kick_device(id);
    }
    Ok(rep)
}

/// Background loop; stops when the shutdown token is cancelled.
pub fn spawn(state: Arc<AppState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(state.cfg.janitor_interval);
        loop {
            tokio::select! {
                _ = state.shutdown.cancelled() => break,
                _ = tick.tick() => {
                    match run(&state, state.clock.now()).await {
                        Ok(r) => tracing::info!(events = r.events_deleted, ips = r.ips_truncated, requests = r.requests_deleted, unpaired = r.unpaired_deleted, "janitor run"),
                        Err(_) => tracing::warn!("janitor run failed"),
                    }
                }
            }
        }
    })
}
