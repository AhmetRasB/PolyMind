//! Approval methods: `approval.resolve`, `*.approval.list`, `exec.approvals.get`.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::{lk, UiCtx};
use crate::gate::decision_from_wire;
use crate::translate::ApprovalKind;
use crate::wire::*;

pub const METHODS: &[&str] = &["exec.approval.grants.list", "exec.approval.grants.revoke", "approval.history"];

const HISTORY_MAX: usize = 300;

fn clip(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    if t.trim().is_empty() {
        "-".to_string()
    } else {
        t
    }
}

fn stale(id: &str) -> RpcError {
    RpcError::invalid(format!("unknown or expired approval id: {id}")).with_details(json!({ "reason": "APPROVAL_NOT_FOUND", "code": "APPROVAL_NOT_FOUND" }))
}

pub(crate) async fn resolve(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let wire = p_str(p, "decision").ok_or_else(|| RpcError::invalid("decision required"))?;
    let decision = decision_from_wire(wire, p_str(p, "note")).ok_or_else(|| RpcError::invalid(format!("invalid decision: {wire}")))?;
    let info = lk(&ctx.approvals).get(id).cloned();
    if ctx.deps.gate.is_pending(id) {
        ctx.deps.gate.respond(id, decision);
    } else if info.is_some() {
        // the engine announced the request but has not reached the gate yet
        ctx.deps.gate.respond_or_remember(id, decision);
    } else {
        return Err(stale(id));
    }
    let info = info.ok_or_else(|| stale(id))?;
    let req = &info.payload["request"];
    let presentation = match info.kind {
        ApprovalKind::Exec => json!({ "kind": "exec", "commandText": req["command"], "allowedDecisions": req["allowedDecisions"], "agentId": req["agentId"] }),
        ApprovalKind::Plugin => json!({
            "kind": "plugin", "title": clip(req["title"].as_str().unwrap_or(""), 80), "description": clip(req["description"].as_str().unwrap_or(""), 512), "detail": req["detail"],
            "severity": req["severity"], "allowedDecisions": req["allowedDecisions"],
        }),
    };
    let allowed = wire != "deny";
    let approval = json!({
        "id": id,
        "urlPath": format!("/approval/{id}"),
        "createdAtMs": info.created_at,
        "expiresAtMs": info.expires_at,
        "presentation": presentation,
        "status": if allowed { "allowed" } else { "denied" },
        "resolvedAtMs": now(),
        "decision": wire,
        "reason": "user",
    });
    {
        let mut item = approval.clone();
        let agent = req["agentId"].as_str().filter(|a| !a.is_empty()).map(str::to_string);
        let mut src = json!({ "sessionKey": info.session_key });
        if let (Some(a), true) = (&agent, !info.session_key.is_empty()) {
            src["agentId"] = json!(a);
        }
        if !info.session_key.is_empty() {
            item["source"] = src;
        }
        item["resolver"] = json!({ "kind": "device" });
        let mut log = lk(&ctx.approval_log);
        log.push_front(item);
        log.truncate(HISTORY_MAX);
        if wire == "allow-always" && !info.session_key.is_empty() {
            lk(&ctx.approval_grants).push(json!({
                "approvalId": id,
                "sessionKey": info.session_key,
                "agentId": agent.unwrap_or_else(|| "main".into()),
                "tool": req["toolName"].as_str().unwrap_or(""),
                "createdAt": now(),
            }));
        }
    }
    Ok(json!({ "applied": true, "approval": approval }))
}

pub(crate) async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    match method {
        "approval.history" => Some(history(ctx, p)),
        "exec.approval.grants.list" => Some(grants_list(ctx).await),
        "exec.approval.grants.revoke" => Some(grants_revoke(ctx, p).await),
        _ => None,
    }
}

fn history(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let limit = p_u64(p, "limit").unwrap_or(50).clamp(1, 100) as usize;
    let kind = p_str(p, "kind");
    let log = lk(&ctx.approval_log);
    let items: Vec<Value> = log
        .iter()
        .filter(|a| kind.map(|k| a["presentation"]["kind"].as_str() == Some(k)).unwrap_or(true))
        .take(limit)
        .cloned()
        .collect();
    Ok(json!({ "items": items }))
}

/// The grant id is `<session key>|<engine grant key>`; the engine key is `tool|Risk|scope`.
async fn grants_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let recs: Vec<Value> = lk(&ctx.approval_grants).clone();
    let field = |r: &Value, k: &str| r[k].as_str().unwrap_or("").to_string();
    let mut keys: Vec<String> = recs.iter().map(|r| field(r, "sessionKey")).collect();
    keys.sort();
    keys.dedup();
    let mut grants: Vec<Value> = Vec::new();
    for sk in keys {
        let Ok(meta) = ctx.resolve_session(&sk, None, false).await else { continue };
        for gk in ctx.deps.engine.session_grants(&meta.id) {
            let tool = gk.split('|').next().unwrap_or("");
            let scope = gk.splitn(3, '|').nth(2).unwrap_or("");
            let rec = recs.iter().rev().find(|r| field(r, "sessionKey") == sk && field(r, "tool") == tool).or_else(|| recs.iter().rev().find(|r| field(r, "sessionKey") == sk));
            let Some(rec) = rec else { continue };
            let command = if scope.is_empty() { tool.to_string() } else { format!("{tool} {scope}") };
            grants.push(json!({
                "grantId": format!("{sk}|{gk}"),
                "mintedByApprovalId": field(rec, "approvalId"),
                "agentId": field(rec, "agentId"),
                "cronJobId": sk,
                "cronJobName": if meta.title.trim().is_empty() { Value::Null } else { json!(clip(&meta.title, 200)) },
                "command": clip(&command, 512),
                "cwd": meta.cwd.as_ref().map(|c| clip(&c.display().to_string(), 512)),
                "createdAtMs": rec["createdAt"],
                "expiresAtMs": Value::Null,
                "revokedAtMs": Value::Null,
                "revokedBy": Value::Null,
                "lastUsedAtMs": Value::Null,
                "useCount": 0,
            }));
        }
    }
    Ok(json!({ "grants": grants }))
}

async fn grants_revoke(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gid = p_str(p, "grantId").ok_or_else(|| RpcError::invalid("grantId required"))?;
    let Some((sk, gk)) = gid.split_once('|') else { return Ok(json!({ "outcome": "not-found" })) };
    let Ok(meta) = ctx.resolve_session(sk, None, false).await else { return Ok(json!({ "outcome": "not-found" })) };
    let removed = ctx.deps.engine.revoke_session_grant(&meta.id, gk);
    Ok(json!({ "outcome": if removed { "revoked" } else { "not-found" } }))
}

pub(crate) fn list(ctx: &Arc<UiCtx>, kind: &str) -> RpcResult {
    let g = lk(&ctx.approvals);
    let mut items: Vec<_> = g.values().filter(|a| a.kind.prefix() == kind).collect();
    items.sort_by_key(|a| a.created_at);
    Ok(Value::Array(items.into_iter().map(|a| a.payload.clone()).collect()))
}

pub(crate) fn exec_approvals_get(ctx: &Arc<UiCtx>) -> RpcResult {
    let aa = ctx.deps.engine.config().auto_approve;
    Ok(json!({
        "path": "",
        "exists": false,
        "hash": "",
        "file": { "version": 1 },
        "resolvedDefaults": {
            "security": if aa.yolo { "full" } else { "allowlist" },
            "ask": if aa.yolo { "off" } else { "on-miss" },
            "askFallback": "deny",
            "autoAllowSkills": false,
        },
    }))
}
