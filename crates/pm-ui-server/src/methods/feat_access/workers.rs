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

/// A running automation and the chat its windowless run works in.
struct RunningAutomation {
    id: String,
    name: String,
    started: i64,
    /// The chat its runner reported (`Gateway::running_automation_session`); `None` until the run started.
    session: Option<String>,
}

/// Index of the automation whose run works in `session_id` (S2-139: by the chat id the runner reported, never by the
/// chat's title).
fn owner_of(autos: &[RunningAutomation], claimed: &[bool], session_id: &str) -> Option<usize> {
    (0..autos.len()).find(|&i| !claimed[i] && autos[i].session.as_deref() == Some(session_id))
}

pub(super) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let mut running: Vec<Value> = vec![];

    // Automations running right now. Each one is also a windowless run below; it is listed once, as that run (which
    // can be stopped), under the automation's name.
    let mut autos: Vec<RunningAutomation> = vec![];
    if let Some(gw) = &ctx.deps.gateway {
        for (id, started) in gw.running_automations() {
            let session = gw.running_automation_session(&id);
            let name = gw.get_automation(&id).map(|a| a.name).or_else(|| super::super::feat_automation::removed_name(&id)).unwrap_or_default();
            autos.push(RunningAutomation { id, name, started, session });
        }
    }
    // the oldest automation claims a run first, so two automations never share one
    autos.sort_by_key(|a| a.started);
    let mut claimed: Vec<bool> = vec![false; autos.len()];

    // Runs with no window: automations, channel replies, webhooks and local API calls all end up here.
    let agents = ctx.load_agents().await;
    for (run_id, session_id, depth) in ctx.deps.engine.headless_runs() {
        let meta = ctx.deps.store.get_session(&session_id).await.ok().flatten();
        let owner = if depth == 0 { owner_of(&autos, &claimed, &session_id) } else { None };
        let title = meta.map(|m| m.title).unwrap_or_default();
        let mut row = json!({ "kind": "run", "id": run_id, "title": title, "sessionId": session_id, "sessionKey": key_of(ctx, &agents, &session_id).await, "depth": depth, "startedAt": Value::Null });
        if let Some(i) = owner {
            claimed[i] = true;
            // a run whose automation is gone keeps its chat's title
            if !autos[i].name.is_empty() {
                row["title"] = json!(autos[i].name);
            }
            row["automationId"] = json!(autos[i].id);
            row["startedAt"] = json!(autos[i].started);
        }
        running.push(row);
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
        // only those whose run was not found above (it has not reached the engine yet, or it is just ending)
        for (a, _) in autos.iter().zip(&claimed).filter(|(_, c)| !**c) {
            automations.push(json!({ "id": a.id, "name": a.name, "startedAt": a.started }));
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

/// A refused stop, with a stable code and in the language of the window that asked.
fn refused(ctx: &UiCtx, code: &str, en: &str, tr: &str) -> RpcError {
    RpcError::invalid(if crate::translate::prefers_turkish(ctx) { tr } else { en }).with_detail_code(code)
}

/// Stop one run: `{kind:"run", id}` (a run with no window) or `{kind:"council", id}`.
pub(super) async fn stop(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").ok_or_else(|| refused(ctx, "BACKGROUND_RUN_KIND", "kind required (run or council)", "Tür gerekli (run ya da council)."))?;
    let id = p_str(p, "id").ok_or_else(|| refused(ctx, "BACKGROUND_RUN_ID_REQUIRED", "id required", "Kimlik gerekli."))?;
    match kind {
        "run" => {
            // Only runs that really are windowless can be stopped from here. The engine ends the run as cancelled; an
            // automation's history then records it as stopped (`Engine::run_headless_outcome`). `cancel` says false
            // when the run ended between the two calls.
            let engine = &ctx.deps.engine;
            if !engine.headless_runs().iter().any(|(r, _, _)| r == id) || !engine.cancel(id) {
                // usually the run just finished on its own while the user confirmed the stop
                return Err(refused(ctx, "BACKGROUND_RUN_ENDED", "This run has already finished.", "Bu çalıştırma zaten bitti."));
            }
            Ok(json!({ "kind": kind, "id": id, "stopped": true }))
        }
        "council" => {
            let r = super::super::polymind_council::dispatch(ctx, "polymind.council.abort", &json!({ "runId": id })).await.ok_or_else(|| refused(ctx, "BACKGROUND_RUN_KIND", "kind must be run or council", "Tür run ya da council olmalı."))??;
            Ok(json!({ "kind": kind, "id": id, "stopped": r.get("aborted").and_then(Value::as_bool).unwrap_or(false) }))
        }
        _ => Err(refused(ctx, "BACKGROUND_RUN_KIND", "kind must be run or council", "Tür run ya da council olmalı.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto(id: &str, session: Option<&str>, started: i64) -> RunningAutomation {
        RunningAutomation { id: id.into(), name: id.to_uppercase(), started, session: session.map(str::to_string) }
    }

    #[test]
    fn an_automation_claims_the_run_in_its_reported_chat_only() {
        let autos = vec![auto("a", Some("chat-1"), 10), auto("b", None, 20), auto("c", Some("chat-3"), 30)];
        let claimed = vec![false; 3];
        assert_eq!(owner_of(&autos, &claimed, "chat-1"), Some(0));
        assert_eq!(owner_of(&autos, &claimed, "chat-3"), Some(2));
        // a channel reply or API call in another chat, whatever its title, belongs to no automation
        assert_eq!(owner_of(&autos, &claimed, "chat-9"), None);
        // an automation whose chat is not reported yet claims nothing (it is listed as starting instead)
        assert_eq!(owner_of(&autos, &[false, false, false], ""), None);
        // a run is claimed once
        assert_eq!(owner_of(&autos, &[true, false, false], "chat-1"), None);
    }
}
