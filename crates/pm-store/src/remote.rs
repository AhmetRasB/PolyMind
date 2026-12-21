//! Tables of remote access (`remote_*`, migration v2): paired phones, the audit log and small settings.
//! Plain rows only; `pm-remote` owns the meaning. No secrets are ever stored here (keys live in the OS keychain).

use pm_types::PmResult;
use rusqlite::{params, OptionalExtension};

use crate::{db, SqliteStore};

/// A paired phone (public keys only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDeviceRow {
    pub id: String,
    pub name: String,
    /// Unpadded base64url, 32 bytes.
    pub ed25519_pub: String,
    /// Unpadded base64url, 32 bytes.
    pub x25519_pub: String,
    pub scope: String,
    pub approve_dangerous: bool,
    pub created_ms: i64,
    pub last_seen_ms: Option<i64>,
    pub revoked_ms: Option<i64>,
}

/// One row of the remote activity log. No message text, no arguments, no secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAuditRow {
    /// Ignored on insert (assigned by the database).
    pub id: i64,
    pub ts_ms: i64,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub event: String,
    pub method: Option<String>,
    pub approval_id: Option<String>,
}

const DEVICE_COLS: &str = "id, name, ed25519_pub, x25519_pub, scope, approve_dangerous, created_ms, last_seen_ms, revoked_ms";

impl SqliteStore {
    pub async fn remote_devices_list(&self) -> PmResult<Vec<RemoteDeviceRow>> {
        self.run(|c| {
            let mut st = c.prepare(&format!("SELECT {DEVICE_COLS} FROM remote_devices ORDER BY created_ms, id")).map_err(db)?;
            let rows = st
                .query_map([], |r| {
                    Ok(RemoteDeviceRow {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        ed25519_pub: r.get(2)?,
                        x25519_pub: r.get(3)?,
                        scope: r.get(4)?,
                        approve_dangerous: r.get::<_, i64>(5)? != 0,
                        created_ms: r.get(6)?,
                        last_seen_ms: r.get(7)?,
                        revoked_ms: r.get(8)?,
                    })
                })
                .map_err(db)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(db)
        })
        .await
    }

    pub async fn remote_device_upsert(&self, d: &RemoteDeviceRow) -> PmResult<()> {
        let d = d.clone();
        self.run(move |c| {
            // A device re-paired with the same phone key replaces the old row.
            let tx = c.transaction().map_err(db)?;
            tx.execute("DELETE FROM remote_devices WHERE x25519_pub = ?1 AND id <> ?2", params![d.x25519_pub, d.id]).map_err(db)?;
            tx.execute(
                &format!(
                    "INSERT INTO remote_devices({DEVICE_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
                     ON CONFLICT(id) DO UPDATE SET name=excluded.name, ed25519_pub=excluded.ed25519_pub, x25519_pub=excluded.x25519_pub,
                       scope=excluded.scope, approve_dangerous=excluded.approve_dangerous, created_ms=excluded.created_ms,
                       last_seen_ms=excluded.last_seen_ms, revoked_ms=excluded.revoked_ms"
                ),
                params![d.id, d.name, d.ed25519_pub, d.x25519_pub, d.scope, d.approve_dangerous as i64, d.created_ms, d.last_seen_ms, d.revoked_ms],
            )
            .map_err(db)?;
            tx.commit().map_err(db)?;
            Ok(())
        })
        .await
    }

    pub async fn remote_devices_clear(&self) -> PmResult<()> {
        self.run(|c| {
            c.execute("DELETE FROM remote_devices", []).map_err(db)?;
            Ok(())
        })
        .await
    }

    /// Returns the new row id.
    pub async fn remote_audit_insert(&self, a: &RemoteAuditRow) -> PmResult<i64> {
        let a = a.clone();
        self.run(move |c| {
            c.execute(
                "INSERT INTO remote_audit(ts_ms, device_id, device_name, event, method, approval_id) VALUES (?1,?2,?3,?4,?5,?6)",
                params![a.ts_ms, a.device_id, a.device_name, a.event, a.method, a.approval_id],
            )
            .map_err(db)?;
            Ok(c.last_insert_rowid())
        })
        .await
    }

    /// Newest first; `before` = an id (exclusive) for paging.
    pub async fn remote_audit_list(&self, limit: usize, before: Option<i64>) -> PmResult<Vec<RemoteAuditRow>> {
        self.run(move |c| {
            let mut st = c
                .prepare(
                    "SELECT id, ts_ms, device_id, device_name, event, method, approval_id FROM remote_audit
                     WHERE (?1 IS NULL OR id < ?1) ORDER BY id DESC LIMIT ?2",
                )
                .map_err(db)?;
            let rows = st
                .query_map(params![before, limit as i64], |r| {
                    Ok(RemoteAuditRow { id: r.get(0)?, ts_ms: r.get(1)?, device_id: r.get(2)?, device_name: r.get(3)?, event: r.get(4)?, method: r.get(5)?, approval_id: r.get(6)? })
                })
                .map_err(db)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(db)
        })
        .await
    }

    /// Deletes rows older than `before_ms`; returns how many.
    pub async fn remote_audit_prune(&self, before_ms: i64) -> PmResult<usize> {
        self.run(move |c| Ok(c.execute("DELETE FROM remote_audit WHERE ts_ms < ?1", params![before_ms]).map_err(db)?)).await
    }

    pub async fn remote_audit_clear(&self) -> PmResult<()> {
        self.run(|c| {
            c.execute("DELETE FROM remote_audit", []).map_err(db)?;
            Ok(())
        })
        .await
    }

    pub async fn remote_setting_get(&self, key: &str) -> PmResult<Option<String>> {
        let key = key.to_string();
        self.run(move |c| c.query_row("SELECT value FROM remote_settings WHERE key=?1", params![key], |r| r.get(0)).optional().map_err(db)).await
    }

    pub async fn remote_setting_set(&self, key: &str, value: &str) -> PmResult<()> {
        let (key, value) = (key.to_string(), value.to_string());
        self.run(move |c| {
            c.execute("INSERT INTO remote_settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key, value]).map_err(db)?;
            Ok(())
        })
        .await
    }

    pub async fn remote_setting_delete(&self, key: &str) -> PmResult<()> {
        let key = key.to_string();
        self.run(move |c| {
            c.execute("DELETE FROM remote_settings WHERE key=?1", params![key]).map_err(db)?;
            Ok(())
        })
        .await
    }

    /// Every setting (key, value), for loading the cache at startup.
    pub async fn remote_settings_all(&self) -> PmResult<Vec<(String, String)>> {
        self.run(|c| {
            let mut st = c.prepare("SELECT key, value FROM remote_settings").map_err(db)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(db)
        })
        .await
    }
}
