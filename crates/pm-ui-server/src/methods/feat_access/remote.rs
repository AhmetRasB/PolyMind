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

fn bad(message: String) -> RpcError {
    RpcError::invalid(message).with_detail_code(codes::BAD_REQUEST)
}

/// `k` when it is a string; a value of another type is refused by name (it is not silently treated as missing).
fn opt_str<'a>(p: &'a Value, k: &str) -> Result<Option<&'a str>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(_)) => Ok(p_str(p, k)),
        Some(_) => Err(bad(format!("{k} must be a string"))),
    }
}

fn opt_bool(p: &Value, k: &str) -> Result<Option<bool>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(bad(format!("{k} must be true or false"))),
    }
}

fn opt_count(p: &Value, k: &str) -> Result<Option<u64>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| bad(format!("{k} must be a whole number of at least 0"))),
    }
}

fn need<'a>(p: &'a Value, k: &str) -> Result<&'a str, RpcError> {
    opt_str(p, k)?.ok_or_else(|| bad(format!("{k} required")))
}

fn scope_of(p: &Value, default: Option<Scope>) -> Result<Scope, RpcError> {
    match opt_str(p, "scope")? {
        Some(s) => s.parse::<Scope>().map_err(|_| bad(format!("invalid scope: {s} (read, chat, approve or full)"))),
        None => default.ok_or_else(|| bad("scope required".into())),
    }
}

/// Only `approve` and `full` can answer approvals: below them the dangerous flag is never stored, so a later raise of the
/// scope cannot switch it on silently.
fn grant_for(scope: Scope, approve_dangerous: bool) -> DeviceGrant {
    DeviceGrant::new(scope, approve_dangerous && scope >= Scope::Approve)
}

/// Remote access ended for every phone (signed out, switched off, account deleted): their sessions on this server end
/// now and nothing they asked for can be allowed any more. The real service closes its tunnels as well.
async fn end_all_phones(ctx: &Arc<UiCtx>) {
    for c in crate::clients::list(&ctx.boot_id).into_iter().filter(|c| c.mode == "remote") {
        crate::clients::kick_device(&ctx.boot_id, &c.conn_id);
    }
    decline_confirmations_of(ctx, None).await;
}

/// A revoked phone (or a deleted account) takes its waiting desktop confirmations with it: they are declined, so a stolen
/// phone's request cannot be allowed after its access was removed. `None` = every phone.
async fn decline_confirmations_of(ctx: &Arc<UiCtx>, device_id: Option<&str>) {
    let ids: Vec<String> = crate::ctx::lk(&ctx.confirmations).values().filter(|c| device_id.is_none_or(|d| c.device_id == d)).map(|c| c.approval_id.clone()).collect();
    for id in ids {
        let _ = super::super::approvals::confirm(ctx, &id, false).await;
    }
}

/// `settings.set` with no field at all changes nothing (and tells nobody).
fn patch_is_empty(p: &RemoteSettingsPatch) -> bool {
    *p == RemoteSettingsPatch::default()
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
            // coded, and without the parser's text: it would repeat what was typed (an e-mail address)
            let req: SignInStart = serde_json::from_value(p.clone()).map_err(|_| bad("method (github or email) required; email must be a string, acceptTerms true or false".into()))?;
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
            end_all_phones(ctx).await;
            // signing out switches remote access off and ends the phone sessions
            for what in ["status", "devices", "audit", "pairing", "settings"] {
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
            if opt_bool(p, "confirm").ok().flatten() != Some(true) {
                return Err(RpcError::invalid("confirm: true required to delete the account").with_detail_code(codes::BAD_REQUEST));
            }
            r.account_delete().await?;
            end_all_phones(ctx).await;
            // the account takes its phones, the activity log and any open pairing offer with it
            for what in ["status", "devices", "audit", "pairing", "settings"] {
                changed(ctx, what);
            }
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.settings.get" => Ok(json!({ "settings": to_json(&r.settings().await?) })),
        "polymind.remote.settings.set" => {
            let patch: RemoteSettingsPatch = serde_json::from_value(p.clone()).map_err(|e| bad(format!("invalid settings: {e}")))?;
            if patch_is_empty(&patch) {
                return Ok(json!({ "settings": to_json(&r.settings().await?) }));
            }
            let switched_off = patch.enabled == Some(false);
            let s = r.update_settings(patch).await?;
            changed(ctx, "settings");
            changed(ctx, "status");
            if switched_off {
                end_all_phones(ctx).await;
                for what in ["devices", "audit", "pairing"] {
                    changed(ctx, what);
                }
            }
            Ok(json!({ "settings": to_json(&s) }))
        }
        "polymind.remote.devices.list" => Ok(json!({ "devices": to_json(&r.list_devices().await?) })),
        "polymind.remote.devices.revoke" => {
            let id = need(p, "id")?;
            r.revoke_device(id).await?;
            // the phone's live session on this server ends now, whichever service is behind it (the real link also
            // closes its tunnel; the demo service has none)
            crate::clients::kick_device(&ctx.boot_id, id);
            decline_confirmations_of(ctx, Some(id)).await;
            changed(ctx, "devices");
            changed(ctx, "audit");
            Ok(json!({ "ok": true }))
        }
        "polymind.remote.devices.setScope" => {
            let id = need(p, "id")?;
            let scope = scope_of(p, None)?;
            // the flag is only changed when it is given: choosing a scope never switches it on
            let flag = match opt_bool(p, "approveDangerous")? {
                Some(b) => b,
                None => r
                    .list_devices()
                    .await?
                    .into_iter()
                    .find(|d| d.id == id)
                    .map(|d| d.approve_dangerous)
                    .ok_or_else(|| RpcError::invalid("no such device").with_detail_code(codes::DEVICE_NOT_FOUND))?,
            };
            let d = r.set_device_grant(id, grant_for(scope, flag)).await?;
            if d.scope < Scope::Approve {
                // it may not answer approvals any more: what it asked for is declined
                decline_confirmations_of(ctx, Some(id)).await;
            }
            changed(ctx, "devices");
            changed(ctx, "audit");
            Ok(json!({ "device": to_json(&d) }))
        }
        "polymind.remote.devices.rename" => {
            let d = r.rename_device(need(p, "id")?, need(p, "name")?).await?;
            // the new name everywhere at once: the live session, the open "allow?" dialog and the list of screens
            crate::clients::rename_phone(&ctx.boot_id, &d.id, &d.name);
            super::super::approvals::rename_phone(ctx, &d.id, &d.name);
            crate::clients::broadcast_presence(ctx);
            changed(ctx, "devices");
            Ok(json!({ "device": to_json(&d) }))
        }
        "polymind.remote.pairing.start" => {
            let mode = match opt_str(p, "mode")? {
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
            let grant = grant_for(scope_of(p, Some(Scope::Chat))?, opt_bool(p, "approveDangerous")?.unwrap_or(false));
            let name = opt_str(p, "name")?.map(str::to_string);
            let d = r.pairing_approve(pair_id, grant, name).await?;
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
            let limit = opt_count(p, "limit")?.unwrap_or(50).clamp(1, 200) as usize;
            let before = opt_count(p, "before")?.map(|b| b.min(i64::MAX as u64) as i64);
            Ok(json!({ "entries": to_json(&r.audit_list(limit, before).await?) }))
        }
        "polymind.remote.pendingConfirmations" => Ok(json!({ "confirmations": super::super::approvals::pending_confirmations(ctx) })),
        "polymind.remote.confirmApproval" => {
            let id = need(p, "approvalId")?;
            let confirm = opt_bool(p, "confirm")?.ok_or_else(|| bad("confirm (true or false) required".into()))?;
            let out = super::super::approvals::confirm(ctx, id, confirm).await;
            changed(ctx, "audit");
            out
        }
        _ => Err(RpcError::unknown_method(method)),
    }
}
