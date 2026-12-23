//! Change events after a method call that changed shared state, so every other window (and tab) updates without a
//! reload: standing grants (also dropped by a chat delete or reset), chat templates, worktrees and memories. Session changes already go out as `sessions.changed` from
//! the session methods themselves.
//!
//! The connection loop calls [`after_method`] once a method answered without error. Only local windows receive these
//! events (`policy::DEVICE_EVENTS` does not list them): their payloads may name local folders.

use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::now;

/// Standing ("Always allow") grants were added or revoked.
pub(crate) const GRANTS_CHANGED: &str = "polymind.grants.changed";
/// A chat template was saved, deleted or imported.
pub(crate) const TEMPLATES_CHANGED: &str = "polymind.templates.changed";
/// A worktree was created, removed or pruned.
pub(crate) const WORKTREES_CHANGED: &str = "polymind.worktrees.changed";

/// A memory was added, edited, removed, imported or switched on or off.
pub(crate) const MEMORY_CHANGED: &str = "polymind.memory.changed";

/// Every event this module sends (for the advertised event list).
#[cfg_attr(not(test), allow(dead_code))] // to be listed in `methods::EVENTS`
pub(crate) const EVENTS: [&str; 4] = [GRANTS_CHANGED, TEMPLATES_CHANGED, WORKTREES_CHANGED, MEMORY_CHANGED];

fn text(p: &Value, key: &str) -> Value {
    p.get(key).and_then(Value::as_str).map_or(Value::Null, |s| json!(s))
}

/// The change event a successful call of `method` with `params` causes, if any.
pub(crate) fn change_event(method: &str, params: &Value, payload: &Value) -> Option<(&'static str, Value)> {
    let ts = now();
    match method {
        "exec.approval.grants.revoke" => {
            // nothing changed when the grant was already gone
            (payload["outcome"] == "revoked").then(|| (GRANTS_CHANGED, json!({ "reason": "revoke", "grantId": text(params, "grantId"), "ts": ts })))
        }
        // the auto-approve panel's own revoke (one session's grant); nothing changed when it was already gone
        "polymind.autoApprove.revokeGrant" if payload["removed"] == true => {
            Some((GRANTS_CHANGED, json!({ "reason": "revoke", "sessionKey": text(params, "sessionKey"), "key": text(params, "key"), "ts": ts })))
        }
        "approval.resolve" if params["decision"] == "allow-always" && payload["applied"] == true => {
            Some((GRANTS_CHANGED, json!({ "reason": "grant", "approvalId": text(params, "id"), "ts": ts })))
        }
        // the computer confirmed a phone's "Always allow": the grant is made here, not by `approval.resolve`
        "polymind.remote.confirmApproval" if payload["applied"] == true && payload["approval"]["decision"] == "allow-always" => {
            Some((GRANTS_CHANGED, json!({ "reason": "grant", "approvalId": text(params, "approvalId"), "ts": ts })))
        }
        // deleting or clearing a chat drops its stored grants, so another window's grants list must re-read
        "sessions.delete" if payload["deleted"] == true => {
            Some((GRANTS_CHANGED, json!({ "reason": "session-delete", "sessionKey": text(payload, "key"), "ts": ts })))
        }
        "sessions.reset" => Some((GRANTS_CHANGED, json!({ "reason": "session-reset", "sessionKey": text(params, "key"), "ts": ts }))),
        "polymind.templates.save" | "polymind.templates.delete" | "polymind.templates.import" => {
            let reason = method.rsplit('.').next().unwrap_or("save");
            let id = payload.get("id").and_then(Value::as_str).map(|s| json!(s)).unwrap_or_else(|| text(params, "id"));
            Some((TEMPLATES_CHANGED, json!({ "reason": reason, "id": id, "ts": ts })))
        }
        "worktrees.create" | "worktrees.remove" | "worktrees.prune" => {
            let reason = method.rsplit('.').next().unwrap_or("create");
            Some((WORKTREES_CHANGED, json!({ "reason": reason, "projectId": text(params, "projectId"), "repoRoot": text(params, "repoRoot"), "ts": ts })))
        }
        // nothing changed when the memory was already gone, the list was empty or every imported line was refused
        "polymind.memory.forget" if payload["forgotten"] != true => None,
        "polymind.memory.clear" if payload["removed"].as_u64() == Some(0) => None,
        "polymind.memory.import" if payload["imported"].as_u64() == Some(0) => None,
        "polymind.memory.add" | "polymind.memory.update" | "polymind.memory.forget" | "polymind.memory.clear" | "polymind.memory.import" | "polymind.memory.setDisabled" | "polymind.memory.setScopeEnabled" => {
            let reason = method.rsplit('.').next().unwrap_or("update");
            Some((MEMORY_CHANGED, json!({ "reason": reason, "ts": ts })))
        }
        _ => None,
    }
}

/// Broadcast the change event of a successful call, if it has one.
pub(crate) fn after_method(ctx: &UiCtx, method: &str, params: &Value, payload: &Value) {
    if method == "polymind.remote.devices.rename" {
        // the phone's live sessions carry the new name from now on (approval cards, activity log, connected screens)
        if let (Some(id), Some(name)) = (payload["device"]["id"].as_str(), payload["device"]["name"].as_str()) {
            crate::clients::rename_phone(&ctx.boot_id, id, name);
        }
    }
    if let Some((event, body)) = change_event(method, params, payload) {
        ctx.emit_event(event, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_announce_themselves_and_reads_do_not() {
        let (e, p) = change_event("exec.approval.grants.revoke", &json!({ "grantId": "s|k" }), &json!({ "outcome": "revoked" })).unwrap();
        assert_eq!((e, p["reason"].as_str(), p["grantId"].as_str()), (GRANTS_CHANGED, Some("revoke"), Some("s|k")));
        assert!(change_event("exec.approval.grants.revoke", &json!({ "grantId": "s|k" }), &json!({ "outcome": "not-found" })).is_none());
        // S2-10: the auto-approve panel's revoke announces itself too
        let (e, p) = change_event("polymind.autoApprove.revokeGrant", &json!({ "sessionKey": "agent:main:x", "key": "shell:git" }), &json!({ "ok": true, "removed": true })).unwrap();
        assert_eq!((e, p["reason"].as_str(), p["key"].as_str(), p["sessionKey"].as_str()), (GRANTS_CHANGED, Some("revoke"), Some("shell:git"), Some("agent:main:x")));
        assert!(change_event("polymind.autoApprove.revokeGrant", &json!({ "key": "shell:git" }), &json!({ "ok": true, "removed": false })).is_none());
        let (e, _) = change_event("approval.resolve", &json!({ "id": "a1", "decision": "allow-always" }), &json!({ "applied": true })).unwrap();
        assert_eq!(e, GRANTS_CHANGED);
        assert!(change_event("approval.resolve", &json!({ "id": "a1", "decision": "allow-once" }), &json!({ "applied": true })).is_none());
        let (e, p) = change_event("polymind.templates.delete", &json!({ "id": "t1" }), &json!({ "ok": true })).unwrap();
        assert_eq!((e, p["reason"].as_str(), p["id"].as_str()), (TEMPLATES_CHANGED, Some("delete"), Some("t1")));
        let (_, p) = change_event("polymind.templates.save", &json!({ "name": "x" }), &json!({ "id": "new-id" })).unwrap();
        assert_eq!(p["id"], "new-id");
        let (e, p) = change_event("worktrees.remove", &json!({ "projectId": "p1", "path": "/x" }), &json!({})).unwrap();
        assert_eq!((e, p["reason"].as_str(), p["projectId"].as_str()), (WORKTREES_CHANGED, Some("remove"), Some("p1")));
        // S2-10: a chat delete or reset drops its grants, and the computer's confirmation of a phone's allow-always makes one
        let (e, p) = change_event("sessions.delete", &json!({ "key": "x" }), &json!({ "ok": true, "key": "agent:main:x", "deleted": true })).unwrap();
        assert_eq!((e, p["reason"].as_str(), p["sessionKey"].as_str()), (GRANTS_CHANGED, Some("session-delete"), Some("agent:main:x")));
        assert!(change_event("sessions.delete", &json!({ "key": "x" }), &json!({ "ok": true, "deleted": false })).is_none());
        assert_eq!(change_event("sessions.reset", &json!({ "key": "agent:main:x" }), &json!({ "ok": true })).unwrap().0, GRANTS_CHANGED);
        let confirmed = |d: &str| json!({ "applied": true, "approval": { "decision": d } });
        assert_eq!(change_event("polymind.remote.confirmApproval", &json!({ "approvalId": "a1", "confirm": true }), &confirmed("allow-always")).unwrap().1["approvalId"], "a1");
        assert!(change_event("polymind.remote.confirmApproval", &json!({ "approvalId": "a1", "confirm": true }), &confirmed("allow-once")).is_none());
        assert!(change_event("polymind.remote.confirmApproval", &json!({ "approvalId": "a1", "confirm": false }), &json!({ "declined": true })).is_none());
        for (m, changed, same) in [
            ("polymind.memory.forget", json!({ "forgotten": true }), json!({ "forgotten": false })),
            ("polymind.memory.clear", json!({ "removed": 2 }), json!({ "removed": 0 })),
            ("polymind.memory.import", json!({ "imported": 1 }), json!({ "imported": 0 })),
        ] {
            assert_eq!(change_event(m, &json!({}), &changed).unwrap().0, MEMORY_CHANGED, "{m}");
            assert!(change_event(m, &json!({}), &same).is_none(), "{m}");
        }
        assert_eq!(change_event("polymind.memory.add", &json!({}), &json!({ "memory": {} })).unwrap().1["reason"], "add");
        for read in ["polymind.memory.list", "polymind.memory.overview", "exec.approval.grants.list", "polymind.templates.list", "polymind.templates.used", "worktrees.list", "sessions.list"] {
            assert!(change_event(read, &json!({}), &json!({})).is_none(), "{read}");
        }
    }

    #[test]
    fn phones_do_not_receive_them() {
        let phone = crate::policy::Principal::device("d", "phone", pm_remote_proto::DeviceGrant::new(pm_remote_proto::Scope::Full, true));
        for e in EVENTS {
            assert!(!crate::policy::event_allowed(&phone, e), "{e}");
            assert!(crate::policy::event_allowed(&crate::policy::Principal::Local, e));
        }
    }
}
