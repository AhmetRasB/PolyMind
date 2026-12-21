//! `polymind.workers.*`: "cloud workers" are remote machines that run agents; Polymind has none. What exists on this
//! computer is the same idea in small: agent runs with no window attached (automations, channel replies, webhooks, local
//! API calls) and council runs. This lists them and stops them, under an honest name: background runs.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

/// The UI opens a chat by session key; the engine only knows ids.
async fn key_of(ctx: &Arc<UiCtx>, agents: &[pm_types::AgentProfile], session_id: &str) -> Option<String> {
    let meta = ctx.deps.store.get_session(session_id).await.ok().flatten()?;
    Some(ctx.key_of(&meta, agents))
}

pub(super) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let mut running: Vec<Value> = vec![];

    // Runs with no window: automations, channel replies, webhooks and local API calls all end up here.
    let agents = ctx.load_agents().await;
    for (run_id, session_id, depth) in ctx.deps.engine.headless_runs() {
        let title = ctx.deps.store.get_session(&session_id).await.ok().flatten().map(|m| m.title).unwrap_or_default();
        running.push(json!({ "kind": "run", "id": run_id, "title": title, "sessionId": session_id, "sessionKey": key_of(ctx, &agents, &session_id).await, "depth": depth, "startedAt": Value::Null }));
    }

    // Council runs that have not finished.
    let council = super::super::polymind_council::dispatch(ctx, "polymind.council.runs", &json!({})).await;
    let mut recent: Vec<Value> = vec![];
    if let Some(Ok(v)) = council {
        for r in v.get("runs").and_then(Value::as_array).cloned().unwrap_or_default() {
            let id = r.get("runId").cloned().unwrap_or(Value::Null);
            let title = r.get("projectName").cloned().unwrap_or(Value::Null);
            if r.get("running").and_then(Value::as_bool) == Some(true) {
                running.push(json!({
                    "kind": "council", "id": id, "title": title, "sessionId": r.get("sessionId"), "mode": r.get("mode"),
                    "startedAt": r.get("startedAt"), "waitingApproval": r.get("waitingApproval"),
                }));
            } else {
                recent.push(json!({
                    "kind": "council", "id": id, "title": title, "status": r.get("status"), "mode": r.get("mode"),
                    "startedAt": r.get("startedAt"), "finishedAt": r.get("finishedAt"),
                }));
            }
        }
    }

    let mut automations: Vec<Value> = vec![];
    if let Some(gw) = &ctx.deps.gateway {
        for (id, started) in gw.running_automations() {
            let name = gw.get_automation(&id).map(|a| a.name).unwrap_or_else(|| id.clone());
            automations.push(json!({ "id": id, "name": name, "startedAt": started }));
        }
        for r in gw.list_automation_runs(None).await.into_iter().take(15) {
            recent.push(json!({
                "kind": "automation", "id": r.id, "title": r.automation_name, "status": r.status, "trigger": r.trigger,
                "startedAt": r.started_at, "finishedAt": r.finished_at, "durationMs": r.duration_ms, "error": r.error,
                "summary": r.summary, "sessionId": r.session_id, "sessionKey": match &r.session_id { Some(sid) => key_of(ctx, &agents, sid).await, None => None }, "tokens": r.tokens,
            }));
        }
    }
    recent.sort_by_key(|r| std::cmp::Reverse(r["finishedAt"].as_i64().unwrap_or(0)));
    recent.truncate(25);
    automations.sort_by_key(|a| a["startedAt"].as_i64().unwrap_or(0));
    Ok(json!({ "ts": now(), "running": running, "automations": automations, "recent": recent }))
}

/// Stop one run: `{kind:"run", id}` (a run with no window) or `{kind:"council", id}`.
pub(super) async fn stop(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (run | council)"))?;
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    match kind {
        "run" => {
            // Only runs that really are windowless can be stopped from here.
            if !ctx.deps.engine.headless_runs().iter().any(|(r, _, _)| r == id) {
                return Err(RpcError::invalid("this run is not active any more"));
            }
            ctx.deps.engine.cancel(id);
            Ok(json!({ "kind": kind, "id": id, "stopped": true }))
        }
        "council" => {
            let r = super::super::polymind_council::dispatch(ctx, "polymind.council.abort", &json!({ "runId": id })).await.ok_or_else(|| RpcError::unavailable("council is not available"))??;
            Ok(json!({ "kind": kind, "id": id, "stopped": r.get("aborted").and_then(Value::as_bool).unwrap_or(false) }))
        }
        _ => Err(RpcError::invalid("kind must be run or council")),
    }
}
