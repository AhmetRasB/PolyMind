//! `polymind.remote.*`: the Access page's view of remote access (phones). Thin layer over the [`RemoteControl`] trait.
//!
//! Every method here is on the never-remote list (`policy.rs`): the loopback principal only. A phone cannot pair another
//! phone, change a scope or confirm its own dangerous approval. Contract: docs/REMOTE_CONTRACTS.md section 3.
//! (The `RemoteControl` trait is object safe: `ctx.remote()` hands out an `Arc<dyn RemoteControl>`.)

use std::sync::Arc;

use pm_remote_proto::{DeviceGrant, Scope};
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::remote::{codes, emit_changed, PairMode, RemoteSettingsPatch, SignInStart};
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "polymind.remote.status",
    "polymind.remote.signIn.start",
    "polymind.remote.signIn.verify",
    "polymind.remote.signIn.poll",
    "polymind.remote.signIn.cancel",
    "polymind.remote.signOut",
    "polymind.remote.terms.accept",
    "polymind.remote.account.export",
    "polymind.remote.account.delete",
    "polymind.remote.settings.get",
    "polymind.remote.settings.set",
    "polymind.remote.devices.list",
    "polymind.remote.devices.revoke",
    "polymind.remote.devices.setScope",
    "polymind.remote.devices.rename",
    "polymind.remote.pairing.start",
    "polymind.remote.pairing.status",
    "polymind.remote.pairing.approve",
    "polymind.remote.pairing.deny",
    "polymind.remote.pairing.cancel",
    "polymind.remote.audit.list",
    "polymind.remote.pendingConfirmations",
    "polymind.remote.confirmApproval",
];

pub(crate) async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    if !METHODS.contains(&method) {
        return None;
    }
    Some(run(ctx, method, p).await)
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn need<'a>(p: &'a Value, k: &str) -> Result<&'a str, RpcError> {
    p_str(p, k).ok_or_else(|| RpcError::invalid(format!("{k} required")))
}

fn scope_of(p: &Value, default: Option<Scope>) -> Result<Scope, RpcError> {
    match p_str(p, "scope") {
        Some(s) => s.parse::<Scope>().map_err(|_| RpcError::invalid(format!("invalid scope: {s} (read, chat, approve or full)")).with_detail_code(codes::BAD_REQUEST)),
        None => default.ok_or_else(|| RpcError::invalid("scope required")),
    }
}

fn changed(ctx: &UiCtx, what: &str) {
    emit_changed(ctx, what, Value::Null);
}

async fn run(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> RpcResult {
    let remote = ctx.remote();
    let r = remote.as_ref();
    match method {
        "polymind.remote.status" => {
            let mut v = to_json(&r.status().await);
            v["pendingConfirmations"] = json!(crate::methods::pending_confirmation_count(ctx));
            Ok(v)
        }
        "polymind.remote.signIn.start" => {
            let req: SignInStart = serde_json::from_value(p.clone())?;
            let prompt = r.sign_in_start(req).await?;
            changed(ctx, "status");
            Ok(to_json(&prompt))
        }
        "polymind.remote.signIn.verify" => {
            r.sign_in_verify(need(p, "requestId")?, need(p, "code")?).await?;
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.signIn.poll" => {
            let poll = r.sign_in_poll(need(p, "requestId")?).await?;
            if poll.status == crate::remote::SignInState::Approved {
                changed(ctx, "status");
            }
            Ok(to_json(&poll))
        }
        "polymind.remote.signIn.cancel" => {
            r.sign_in_cancel(need(p, "requestId")?).await?;
            changed(ctx, "status");
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.signOut" => {
            r.sign_out().await?;
            // signing out switches remote access off and ends the phone sessions
            for what in ["status", "devices", "audit", "settings"] {
                changed(ctx, what);
            }
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.terms.accept" => {
            r.accept_terms().await?;
            changed(ctx, "status");
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.account.export" => Ok(json!({ "export": r.account_export().await? })),
        "polymind.remote.account.delete" => {
            if p_bool(p, "confirm") != Some(true) {
                return Err(RpcError::invalid("confirm: true required to delete the account").with_detail_code(codes::BAD_REQUEST));
            }
            r.account_delete().await?;
            // the account takes its phones, the activity log and any open pairing offer with it
            for what in ["status", "devices", "audit", "pairing", "settings"] {
                changed(ctx, what);
            }
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.settings.get" => Ok(json!({ "settings": to_json(&r.settings().await?) })),
        "polymind.remote.settings.set" => {
            let patch: RemoteSettingsPatch = serde_json::from_value(p.clone())?;
            let s = r.update_settings(patch).await?;
            changed(ctx, "settings");
            changed(ctx, "status");
            Ok(json!({ "settings": to_json(&s) }))
        }
        "polymind.remote.devices.list" => Ok(json!({ "devices": to_json(&r.list_devices().await?) })),
        "polymind.remote.devices.revoke" => {
            r.revoke_device(need(p, "id")?).await?;
            changed(ctx, "devices");
            changed(ctx, "audit");
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.devices.setScope" => {
            let id = need(p, "id")?;
            let scope = scope_of(p, None)?;
            // the flag is only changed when it is given: choosing a scope never switches it on
            let flag = match p_bool(p, "approveDangerous") {
                Some(b) => b,
                None => r
                    .list_devices()
                    .await?
                    .into_iter()
                    .find(|d| d.id == id)
                    .map(|d| d.approve_dangerous)
                    .ok_or_else(|| RpcError::invalid("no such device").with_detail_code(codes::DEVICE_NOT_FOUND))?,
            };
            let d = r.set_device_grant(id, DeviceGrant::new(scope, flag)).await?;
            changed(ctx, "devices");
            changed(ctx, "audit");
            Ok(json!({ "device": to_json(&d) }))
        }
        "polymind.remote.devices.rename" => {
            let d = r.rename_device(need(p, "id")?, need(p, "name")?).await?;
            changed(ctx, "devices");
            Ok(json!({ "device": to_json(&d) }))
        }
        "polymind.remote.pairing.start" => {
            let mode = match p_str(p, "mode") {
                None | Some("qr") => PairMode::Qr,
                Some("short_code") => PairMode::ShortCode,
                Some(m) => return Err(RpcError::invalid(format!("invalid mode: {m} (qr or short_code)")).with_detail_code(codes::BAD_REQUEST)),
            };
            let offer = r.pairing_start(mode).await?;
            changed(ctx, "pairing");
            Ok(json!({ "offer": to_json(&offer) }))
        }
        "polymind.remote.pairing.status" => Ok(json!({ "pairing": to_json(&r.pairing_status(need(p, "pairId")?).await?) })),
        "polymind.remote.pairing.approve" => {
            let pair_id = need(p, "pairId")?;
            let grant = DeviceGrant::new(scope_of(p, Some(Scope::Chat))?, p_bool(p, "approveDangerous").unwrap_or(false));
            let d = r.pairing_approve(pair_id, grant, p_str(p, "name").map(str::to_string)).await?;
            changed(ctx, "pairing");
            changed(ctx, "devices");
            changed(ctx, "audit");
            Ok(json!({ "device": to_json(&d) }))
        }
        "polymind.remote.pairing.deny" => {
            r.pairing_deny(need(p, "pairId")?).await?;
            changed(ctx, "pairing");
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.pairing.cancel" => {
            r.pairing_cancel(need(p, "pairId")?).await?;
            changed(ctx, "pairing");
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.audit.list" => {
            let limit = p_u64(p, "limit").unwrap_or(50).clamp(1, 200) as usize;
            let before = p.get("before").and_then(Value::as_i64);
            Ok(json!({ "entries": to_json(&r.audit_list(limit, before).await?) }))
        }
        "polymind.remote.pendingConfirmations" => Ok(json!({ "confirmations": super::super::approvals::pending_confirmations(ctx) })),
        "polymind.remote.confirmApproval" => {
            let id = need(p, "approvalId")?;
            let confirm = p_bool(p, "confirm").ok_or_else(|| RpcError::invalid("confirm (true or false) required"))?;
            let out = super::super::approvals::confirm(ctx, id, confirm).await;
            changed(ctx, "audit");
            out
        }
        _ => Err(RpcError::unknown_method(method)),
    }
}
