//! SQLite implementation of `pm_types::Store`.

mod remote;
mod seed;

pub use remote::{RemoteAuditRow, RemoteDeviceRow};

use std::path::Path;
use std::sync::{Arc, Mutex};

use pm_types::*;
use rusqlite::{params, Connection, OptionalExtension};

type Conn = Arc<Mutex<Connection>>;

pub struct SqliteStore {
    conn: Conn,
}

fn db<E: std::fmt::Display>(e: E) -> PmError {
    PmError::Other(format!("database: {e}"))
}

/// Key prefix of the per-message facts the engine keeps in the kv table (`msgmeta/<session>/<message>/<field>`,
/// see `pm_engine::msgmeta`). Deleting a session deletes them too.
pub const MESSAGE_META_PREFIX: &str = "msgmeta/";
/// Settings key prefix of a chat's review marks in the Code view (`ide/reviewed/<session id>`, written by pm-ui-server);
/// removed with the chat.
pub const REVIEW_MARKS_PREFIX: &str = "ide/reviewed/";

const MIGRATIONS: &[&str] = &[
    // v1
    r#"
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        path TEXT NOT NULL,
        name TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        last_opened_at INTEGER,
        json TEXT NOT NULL
    );
    CREATE TABLE sessions (
        id TEXT PRIMARY KEY,
        project_id TEXT,
        parent_id TEXT,
        updated_at INTEGER NOT NULL,
        archived INTEGER NOT NULL DEFAULT 0,
        json TEXT NOT NULL
    );
    CREATE INDEX idx_sessions_project ON sessions(project_id);
    CREATE INDEX idx_sessions_parent ON sessions(parent_id);
    CREATE INDEX idx_sessions_updated ON sessions(updated_at);
    CREATE TABLE messages (
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        id TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (session_id, id)
    );
    CREATE UNIQUE INDEX idx_messages_seq ON messages(session_id, seq);
    CREATE VIRTUAL TABLE messages_fts USING fts5(
        text,
        session_id UNINDEXED,
        message_id UNINDEXED,
        tokenize = 'unicode61 remove_diacritics 2'
    );
    CREATE TABLE agents (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    );
    CREATE TABLE checkpoints (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        created_at INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    CREATE INDEX idx_checkpoints_session ON checkpoints(session_id, created_at);
    CREATE TABLE usage (
        id TEXT PRIMARY KEY,
        session_id TEXT,
        provider TEXT NOT NULL,
        model TEXT NOT NULL,
        source TEXT NOT NULL,
        input_tokens INTEGER NOT NULL,
        output_tokens INTEGER NOT NULL,
        cost_usd REAL NOT NULL,
        ok INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    CREATE INDEX idx_usage_created ON usage(created_at);
    CREATE INDEX idx_usage_provider ON usage(provider);
    CREATE INDEX idx_usage_model ON usage(model);
    CREATE INDEX idx_usage_source ON usage(source);
    CREATE TABLE kv (
        key TEXT PRIMARY KEY,
        json TEXT NOT NULL
    );
    "#,
    // v2: remote access (pm-remote). Public keys and settings only; secrets live in the OS keychain.
    r#"
    CREATE TABLE remote_devices (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        ed25519_pub TEXT NOT NULL,
        x25519_pub TEXT NOT NULL,
        scope TEXT NOT NULL,
        approve_dangerous INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL,
        last_seen_ms INTEGER,
        revoked_ms INTEGER
    );
    CREATE UNIQUE INDEX idx_remote_devices_x25519 ON remote_devices(x25519_pub);
    CREATE TABLE remote_audit (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ts_ms INTEGER NOT NULL,
        device_id TEXT,
        device_name TEXT,
        event TEXT NOT NULL,
        method TEXT,
        approval_id TEXT
    );
    CREATE INDEX idx_remote_audit_ts ON remote_audit(ts_ms);
    CREATE TABLE remote_settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
    // v3: standing grants ("always allow" decisions per session), so they survive a restart. Deleted with the session.
    r#"
    CREATE TABLE session_grants (
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        grant_key TEXT NOT NULL,
        tool TEXT NOT NULL,
        approval_id TEXT,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (session_id, grant_key)
    );
    "#,
    // v4: no schema change. Error texts stored before providers' account ids were removed get the same redactor
    // (`pm_types::scrub_account_ids`); the rows are rewritten in Rust by `scrub_stored_errors`, inside this migration.
    "-- v4: scrub account ids from stored error texts",
];

/// The migration whose step also runs `scrub_stored_errors`.
const SCRUB_MIGRATION: i64 = 4;

/// kv prefix of the router's stored keys (each key keeps its `last_error`). Matches `pm_router::KEYS_PREFIX`.
pub const ROUTER_KEYS_PREFIX: &str = "router/keys/";

/// Runs every string under a field named `error`, `last_error` or `lastError` (at any depth) through the redactor.
/// Returns whether anything changed.
fn scrub_error_fields(v: &mut serde_json::Value) -> bool {
    let mut changed = false;
    match v {
        serde_json::Value::Object(map) => {
            for (k, field) in map.iter_mut() {
                if matches!(k.as_str(), "error" | "last_error" | "lastError") {
                    if let serde_json::Value::String(text) = field {
                        let clean = pm_types::scrub_account_ids(text);
                        if clean != *text {
                            *text = clean;
                            changed = true;
                        }
                        continue;
                    }
                }
                changed |= scrub_error_fields(field);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                changed |= scrub_error_fields(item);
            }
        }
        _ => {}
    }
    changed
}

/// Rewrites stored usage rows and the router's stored key rows whose error text still holds account, organisation or
/// project ids or e-mail addresses. Rows that cannot be read are left as they are.
fn scrub_stored_errors(c: &Connection) -> PmResult<usize> {
    let mut fixed = 0usize;
    let rows: Vec<(String, String)> = {
        let mut st = c.prepare("SELECT id, json FROM usage WHERE json LIKE '%\"error\":\"%'").map_err(db)?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(db)?;
        it.filter_map(Result::ok).collect()
    };
    for (id, text) in rows {
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        if scrub_error_fields(&mut v) {
            c.execute("UPDATE usage SET json=?1 WHERE id=?2", params![v.to_string(), id]).map_err(db)?;
            fixed += 1;
        }
    }
    let rows: Vec<(String, String)> = {
        let mut st = c.prepare("SELECT key, json FROM kv WHERE substr(key, 1, length(?1)) = ?1").map_err(db)?;
        let it = st.query_map(params![ROUTER_KEYS_PREFIX], |r| Ok((r.get(0)?, r.get(1)?))).map_err(db)?;
        it.filter_map(Result::ok).collect()
    };
    for (key, text) in rows {
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        if scrub_error_fields(&mut v) {
            c.execute("UPDATE kv SET json=?1 WHERE key=?2", params![v.to_string(), key]).map_err(db)?;
            fixed += 1;
        }
    }
    Ok(fixed)
}

/// Start a write transaction that takes the write lock up front (BEGIN IMMEDIATE). The desktop app and the CLI
/// share one database file: a deferred transaction that reads first and then writes fails at once with
/// "database is locked" when the other process wrote in between, while IMMEDIATE waits (busy_timeout) instead.
fn write_tx(c: &mut Connection) -> PmResult<rusqlite::Transaction<'_>> {
    c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db)
}

fn schema_version(conn: &Connection) -> PmResult<i64> {
    conn.query_row("SELECT COALESCE(MAX(version), 0) FROM schema_migrations", [], |r| r.get(0)).map_err(db)
}

fn migrate(conn: &mut Connection) -> PmResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);",
    )
    .map_err(db)?;
    let known = MIGRATIONS.len() as i64;
    let current = schema_version(conn)?;
    if current > known {
        // Written by a newer build. Older tables are kept by later migrations, so keep working, but say so.
        eprintln!("pm-store: database schema v{current} is newer than this build knows (v{known}); some data may not show");
    }
    if current >= known {
        // Up to date: no write lock needed, so start-up does not wait behind another process's long write.
        return Ok(());
    }
    for (i, sql) in MIGRATIONS.iter().enumerate() {
        let v = i as i64 + 1;
        // IMMEDIATE takes the write lock before the version is read, so two processes opening the same
        // database at once (desktop app and CLI) cannot both apply one migration ("table already exists").
        let tx = write_tx(conn)?;
        if v <= schema_version(&tx)? {
            continue;
        }
        tx.execute_batch(sql).map_err(db)?;
        if v == SCRUB_MIGRATION {
            scrub_stored_errors(&tx)?;
        }
        tx.execute("INSERT INTO schema_migrations(version, applied_at) VALUES (?1, ?2)", params![v, now_ms()])
            .map_err(db)?;
        tx.commit().map_err(db)?;
    }
    Ok(())
}

impl SqliteStore {
    pub fn open(path: &Path) -> PmResult<Arc<Self>> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        // Several processes (or windows) can open a new file at the same moment. Switching the journal to WAL and the
        // first migration do not always wait for the busy timeout, so a "locked" answer is tried again for a while.
        let mut tries = 0;
        loop {
            let conn = Connection::open(path).map_err(db)?;
            match Self::init(conn, true) {
                Err(e) if tries < 40 && { let m = e.to_string(); m.contains("locked") || m.contains("busy") } => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                r => return r,
            }
        }
    }

    pub fn open_in_memory() -> PmResult<Arc<Self>> {
        let conn = Connection::open_in_memory().map_err(db)?;
        Self::init(conn, false)
    }

    fn init(mut conn: Connection, wal: bool) -> PmResult<Arc<Self>> {
        conn.busy_timeout(std::time::Duration::from_millis(5000)).map_err(db)?;
        if wal {
            conn.pragma_update(None, "journal_mode", "WAL").map_err(db)?;
            conn.pragma_update(None, "synchronous", "NORMAL").map_err(db)?;
        }
        conn.pragma_update(None, "foreign_keys", "ON").map_err(db)?;
        migrate(&mut conn)?;
        seed::seed_agents(&mut conn)?;
        Ok(Arc::new(Self { conn: Arc::new(Mutex::new(conn)) }))
    }

    /// Look a checkpoint up by id alone (the UI addresses checkpoints without a session id).
    pub async fn find_checkpoint(&self, id: &str) -> PmResult<Option<Checkpoint>> {
        let id = id.to_string();
        self.run(move |c| {
            let j: Option<String> =
                c.query_row("SELECT json FROM checkpoints WHERE id=?1", params![id], |r| r.get(0)).optional().map_err(db)?;
            j.map(|j| from_json(&j)).transpose()
        })
        .await
    }

    async fn run<T, F>(&self, f: F) -> PmResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> PmResult<T> + Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            // A panic in an earlier closure poisons the mutex; the connection itself is still usable (an open
            // transaction was rolled back when it was dropped), so recover instead of failing every call forever.
            let mut guard = conn.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut guard)
        })
        .await
        .map_err(|e| PmError::other(format!("database task failed: {e}")))?
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> PmResult<String> {
    Ok(serde_json::to_string(v)?)
}

fn from_json<T: serde::de::DeserializeOwned>(s: &str) -> PmResult<T> {
    Ok(serde_json::from_str(s)?)
}

fn message_text(m: &Message) -> String {
    let mut out = String::new();
    for p in &m.parts {
        let t = match p {
            ContentPart::Text { text } => text.as_str(),
            ContentPart::File { text, .. } => text.as_str(),
            ContentPart::ToolResult { content, .. } => content.as_str(),
            _ => continue,
        };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(t);
    }
    out
}

/// Turn free user text into a safe FTS5 query: every token quoted, last one prefix-matched.
fn fts_query(q: &str) -> Option<String> {
    let tokens: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let n = tokens.len();
    Some(
        tokens
            .iter()
            .enumerate()
            .map(|(i, t)| if i + 1 == n { format!("\"{t}\"*") } else { format!("\"{t}\"") })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn sessions_from_rows(rows: Vec<String>) -> PmResult<Vec<SessionMeta>> {
    Ok(decode_list(rows, "session"))
}

/// Decode a list of independent rows, skipping (and logging) a row that no longer parses, so one damaged or
/// outdated row cannot make the whole sidebar / agent list / project list fail to load.
fn decode_list<T: serde::de::DeserializeOwned>(rows: Vec<String>, what: &str) -> Vec<T> {
    rows.iter()
        .filter_map(|j| match from_json::<T>(j) {
            Ok(v) => Some(v),
            Err(e) => {
                eprintln!("pm-store: skipping unreadable {what} row: {e}");
                None
            }
        })
        .collect()
}

fn collect_strings(conn: &Connection, sql: &str, p: impl rusqlite::Params) -> PmResult<Vec<String>> {
    let mut stmt = conn.prepare(sql).map_err(db)?;
    let rows = stmt.query_map(p, |r| r.get::<_, String>(0)).map_err(db)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db)
}

#[async_trait::async_trait]
impl Store for SqliteStore {
    // ---- projects
    async fn list_projects(&self) -> PmResult<Vec<Project>> {
        self.run(|c| {
            let rows = collect_strings(
                c,
                "SELECT json FROM projects ORDER BY COALESCE(last_opened_at, created_at) DESC, name",
                [],
            )?;
            Ok(decode_list(rows, "project"))
        })
        .await
    }

    async fn upsert_project(&self, p: &Project) -> PmResult<()> {
        let p = p.clone();
        self.run(move |c| {
            c.execute(
                "INSERT INTO projects(id, path, name, created_at, last_opened_at, json) VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET path=excluded.path, name=excluded.name,
                   created_at=excluded.created_at, last_opened_at=excluded.last_opened_at, json=excluded.json",
                params![p.id, p.path.to_string_lossy(), p.name, p.created_at, p.last_opened_at, to_json(&p)?],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn delete_project(&self, id: &str) -> PmResult<()> {
        let id = id.to_string();
        self.run(move |c| {
            let tx = write_tx(c)?;
            // Keep chats, detach them from the removed project.
            tx.execute(
                "UPDATE sessions SET project_id = NULL, json = json_remove(json, '$.projectId') WHERE project_id = ?1",
                params![id],
            )
            .map_err(db)?;
            tx.execute("DELETE FROM projects WHERE id = ?1", params![id]).map_err(db)?;
            tx.commit().map_err(db)?;
            Ok(())
        })
        .await
    }

    // ---- sessions
    async fn list_sessions(&self, project_id: Option<&str>, include_archived: bool) -> PmResult<Vec<SessionMeta>> {
        let project_id = project_id.map(str::to_string);
        self.run(move |c| {
            let mut sql = String::from("SELECT json FROM sessions WHERE 1=1");
            let mut args: Vec<String> = Vec::new();
            if let Some(p) = project_id {
                sql.push_str(" AND project_id = ?");
                args.push(p);
            }
            if !include_archived {
                sql.push_str(" AND archived = 0");
            }
            sql.push_str(" ORDER BY updated_at DESC");
            let rows = collect_strings(c, &sql, rusqlite::params_from_iter(args.iter()))?;
            sessions_from_rows(rows)
        })
        .await
    }

    async fn get_session(&self, id: &str) -> PmResult<Option<SessionMeta>> {
        let id = id.to_string();
        self.run(move |c| {
            let j: Option<String> = c
                .query_row("SELECT json FROM sessions WHERE id = ?1", params![id], |r| r.get(0))
                .optional()
                .map_err(db)?;
            j.map(|j| from_json(&j)).transpose()
        })
        .await
    }

    async fn upsert_session(&self, s: &SessionMeta) -> PmResult<()> {
        let s = s.clone();
        self.run(move |c| {
            c.execute(
                "INSERT INTO sessions(id, project_id, parent_id, updated_at, archived, json) VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET project_id=excluded.project_id, parent_id=excluded.parent_id,
                   updated_at=excluded.updated_at, archived=excluded.archived, json=excluded.json",
                params![s.id, s.project_id, s.parent_id, s.updated_at, s.archived as i64, to_json(&s)?],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn delete_session(&self, id: &str) -> PmResult<()> {
        let id = id.to_string();
        self.run(move |c| {
            let tx = write_tx(c)?;
            let ids = collect_strings(
                &tx,
                "WITH RECURSIVE tree(id) AS (
                    SELECT id FROM sessions WHERE id = ?1
                    UNION
                    SELECT s.id FROM sessions s JOIN tree t ON s.parent_id = t.id
                 ) SELECT id FROM tree",
                params![id],
            )?;
            for sid in &ids {
                tx.execute("DELETE FROM messages_fts WHERE session_id = ?1", params![sid]).map_err(db)?;
                tx.execute("DELETE FROM messages WHERE session_id = ?1", params![sid]).map_err(db)?;
                tx.execute("DELETE FROM checkpoints WHERE session_id = ?1", params![sid]).map_err(db)?;
                tx.execute("DELETE FROM sessions WHERE id = ?1", params![sid]).map_err(db)?;
                // per-message facts (stopped answers, model fallbacks) of the session's messages
                let meta = format!("{MESSAGE_META_PREFIX}{sid}/");
                tx.execute("DELETE FROM kv WHERE substr(key, 1, length(?1)) = ?1", params![meta]).map_err(db)?;
                tx.execute("DELETE FROM kv WHERE key = ?1", params![format!("{REVIEW_MARKS_PREFIX}{sid}")]).map_err(db)?;
            }
            tx.commit().map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn child_sessions(&self, parent_id: &str) -> PmResult<Vec<SessionMeta>> {
        let parent_id = parent_id.to_string();
        self.run(move |c| {
            let rows = collect_strings(
                c,
                "SELECT json FROM sessions WHERE parent_id = ?1 ORDER BY json_extract(json, '$.createdAt')",
                params![parent_id],
            )?;
            sessions_from_rows(rows)
        })
        .await
    }

    // ---- messages
    async fn list_messages(&self, session_id: &str) -> PmResult<Vec<Message>> {
        let sid = session_id.to_string();
        self.run(move |c| {
            let rows = collect_strings(c, "SELECT json FROM messages WHERE session_id = ?1 ORDER BY seq", params![sid])?;
            rows.iter().map(|j| from_json(j)).collect()
        })
        .await
    }

    async fn append_message(&self, session_id: &str, m: &Message) -> PmResult<()> {
        let sid = session_id.to_string();
        let m = m.clone();
        self.run(move |c| {
            let tx = write_tx(c)?;
            let exists: bool = tx
                .query_row("SELECT 1 FROM messages WHERE session_id=?1 AND id=?2", params![sid, m.id], |_| Ok(()))
                .optional()
                .map_err(db)?
                .is_some();
            let json = to_json(&m)?;
            let text = message_text(&m);
            if exists {
                tx.execute("UPDATE messages SET json=?3, created_at=?4 WHERE session_id=?1 AND id=?2", params![sid, m.id, json, m.created_at]).map_err(db)?;
                tx.execute("DELETE FROM messages_fts WHERE session_id=?1 AND message_id=?2", params![sid, m.id]).map_err(db)?;
            } else {
                let seq: i64 = tx
                    .query_row("SELECT COALESCE(MAX(seq), -1) + 1 FROM messages WHERE session_id=?1", params![sid], |r| r.get(0))
                    .map_err(db)?;
                tx.execute(
                    "INSERT INTO messages(session_id, seq, id, created_at, json) VALUES (?1,?2,?3,?4,?5)",
                    params![sid, seq, m.id, m.created_at, json],
                )
                .map_err(db)?;
            }
            if !text.is_empty() {
                tx.execute("INSERT INTO messages_fts(text, session_id, message_id) VALUES (?1,?2,?3)", params![text, sid, m.id]).map_err(db)?;
            }
            tx.commit().map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn update_message(&self, session_id: &str, m: &Message) -> PmResult<()> {
        let sid = session_id.to_string();
        let m = m.clone();
        self.run(move |c| {
            let tx = write_tx(c)?;
            let n = tx
                .execute(
                    "UPDATE messages SET json=?3, created_at=?4 WHERE session_id=?1 AND id=?2",
                    params![sid, m.id, to_json(&m)?, m.created_at],
                )
                .map_err(db)?;
            if n == 0 {
                return Err(PmError::NotFound(format!("message {}", m.id)));
            }
            tx.execute("DELETE FROM messages_fts WHERE session_id=?1 AND message_id=?2", params![sid, m.id]).map_err(db)?;
            let text = message_text(&m);
            if !text.is_empty() {
                tx.execute("INSERT INTO messages_fts(text, session_id, message_id) VALUES (?1,?2,?3)", params![text, sid, m.id]).map_err(db)?;
            }
            tx.commit().map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn truncate_after(&self, session_id: &str, message_id: &str) -> PmResult<()> {
        let sid = session_id.to_string();
        let mid = message_id.to_string();
        self.run(move |c| {
            let tx = write_tx(c)?;
            let seq: Option<i64> = tx
                .query_row("SELECT seq FROM messages WHERE session_id=?1 AND id=?2", params![sid, mid], |r| r.get(0))
                .optional()
                .map_err(db)?;
            let Some(seq) = seq else {
                return Err(PmError::NotFound(format!("message {mid}")));
            };
            tx.execute(
                "DELETE FROM messages_fts WHERE session_id=?1 AND message_id IN
                   (SELECT id FROM messages WHERE session_id=?1 AND seq > ?2)",
                params![sid, seq],
            )
            .map_err(db)?;
            tx.execute("DELETE FROM messages WHERE session_id=?1 AND seq > ?2", params![sid, seq]).map_err(db)?;
            tx.commit().map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn search_messages(&self, query: &str, limit: usize) -> PmResult<Vec<(SessionMeta, Message)>> {
        let Some(q) = fts_query(query) else { return Ok(vec![]) };
        self.run(move |c| {
            let mut stmt = c
                .prepare(
                    "SELECT s.json, m.json FROM messages_fts f
                     JOIN messages m ON m.session_id = f.session_id AND m.id = f.message_id
                     JOIN sessions s ON s.id = f.session_id
                     WHERE messages_fts MATCH ?1
                     ORDER BY bm25(messages_fts) LIMIT ?2",
                )
                .map_err(db)?;
            let rows = stmt
                .query_map(params![q, limit as i64], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(db)?;
            let mut out = Vec::new();
            for r in rows {
                let (s, m) = r.map_err(db)?;
                // One unreadable chat or message must not make every search fail; skip it like the lists do.
                match (from_json::<SessionMeta>(&s), from_json::<Message>(&m)) {
                    (Ok(s), Ok(m)) => out.push((s, m)),
                    (Err(e), _) | (_, Err(e)) => eprintln!("pm-store: skipping unreadable search hit: {e}"),
                }
            }
            Ok(out)
        })
        .await
    }

    // ---- agents
    async fn list_agents(&self) -> PmResult<Vec<AgentProfile>> {
        self.run(|c| {
            let rows = collect_strings(c, "SELECT json FROM agents ORDER BY json_extract(json,'$.builtin') DESC, json_extract(json,'$.name')", [])?;
            Ok(decode_list(rows, "agent"))
        })
        .await
    }

    async fn upsert_agent(&self, a: &AgentProfile) -> PmResult<()> {
        let a = a.clone();
        self.run(move |c| {
            c.execute(
                "INSERT INTO agents(id, json) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET json=excluded.json",
                params![a.id, to_json(&a)?],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn delete_agent(&self, id: &str) -> PmResult<()> {
        let id = id.to_string();
        self.run(move |c| {
            c.execute("DELETE FROM agents WHERE id = ?1", params![id]).map_err(db)?;
            Ok(())
        })
        .await
    }

    // ---- checkpoints
    async fn list_checkpoints(&self, session_id: &str) -> PmResult<Vec<Checkpoint>> {
        let sid = session_id.to_string();
        self.run(move |c| {
            let rows = collect_strings(c, "SELECT json FROM checkpoints WHERE session_id=?1 ORDER BY created_at, rowid", params![sid])?;
            rows.iter().map(|j| from_json(j)).collect()
        })
        .await
    }

    async fn add_checkpoint(&self, cp: &Checkpoint) -> PmResult<()> {
        let cp = cp.clone();
        self.run(move |c| {
            c.execute(
                "INSERT INTO checkpoints(id, session_id, created_at, json) VALUES (?1,?2,?3,?4)
                 ON CONFLICT(id) DO UPDATE SET json=excluded.json",
                params![cp.id, cp.session_id, cp.created_at, to_json(&cp)?],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
    }

    // ---- usage
    async fn record_usage(&self, u: &UsageRecord) -> PmResult<()> {
        let u = u.clone();
        self.run(move |c| {
            c.execute(
                "INSERT OR REPLACE INTO usage(id, session_id, provider, model, source, input_tokens, output_tokens, cost_usd, ok, created_at, json)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![
                    u.id,
                    u.session_id,
                    u.model.provider,
                    u.model.model,
                    u.source,
                    u.input_tokens as i64,
                    u.output_tokens as i64,
                    u.cost_usd,
                    u.ok as i64,
                    u.created_at,
                    to_json(&u)?
                ],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn usage_summary(&self, q: &UsageQuery) -> PmResult<UsageSummary> {
        let q = q.clone();
        self.run(move |c| {
            let mut wh = String::from("WHERE 1=1");
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(v) = q.since {
                wh.push_str(" AND created_at >= ?");
                args.push(v.into());
            }
            if let Some(v) = q.until {
                wh.push_str(" AND created_at <= ?");
                args.push(v.into());
            }
            if let Some(v) = &q.provider {
                wh.push_str(" AND provider = ?");
                args.push(v.clone().into());
            }
            if let Some(v) = &q.source {
                wh.push_str(" AND source = ?");
                args.push(v.clone().into());
            }
            let agg = "COUNT(*), COALESCE(SUM(CASE WHEN ok=0 THEN 1 ELSE 0 END),0), COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(cost_usd),0.0)";
            let bucket = |r: &rusqlite::Row<'_>, key: String| -> rusqlite::Result<UsageBucket> {
                Ok(UsageBucket {
                    key,
                    requests: r.get::<_, i64>(1)? as u64,
                    errors: r.get::<_, i64>(2)? as u64,
                    input_tokens: r.get::<_, i64>(3)? as u64,
                    output_tokens: r.get::<_, i64>(4)? as u64,
                    cost_usd: r.get::<_, f64>(5)?,
                })
            };
            let grouped = |c: &Connection, key_expr: &str, order: &str| -> PmResult<Vec<UsageBucket>> {
                let sql = format!("SELECT {key_expr} AS k, {agg} FROM usage {wh} GROUP BY k ORDER BY {order}");
                let mut stmt = c.prepare(&sql).map_err(db)?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                        let k: String = r.get::<_, rusqlite::types::Value>(0).map(|v| match v {
                            rusqlite::types::Value::Integer(i) => i.to_string(),
                            rusqlite::types::Value::Text(s) => s,
                            other => format!("{other:?}"),
                        })?;
                        // shift columns by one: bucket() expects count at index 1
                        bucket(r, k)
                    })
                    .map_err(db)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(db)
            };
            let total_sql = format!("SELECT 'total', {agg} FROM usage {wh}");
            let total = c
                .query_row(&total_sql, rusqlite::params_from_iter(args.iter()), |r| bucket(r, "total".into()))
                .map_err(db)?;
            let by_day = grouped(
                c,
                "CAST(strftime('%s', created_at/1000, 'unixepoch', 'localtime', 'start of day', 'utc') AS INTEGER) * 1000",
                "k",
            )?;
            let mut by_model = grouped(c, "provider || '/' || model", "2 DESC")?;
            let mut by_provider = grouped(c, "provider", "2 DESC")?;
            by_model.sort_by(|a, b| b.requests.cmp(&a.requests).then(a.key.cmp(&b.key)));
            by_provider.sort_by(|a, b| b.requests.cmp(&a.requests).then(a.key.cmp(&b.key)));
            let mut by_day = by_day;
            by_day.sort_by_key(|b| b.key.parse::<i64>().unwrap_or(0));
            Ok(UsageSummary { total, by_day, by_model, by_provider, estimated_savings_usd: 0.0 })
        })
        .await
    }

    async fn recent_usage(&self, limit: usize) -> PmResult<Vec<UsageRecord>> {
        self.run(move |c| {
            let rows = collect_strings(c, "SELECT json FROM usage ORDER BY created_at DESC, rowid DESC LIMIT ?1", params![limit as i64])?;
            Ok(decode_list(rows, "usage"))
        })
        .await
    }

    // ---- kv
    async fn kv_get(&self, key: &str) -> PmResult<Option<serde_json::Value>> {
        let key = key.to_string();
        self.run(move |c| {
            let j: Option<String> =
                c.query_row("SELECT json FROM kv WHERE key=?1", params![key], |r| r.get(0)).optional().map_err(db)?;
            j.map(|j| from_json(&j)).transpose()
        })
        .await
    }

    async fn kv_set(&self, key: &str, value: &serde_json::Value) -> PmResult<()> {
        let key = key.to_string();
        let json = to_json(value)?;
        self.run(move |c| {
            c.execute(
                "INSERT INTO kv(key, json) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET json=excluded.json",
                params![key, json],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn kv_delete(&self, key: &str) -> PmResult<()> {
        let key = key.to_string();
        self.run(move |c| {
            c.execute("DELETE FROM kv WHERE key=?1", params![key]).map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn kv_list(&self, prefix: &str) -> PmResult<Vec<(String, serde_json::Value)>> {
        let prefix = prefix.to_string();
        self.run(move |c| {
            // Exact, case-sensitive prefix match (LIKE is case-insensitive for ASCII, so "a/" would also list "A/").
            let mut stmt = c
                .prepare("SELECT key, json FROM kv WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key")
                .map_err(db)?;
            let rows = stmt
                .query_map(params![prefix], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(db)?;
            let mut out = Vec::new();
            for r in rows {
                let (k, j) = r.map_err(db)?;
                out.push((k, from_json(&j)?));
            }
            Ok(out)
        })
        .await
    }

    // ---- standing grants
    async fn list_session_grants(&self) -> PmResult<Vec<SessionGrant>> {
        self.run(|c| {
            let mut st = c
                .prepare("SELECT session_id, grant_key, tool, approval_id, created_at FROM session_grants ORDER BY created_at, session_id, grant_key")
                .map_err(db)?;
            let rows = st
                .query_map([], |r| {
                    Ok(SessionGrant { session_id: r.get(0)?, grant_key: r.get(1)?, tool: r.get(2)?, approval_id: r.get(3)?, created_at: r.get(4)? })
                })
                .map_err(db)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(db)
        })
        .await
    }

    async fn put_session_grant(&self, g: &SessionGrant) -> PmResult<()> {
        let g = g.clone();
        self.run(move |c| {
            c.execute(
                "INSERT INTO session_grants(session_id, grant_key, tool, approval_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(session_id, grant_key) DO UPDATE SET tool=excluded.tool, approval_id=excluded.approval_id, created_at=excluded.created_at",
                params![g.session_id, g.grant_key, g.tool, g.approval_id, g.created_at],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
    }

    async fn delete_session_grant(&self, session_id: &str, grant_key: &str) -> PmResult<bool> {
        let (sid, key) = (session_id.to_string(), grant_key.to_string());
        self.run(move |c| {
            let n = c.execute("DELETE FROM session_grants WHERE session_id = ?1 AND grant_key = ?2", params![sid, key]).map_err(db)?;
            Ok(n > 0)
        })
        .await
    }
}


#[cfg(test)]
mod tests;
