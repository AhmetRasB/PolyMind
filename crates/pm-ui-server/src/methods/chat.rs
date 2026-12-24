//! chat.* and run-control methods.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};

use super::Reply;
use crate::convert::*;
use crate::ctx::{lk, UiCtx};
use crate::send::{abort_session, queued_items, retry_in_place, send_message, session_lock, Aborted, RetryRequest, SendRequest};
use crate::wire::*;

pub(crate) async fn send(ctx: &Arc<UiCtx>, p: &Value) -> Result<Reply, RpcError> {
    let key = p_str(p, "sessionKey").ok_or_else(|| RpcError::invalid("sessionKey required"))?;
    let idem = p_str(p, "idempotencyKey").ok_or_else(|| RpcError::invalid("idempotencyKey required"))?.to_string();
    if let Some(message_id) = p_str(p, "retryMessageId") {
        // answer a message of this chat again, in place (S2-29); `retryRemoves` = the user agreed to remove that many.
        // Never from a phone: `policy::check_params` refuses the field there (S2-218).
        let session = ctx.resolve_session(key, p_str(p, "agentId"), false).await?;
        let req = RetryRequest { run_id: idem, message_id: message_id.to_string(), removes: p_u64(p, "retryRemoves") };
        let (run_id, status) = retry_in_place(ctx, &session, req).await?;
        return Ok(json!({ "runId": run_id, "status": status.wire() }).into());
    }
    let message = p.get("message").and_then(Value::as_str).unwrap_or_default().to_string();
    let session = ctx.resolve_session(key, p_str(p, "agentId"), true).await?;
    let mentions: Vec<String> = p
        .get("mentions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|m| m.as_str().map(str::to_string).or_else(|| p_str(m, "handle").map(str::to_string)))
                .collect()
        })
        .unwrap_or_default();
    let req = SendRequest {
        run_id: idem.clone(),
        message,
        attachments: p.get("attachments").and_then(Value::as_array).cloned().unwrap_or_default(),
        queue_mode: p_str(p, "queueMode").map(str::to_string),
        require_idle: p_bool(p, "requireIdle").unwrap_or(false),
        mentions,
    };
    let status = send_message(ctx, &session, req, true).await?;
    Ok(Reply { payload: json!({ "runId": idem, "status": status.wire() }), release: Some(idem) })
}

/// Stop the runs of a chat once no send of it is half way: a Stop that follows a "started" at once finds the run.
async fn abort_now(ctx: &Arc<UiCtx>, session_id: &str, run_id: Option<&str>, clear_queued: bool) -> Aborted {
    let lock = session_lock(ctx, session_id);
    let _g = lock.lock().await;
    abort_session(ctx, session_id, run_id, clear_queued).await
}

/// The ids a Stop answers with. A queued message named by its own id was removed, which is what was asked for; ones
/// that went with `discardPendingInput` are only listed as removed.
fn stopped_ids(done: &Aborted, run_id: Option<&str>) -> Vec<String> {
    let mut ids = done.runs.clone();
    ids.extend(done.dropped.iter().filter(|d| Some(d.as_str()) == run_id).cloned());
    ids
}

pub(crate) async fn abort(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "sessionKey").ok_or_else(|| RpcError::invalid("sessionKey required"))?;
    let session = ctx.resolve_session(key, p_str(p, "agentId"), false).await?;
    let done = abort_now(ctx, &session.id, p_str(p, "runId"), p_bool(p, "discardPendingInput").unwrap_or(false)).await;
    let ids = stopped_ids(&done, p_str(p, "runId"));
    Ok(json!({ "ok": true, "aborted": !ids.is_empty(), "runIds": ids, "removedRunIds": done.dropped }))
}

pub(crate) async fn sessions_abort(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").or_else(|| p_str(p, "sessionKey")).ok_or_else(|| RpcError::invalid("key required"))?;
    let session = ctx.resolve_session(key, p_str(p, "agentId"), false).await?;
    let done = abort_now(ctx, &session.id, p_str(p, "runId"), p_bool(p, "clearQueued").unwrap_or(false)).await;
    let ids = stopped_ids(&done, p_str(p, "runId"));
    Ok(json!({
        "ok": true,
        "abortedRunId": ids.first(),
        "status": if ids.is_empty() { "no-active-run" } else { "aborted" },
        "removedRunIds": done.dropped,
    }))
}

pub(crate) async fn messages_subscribe(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").or_else(|| p_str(p, "sessionKey")).ok_or_else(|| RpcError::invalid("key required"))?;
    let session = ctx.resolve_session(key, p_str(p, "agentId"), true).await?;
    let agents = ctx.load_agents().await;
    let canonical = ctx.key_of(&session, &agents);
    let mut out = json!({ "key": canonical, "agentId": ctx.agent_id_of(&session, &agents), "subscribed": true, "approvalReplay": [] });
    if let Some(sub) = p_str(p, "subscriptionId") {
        out["subscriptionId"] = json!(sub);
    }
    Ok(out)
}

pub(crate) async fn messages_unsubscribe(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").or_else(|| p_str(p, "sessionKey")).unwrap_or("main");
    let canonical = match ctx.resolve_session(key, p_str(p, "agentId"), false).await {
        Ok(s) => {
            let agents = ctx.load_agents().await;
            ctx.key_of(&s, &agents)
        }
        Err(_) => key.to_string(),
    };
    Ok(json!({ "key": canonical, "subscribed": false }))
}

fn cursor_encode(session_id: &str, message_id: &str) -> String {
    let j = json!({ "sessionId": session_id, "messageId": message_id, "direction": "older" }).to_string();
    format!("history-page:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(j))
}

fn cursor_decode(c: &str) -> Option<String> {
    let b = c.strip_prefix("history-page:")?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(b).ok()?;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    v.get("messageId").and_then(Value::as_str).map(str::to_string)
}

/// `chat.history`: newest-`limit` window of the converted transcript with `sessionInfo` and `inFlightRun`.
pub(crate) async fn history(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    history_inner(ctx, p, false).await
}

/// `chat.startup`: `chat.history` plus the commands bootstrap (`metadata`).
pub(crate) async fn startup(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    history_inner(ctx, p, true).await
}

async fn history_inner(ctx: &Arc<UiCtx>, p: &Value, with_metadata: bool) -> RpcResult {
    let key = p_str(p, "sessionKey").ok_or_else(|| RpcError::invalid("sessionKey required"))?;
    let session = ctx.resolve_session(key, p_str(p, "agentId"), true).await?;
    let limit = p_u64(p, "limit").unwrap_or(80).clamp(1, 1000) as usize;
    let max_bytes = p_u64(p, "maxBytes").unwrap_or(262_144).max(1024) as usize;
    let tr_max = p_u64(p, "toolResultMaxChars").map(|n| n as usize);

    let msgs = ctx.deps.store.list_messages(&session.id).await?;
    // stopped answers and model fallbacks (facts the message type has no field for)
    let mut meta = pm_engine::msgmeta::load_session(&*ctx.deps.store, &session.id).await;
    let turkish = crate::translate::prefers_turkish(ctx);
    let mut all: Vec<Value> = Vec::new();
    let mut seq = 1u64;
    let mut last_id: Option<String> = None;
    for m in &msgs {
        let idem = if m.role == pm_types::Role::User { lk(&ctx.user_idem).get(&m.id).cloned() } else { None };
        let conv = convert_message(
            m,
            &ConvertOpts {
                seq_start: seq,
                tool_result_max_chars: tr_max,
                run_id: idem.clone(),
                idempotency_key: idem,
                meta: meta.remove(&m.id),
                turkish,
            },
        );
        seq += conv.len() as u64;
        if !conv.is_empty() {
            last_id = Some(m.id.clone());
        }
        all.extend(conv);
    }
    let total = all.len();
    let end = window_end(&all, p);
    let mut start = end.saturating_sub(limit);
    let mut size: usize = all[start..end].iter().map(|m| m.to_string().len()).sum();
    while size > max_bytes && end - start > 1 {
        size -= all[start].to_string().len();
        start += 1;
    }
    let window: Vec<Value> = all[start..end].to_vec();
    let has_more = start > 0;

    let agents = ctx.load_agents().await;
    let canonical = ctx.key_of(&session, &agents);
    let row = ctx.row(&session, &agents, None);
    let sid = ctx.wire_session_id(&session.id);
    let mut info = json!({
        "key": canonical,
        "kind": "direct",
        "sessionId": sid,
        "updatedAt": session.updated_at,
        "hasActiveRun": row["hasActiveRun"],
        "activeRunIds": row["activeRunIds"],
        "queueMode": "followup",
        "thinkingLevel": "off",
        "verboseLevel": "off",
        "model": row["model"],
        "modelProvider": row["modelProvider"],
        "totalTokens": session.total_tokens,
    });
    for k in ["status", "lastRunId", "permissionMode", "permissionModeInherited"] {
        if !row[k].is_null() {
            info[k] = row[k].clone();
        }
    }
    if let Some(id) = &last_id {
        info["activeLeafEntryId"] = json!(id);
    }

    let queued = queued_items(ctx, &session.id);
    let mut out = json!({
        "sessionKey": canonical,
        "sessionId": sid,
        "messages": window,
        "sessionInfo": info,
        "thinkingLevel": "off",
        "verboseLevel": "off",
        "fastMode": false,
        "pendingInputs": { "items": queued, "total": queued.len() },
        "hasMore": has_more,
        "nextOffset": total - start,
        "totalMessages": total,
        "completeSnapshot": !has_more,
    });
    if has_more {
        if let Some(first) = window_first_id(&all, start) {
            out["olderCursor"] = json!(cursor_encode(&sid, &first));
        } else {
            out["hasMore"] = json!(false);
            out["completeSnapshot"] = json!(true);
        }
    }
    // A run in progress: the streaming bubble is seeded from here after a reconnect. In the chat of a sub-agent or a team
    // member that is the run another run started; elsewhere the run the user started comes first.
    let in_flight = {
        let runs = lk(&ctx.runs);
        let seeded = runs
            .values()
            .filter(|r| r.session_id == session.id && !r.terminal_sent)
            .min_by_key(|r| (r.parent.is_some(), r.started_at))
            .map(|r| {
                let sent_len = r.text.len().saturating_sub(r.pending_text.len());
                let mut text_end = sent_len;
                while !r.text.is_char_boundary(text_end) {
                    text_end -= 1;
                }
                let mut v = json!({ "runId": r.oc_run_id, "text": r.text[..text_end], "startedAt": r.started_at });
                if r.chat_seq > 0 {
                    v["textThroughEventSeq"] = json!(r.chat_seq - 1);
                }
                v
            });
        seeded
    };
    // The engine has started a run whose first event was not handled yet: it has no text so far. `hasActiveRun` already
    // counts it, and the two belong together.
    let in_flight = match in_flight {
        None if row["hasActiveRun"] == true => ctx.active_runs_of(&session.id).first().map(|id| json!({ "runId": id, "text": "", "startedAt": now() })),
        f => f,
    };
    if let Some(f) = in_flight {
        out["inFlightRun"] = f;
    }
    if with_metadata {
        out["metadata"] = json!({ "revision": "1", "commands": super::agents::commands_value(ctx).await });
    }
    Ok(out)
}

/// Where the history window ends (exclusive). An older page names its boundary: `messageId` or `cursor` (the window
/// ends just before that message), or `offset` (how many of the newest messages the caller already has; the copy
/// transcript loop pages with it). A boundary that is no longer in the transcript (the chat was reset or the message
/// edited away) gives an empty page, never the newest messages again: the caller would add them twice.
fn window_end(all: &[Value], p: &Value) -> usize {
    let total = all.len();
    let selector = match p_str(p, "messageId") {
        Some(mid) => Some(Some(mid.to_string())),
        None => p_str(p, "cursor").map(cursor_decode),
    };
    match selector {
        Some(Some(mid)) => all.iter().position(|m| m["__openclaw"]["id"].as_str() == Some(mid.as_str())).unwrap_or(0),
        Some(None) => 0,
        None => total.saturating_sub(p_u64(p, "offset").unwrap_or(0).min(total as u64) as usize),
    }
}

fn window_first_id(all: &[Value], start: usize) -> Option<String> {
    all.get(start).and_then(|m| m["__openclaw"]["id"].as_str()).map(str::to_string)
}

pub(crate) async fn metadata(ctx: &Arc<UiCtx>, _p: &Value) -> RpcResult {
    let commands = super::agents::commands_value(ctx).await;
    let (models, _) = super::agents::model_choices(ctx).await;
    Ok(json!({ "revision": "1", "commands": commands, "models": models }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_roundtrip() {
        let c = cursor_encode("sid", "m-1");
        assert!(c.starts_with("history-page:"));
        assert_eq!(cursor_decode(&c).as_deref(), Some("m-1"));
        assert!(cursor_decode("garbage").is_none());
    }

    #[test]
    fn window_end_follows_boundaries_and_offsets() {
        let all: Vec<Value> = (0..5).map(|i| json!({ "__openclaw": { "id": format!("m{i}") } })).collect();
        assert_eq!(window_end(&all, &json!({})), 5);
        assert_eq!(window_end(&all, &json!({ "messageId": "m3" })), 3);
        assert_eq!(window_end(&all, &json!({ "cursor": cursor_encode("sid", "m2") })), 2);
        // the copy-transcript loop: offset = how many of the newest it already has
        assert_eq!(window_end(&all, &json!({ "offset": 2 })), 3);
        assert_eq!(window_end(&all, &json!({ "offset": 99 })), 0);
        // a boundary that is gone gives an empty older page, not the newest messages again
        assert_eq!(window_end(&all, &json!({ "messageId": "gone" })), 0);
        assert_eq!(window_end(&all, &json!({ "cursor": cursor_encode("sid", "gone") })), 0);
        assert_eq!(window_end(&all, &json!({ "cursor": "garbage" })), 0);
    }
}
