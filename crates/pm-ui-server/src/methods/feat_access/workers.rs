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

/// A running automation, as far as it helps to find the windowless run it started.
struct RunningAutomation {
    id: String,
    name: String,
    started: i64,
    /// The chat it continues (known for "continue this chat" automations).
    session: Option<String>,
    /// The start of its prompt before any `{{...}}` template: a new run's session is titled after the prompt.
    prompt_head: String,
}

/// Does the windowless run in `meta` belong to `a`? Its chat is the one `a` continues, or a chat made when `a` started
/// whose title is the start of `a`'s prompt.
fn run_belongs_to(a: &RunningAutomation, meta: &pm_types::SessionMeta) -> bool {
    if let Some(s) = &a.session {
        return *s == meta.id;
    }
    if meta.created_at + 2_000 < a.started {
        return false;
    }
    let n = a.prompt_head.chars().count().min(meta.title.chars().count());
    a.prompt_head.chars().take(n).eq(meta.title.chars().take(n))
}

pub(super) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let mut running: Vec<Value> = vec![];

    // Automations running right now. Each one is also a windowless run below; it is listed once, as that run (which
    // can be stopped), under the automation's name.
    let mut autos: Vec<RunningAutomation> = vec![];
    if let Some(gw) = &ctx.deps.gateway {
        for (id, started) in gw.running_automations() {
            let a = gw.get_automation(&id);
            let session = a.as_ref().and_then(|a| match &a.delivery {
                pm_types::Delivery::Session { session_id } => session_id.clone(),
                _ => None,
            });
            let prompt_head = a.as_ref().map(|a| a.prompt.split("{{").next().unwrap_or("").trim_start().to_string()).unwrap_or_default();
            let name = a.map(|a| a.name).unwrap_or_else(|| id.clone());
            autos.push(RunningAutomation { id, name, started, session, prompt_head });
        }
    }
    // the oldest automation claims a run first, so two automations never share one
    autos.sort_by_key(|a| a.started);
    let mut claimed: Vec<bool> = vec![false; autos.len()];

    // Runs with no window: automations, channel replies, webhooks and local API calls all end up here.
    let agents = ctx.load_agents().await;
    for (run_id, session_id, depth) in ctx.deps.engine.headless_runs() {
        let meta = ctx.deps.store.get_session(&session_id).await.ok().flatten();
        let owner = meta.as_ref().filter(|_| depth == 0).and_then(|m| (0..autos.len()).find(|&i| !claimed[i] && run_belongs_to(&autos[i], m)));
        let title = meta.map(|m| m.title).unwrap_or_default();
        let mut row = json!({ "kind": "run", "id": run_id, "title": title, "sessionId": session_id, "sessionKey": key_of(ctx, &agents, &session_id).await, "depth": depth, "startedAt": Value::Null });
        if let Some(i) = owner {
            claimed[i] = true;
            row["title"] = json!(autos[i].name);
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

/// Stop one run: `{kind:"run", id}` (a run with no window) or `{kind:"council", id}`.
pub(super) async fn stop(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (run | council)"))?;
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    match kind {
        "run" => {
            // Only runs that really are windowless can be stopped from here.
            let Some((_, session_id, _)) = ctx.deps.engine.headless_runs().into_iter().find(|(r, _, _)| r == id) else {
                // usually the run just finished on its own while the user confirmed the stop
                let msg = if crate::translate::prefers_turkish(ctx) { "Bu çalıştırma zaten bitti." } else { "This run has already finished." };
                return Err(RpcError::invalid(msg));
            };
            // an automation's history then records the run as stopped, not as finished
            if let Some(gw) = &ctx.deps.gateway {
                gw.note_session_stopped(&session_id);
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

#[cfg(test)]
mod tests {
    use super::*;
    use pm_types::*;

    fn meta(id: &str, title: &str, created_at: i64) -> SessionMeta {
        SessionMeta {
            id: id.into(), project_id: None, parent_id: None, parent_message_id: None, title: title.into(), kind: SessionKind::Chat, cwd: None,
            target: RouteTarget::Auto { tags: vec![] }, plan_target: None, compare_models: vec![], agent_profile_id: None, mode: Default::default(),
            routing: Default::default(), auto_approve: None, created_at, updated_at: created_at, archived: false, pinned: false, cost_usd: 0.0, total_tokens: 0,
        }
    }

    fn auto(session: Option<&str>, prompt_head: &str, started: i64) -> RunningAutomation {
        RunningAutomation { id: "a".into(), name: "A".into(), started, session: session.map(str::to_string), prompt_head: prompt_head.into() }
    }

    #[test]
    fn an_automation_claims_its_own_run_only() {
        // a run in a new chat, titled after the prompt and made when the automation started
        let a = auto(None, "Summarise open todos in the repo", 10_000);
        assert!(run_belongs_to(&a, &meta("s1", "Summarise open todos in the repo", 10_050)));
        // a chat made long before (a channel reply in an old chat) or about something else
        assert!(!run_belongs_to(&a, &meta("s2", "Summarise open todos in the repo", 1_000)));
        assert!(!run_belongs_to(&a, &meta("s3", "Hello from Telegram", 10_050)));
        // a long prompt: the title holds its first characters only
        let long = auto(None, &"x".repeat(200), 10_000);
        assert!(run_belongs_to(&long, &meta("s4", &"x".repeat(60), 10_000)));
        // "continue this chat": the chat id decides
        let cont = auto(Some("chat-9"), "anything", 10_000);
        assert!(run_belongs_to(&cont, &meta("chat-9", "Older title", 1)));
        assert!(!run_belongs_to(&cont, &meta("chat-8", "anything", 10_000)));
    }
}
