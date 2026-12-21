//! `polymind.github.*`: optional GitHub sign-in (Device Flow). See `crate::github`.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &["polymind.github.status", "polymind.github.login.start", "polymind.github.login.cancel", "polymind.github.logout"];

const EV_CHANGED: &str = "polymind.github.changed";

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, _p: &Value) -> Option<RpcResult> {
    if !METHODS.contains(&method) {
        return None;
    }
    let Some(gh) = ctx.deps.extras.github.clone() else {
        return Some(Err(RpcError::unavailable("GitHub sign-in is not available in this build")));
    };
    Some(match method {
        "polymind.github.status" => Ok(gh.status().await),
        "polymind.github.login.start" => {
            let c = ctx.clone();
            match gh.start(move || c.emit_event(EV_CHANGED, json!({ "ts": now() }))).await {
                Ok(v) => {
                    ctx.emit_event(EV_CHANGED, json!({ "ts": now() }));
                    Ok(v)
                }
                Err(e) => Err(RpcError::unavailable(e)),
            }
        }
        "polymind.github.login.cancel" => {
            gh.cancel();
            ctx.emit_event(EV_CHANGED, json!({ "ts": now() }));
            Ok(json!({ "ok": true }))
        }
        _ => {
            gh.logout().await;
            ctx.emit_event(EV_CHANGED, json!({ "ts": now() }));
            Ok(json!({ "ok": true }))
        }
    })
}
