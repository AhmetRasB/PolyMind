//! Gateway methods answered with empty but schema-valid payloads.
//!
//! The UI calls these on page load. Without an answer every one of them shows a red
//! "unknown method" error, so each reply here carries the arrays and neutral fields the UI
//! reads (the shapes come from `apps/ui/packages/gateway-protocol/src/schema`).
//!
//! Writes that this server cannot persist (`themes.set`) are NOT
//! faked: they answer `UNAVAILABLE` with a plain message instead of pretending to save.

use serde_json::{json, Value};

use crate::wire::{now, p_u64, RpcError};

pub const METHODS: &[&str] = &[
    "mcp.authStatus",
    "users.background.get",
    "themes.list",
    "themes.set",
    "sessions.branches.list",
    "exec.approval.grants.list",
    "approval.history",
    "approval.get",
];

/// The default theme descriptor. Only the descriptor is sent: with an empty `themes` list the
/// UI falls back to its own built-in theme list and definitions.
fn default_theme() -> Value {
    json!({
        "id": "claw",
        "name": "Polymind",
        "description": "Default Polymind theme.",
        "source": "builtin",
        "modes": ["light", "dark"],
    })
}

/// Some(payload) for a method this module answers, None otherwise. Never panics on any params.
pub fn answer(method: &str, p: &Value) -> Option<Result<Value, RpcError>> {
    let v = match method {
        "mcp.authStatus" => Ok(json!({ "servers": [] })),
        "users.background.get" => Ok(json!({ "status": "ok", "asset": null, "preference": null })),
        "themes.list" => Ok(json!({
            "current": { "id": "claw", "mode": "system", "scope": "gateway", "overrides": {} },
            "theme": default_theme(),
            "themes": [],
        })),
        "themes.set" => Err(RpcError::unavailable(
            "Theme changes are not saved by this gateway yet.",
        )),
        "sessions.branches.list" => Ok(json!({ "branches": [] })),
        "exec.approval.grants.list" => Ok(json!({ "grants": [] })),
        "approval.history" => Ok(json!({ "items": [] })),
        // Pending approvals are looked up elsewhere; the UI treats APPROVAL_NOT_FOUND as
        // "this approval is no longer available".
        "approval.get" => Err(RpcError::invalid("approval not found").with_detail_code("APPROVAL_NOT_FOUND")),
        _ => return None,
    };
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_is_answered() {
        for m in METHODS {
            assert!(answer(m, &json!({})).is_some(), "{m} has no answer");
        }
        assert!(answer("nope.nothing", &json!({})).is_none());
    }

    #[test]
    fn odd_params_do_not_panic() {
        for params in [Value::Null, json!("text"), json!([1, 2]), json!(7), json!({ "cursor": "x", "agentId": 3 })] {
            for m in METHODS {
                let _ = answer(m, &params);
            }
        }
    }

    fn ok(m: &str) -> Value {
        answer(m, &json!({})).unwrap().unwrap()
    }

    #[test]
    fn key_arrays_exist() {
        assert!(ok("mcp.authStatus")["servers"].is_array());
        assert!(ok("themes.list")["themes"].is_array());
        assert_eq!(ok("themes.list")["theme"]["source"], "builtin");
        assert!(ok("sessions.branches.list")["branches"].is_array());
        assert!(ok("exec.approval.grants.list")["grants"].is_array());
        assert!(ok("approval.history")["items"].is_array());
    }

    #[test]
    fn approval_get_is_not_found_and_writes_are_unavailable() {
        let e = answer("approval.get", &json!({ "id": "x" })).unwrap().unwrap_err();
        assert_eq!(e.details.unwrap()["reason"], "APPROVAL_NOT_FOUND");
        assert_eq!(answer("themes.set", &json!({})).unwrap().unwrap_err().code, "UNAVAILABLE");
    }
}
