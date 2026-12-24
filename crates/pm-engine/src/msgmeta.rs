//! Small per-message facts the `Message` type has no field for, kept in the store's key-value table:
//! whether an assistant answer was stopped before it finished, which model answered instead of the one asked for (and
//! why), how the answer was produced, whether a question was left without an answer, and which team a task was given to
//! (`team`, on the user message: its members, mode and synthesizer, so a retry asks the same team). One key per
//! message and field (`msgmeta/<session>/<message>/<field>`), so two writers never overwrite each other. `pm-store` drops
//! a session's keys together with the session.

use std::collections::HashMap;

use pm_types::Store;
use serde_json::{json, Map, Value};

/// Key prefix of every message fact. Must match `pm_store::MESSAGE_META_PREFIX`.
pub const PREFIX: &str = "msgmeta/";

/// Field: the answer was stopped by the user before the model finished. Value: `"aborted"`.
pub const STOP: &str = "stop";
/// Field: the model that answered is not the one asked for. Value: `{from, to, reasonCode}`.
pub const ROUTE: &str = "route";
/// Field (on a user message): the user stopped the run before any answer came. Value: `"stopped"`.
pub const UNANSWERED: &str = "unanswered";
/// Field: how the answer was produced. Value: `{inputTokens, outputTokens, ttftMs?, durationMs}`.
pub const STATS: &str = "stats";

fn session_prefix(session_id: &str) -> String {
    format!("{PREFIX}{session_id}/")
}

fn key(session_id: &str, message_id: &str, field: &str) -> String {
    format!("{PREFIX}{session_id}/{message_id}/{field}")
}

/// Record one fact of a message. Failures are logged, never fatal: the message itself is what matters.
pub async fn put(store: &dyn Store, session_id: &str, message_id: &str, field: &str, value: Value) {
    if session_id.is_empty() || message_id.is_empty() {
        return;
    }
    if let Err(e) = store.kv_set(&key(session_id, message_id, field), &value).await {
        tracing::warn!("could not save message meta {field}: {e}");
    }
}

/// Mark an assistant message as stopped before it finished.
pub async fn mark_stopped(store: &dyn Store, session_id: &str, message_id: &str) {
    put(store, session_id, message_id, STOP, json!("aborted")).await;
}

/// Mark a user message whose run was stopped before any answer was stored, so the chat can say so and offer a
/// Retry after a reload.
pub async fn mark_unanswered(store: &dyn Store, session_id: &str, message_id: &str) {
    put(store, session_id, message_id, UNANSWERED, json!("stopped")).await;
}

/// The question is being answered again: the note that it was stopped is no longer true.
pub async fn clear_unanswered(store: &dyn Store, session_id: &str, message_id: &str) {
    if let Err(e) = store.kv_delete(&key(session_id, message_id, UNANSWERED)).await {
        tracing::warn!("could not remove message meta {UNANSWERED}: {e}");
    }
}

/// The facts of one message as one object (`{stop?, route?, stats?, unanswered?}`), `None` when there are none.
pub async fn load_one(store: &dyn Store, session_id: &str, message_id: &str) -> Option<Value> {
    let mut out = Map::new();
    for field in [STOP, ROUTE, STATS, UNANSWERED] {
        if let Ok(Some(v)) = store.kv_get(&key(session_id, message_id, field)).await {
            out.insert(field.to_string(), v);
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Every message fact of a session: message id -> `{stop?, route?, stats?, unanswered?, team?}` (`team` is only here, not
/// in [`load_one`]).
pub async fn load_session(store: &dyn Store, session_id: &str) -> HashMap<String, Value> {
    let prefix = session_prefix(session_id);
    let mut out: HashMap<String, Value> = HashMap::new();
    let Ok(rows) = store.kv_list(&prefix).await else { return out };
    for (k, v) in rows {
        let Some(rest) = k.strip_prefix(&prefix) else { continue };
        let Some((mid, field)) = rest.split_once('/') else { continue };
        if mid.is_empty() || field.is_empty() {
            continue;
        }
        let e = out.entry(mid.to_string()).or_insert_with(|| json!({}));
        e[field] = v;
    }
    out
}

/// Drop every message fact of a session (stores without `pm-store`'s cleanup).
pub async fn clear_session(store: &dyn Store, session_id: &str) {
    if let Ok(rows) = store.kv_list(&session_prefix(session_id)).await {
        for (k, _) in rows {
            let _ = store.kv_delete(&k).await;
        }
    }
}
