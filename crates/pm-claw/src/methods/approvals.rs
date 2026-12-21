//! Approval methods: `approval.resolve`, `*.approval.list`, `exec.approvals.get`.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::{lk, ClawCtx};
use crate::gate::decision_from_wire;
use crate::translate::ApprovalKind;
use crate::wire::*;

fn stale(id: &str) -> RpcError {
    RpcError::invalid(format!("unknown or expired approval id: {id}")).with_details(json!({ "reason": "APPROVAL_NOT_FOUND", "code": "APPROVAL_NOT_FOUND" }))
}

pub(crate) async fn resolve(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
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
            "kind": "plugin", "title": req["title"], "description": req["description"], "detail": req["detail"],
            "severity": req["severity"], "allowedDecisions": req["allowedDecisions"],
        }),
    };
    let allowed = wire != "deny";
    Ok(json!({
        "applied": true,
        "approval": {
            "id": id,
            "urlPath": format!("/approval/{id}"),
            "createdAtMs": info.created_at,
            "expiresAtMs": info.expires_at,
            "presentation": presentation,
            "status": if allowed { "allowed" } else { "denied" },
            "resolvedAtMs": now(),
            "decision": wire,
            "reason": "user",
        }
    }))
}

pub(crate) fn list(ctx: &Arc<ClawCtx>, kind: &str) -> RpcResult {
    let g = lk(&ctx.approvals);
    let mut items: Vec<_> = g.values().filter(|a| a.kind.prefix() == kind).collect();
    items.sort_by_key(|a| a.created_at);
    Ok(Value::Array(items.into_iter().map(|a| a.payload.clone()).collect()))
}

pub(crate) fn exec_approvals_get(ctx: &Arc<ClawCtx>) -> RpcResult {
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
