//! Retention: security events 90 days, IPs 7 days and then truncated, expired sign-in requests,
//! offers and tokens purged. `run_once` takes `now` so tests can age data.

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
}

pub fn run_once(conn: &mut Connection, now: i64) -> rusqlite::Result<JanitorReport> {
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
    tx.commit()?;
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
                    let now = state.clock.now();
                    state.limiter.gc(now);
                    match state.db.call(move |c| Ok(run_once(c, now)?)).await {
                        Ok(r) => tracing::info!(events = r.events_deleted, ips = r.ips_truncated, requests = r.requests_deleted, "janitor run"),
                        Err(_) => tracing::warn!("janitor run failed"),
                    }
                }
            }
        }
    })
}
