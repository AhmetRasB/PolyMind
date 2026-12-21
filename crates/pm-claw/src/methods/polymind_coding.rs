//! `polymind.checkpoints.*`, `polymind.mode.*`, `polymind.compare.*`, `polymind.projects.*`: coding-agent features.
//!
//! Owned by one engineer; add methods here only. Advertise each in [`METHODS`] and handle it in
//! [`dispatch`]. Return `None` for methods that are not yours.

use std::sync::Arc;

use serde_json::Value;

use crate::ctx::ClawCtx;
use crate::wire::RpcResult;

pub const METHODS: &[&str] = &[];

pub async fn dispatch(_ctx: &Arc<ClawCtx>, method: &str, _p: &Value) -> Option<RpcResult> {
    match method {
        _ => None,
    }
}
