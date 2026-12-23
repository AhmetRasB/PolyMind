//! Approval methods: `approval.resolve`, `*.approval.list`, `exec.approvals.get`.

use std::collections::HashMap;
use std::sync::Arc;

use pm_remote_proto::Scope;
use pm_types::{PermissionDecision, SessionMeta};
use serde_json::{json, Value};

use crate::convert::{parse_key, MAIN_AGENT};
use crate::ctx::{lk, UiCtx};
use crate::gate::decision_from_wire;
use crate::policy::Principal;
use crate::remote::{codes, AuditRecord, ConfirmEnd, Confirmation};
use crate::translate::ApprovalKind;
use crate::wire::*;

// `approval.get` is answered here too; `empties::METHODS` advertises it.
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

/// A decision the request does not offer ("Always allow" of a dangerous action) is refused: the engine would run the
/// action once, but the history would record a permission nobody has. Deny is always possible.
fn check_offered(ctx: &UiCtx, info: &crate::translate::ApprovalInfo, wire: &str) -> Result<(), RpcError> {
    let offered = info.payload["request"]["allowedDecisions"].as_array();
    if wire == "deny" || offered.is_none_or(|o| o.iter().any(|d| d == wire)) {
        return Ok(());
    }
    let text = if crate::translate::prefers_turkish(ctx) { "Bu onay o yanıtı sunmuyor.".to_string() } else { format!("this approval does not offer {wire}") };
    Err(RpcError::invalid(text).with_detail_code("APPROVAL_DECISION_NOT_OFFERED"))
}

/// Who answered an approval (`resolver` of the history row).
enum Resolver<'a> {
    /// A window of this computer (the loopback principal).
    Local,
    /// A phone that may decide this approval by itself.
    Remote { device_id: &'a str, device_name: &'a str },
    /// A phone's decision that the user confirmed at the computer.
    RemoteConfirmed { device_id: &'a str, device_name: &'a str },
    /// Nobody: the phone that asked lost its access, so the request was refused without an answer.
    System,
}

impl Resolver<'_> {
    /// The history row's `resolver`. The approval history schema is closed (`kind` is device, channel, runtime or
    /// system, plus an optional `id` and `label`): an unknown kind or extra field made the UI drop the whole history
    /// after a phone answered. A phone is a `device` with its id and, when it has one, its name as `label` (S2-37).
    fn to_value(&self) -> Value {
        match self {
            Resolver::Local => json!({ "kind": "device" }),
            Resolver::System => json!({ "kind": "system" }),
            Resolver::Remote { device_id, device_name } | Resolver::RemoteConfirmed { device_id, device_name } if !device_id.is_empty() => {
                let mut v = json!({ "kind": "device", "id": device_id });
                // the schema wants a non-empty string; a name is at most 80 characters (the rename rule)
                let name: String = device_name.trim().chars().take(80).collect();
                if !name.is_empty() {
                    v["label"] = json!(name);
                }
                v
            }
            Resolver::Remote { .. } | Resolver::RemoteConfirmed { .. } => json!({ "kind": "device" }),
        }
    }
}

pub(crate) async fn resolve(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    resolve_as(ctx, &Principal::Local, p).await
}

/// `approval.resolve` for any caller. A device needs scope `approve` (checked by the policy before this runs); a
/// dangerous allow from a device without `approveDangerous` waits for the user at the computer instead of reaching the engine.
pub(crate) async fn resolve_as(ctx: &Arc<UiCtx>, principal: &Principal, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let wire = p_str(p, "decision").ok_or_else(|| RpcError::invalid("decision required"))?;
    decision_from_wire(wire, p_str(p, "note")).ok_or_else(|| RpcError::invalid(format!("invalid decision: {wire}")))?;
    let note = p_str(p, "note");
    let info = lk(&ctx.approvals).get(id).cloned();
    if let Some(info) = &info {
        check_offered(ctx, info, wire)?;
    }
    let Principal::Device { id: device_id, name: device_name, approve_dangerous, .. } = principal else {
        // the user answers at the computer: a phone confirmation waiting for this approval is moot. It is taken first
        // (the engine's own "resolved" event would close it without saying who answered).
        let waiting = lk(&ctx.confirmations).remove(id);
        let out = apply(ctx, id, wire, note, Resolver::Local).await;
        if let Some(c) = waiting {
            let event = match (&out, wire) {
                (Err(_), _) => CONFIRM_CLOSED,
                (Ok(_), "deny") => "approval_declined",
                (Ok(_), _) => "approval_confirmed",
            };
            audit(ctx, Some((&c.device_id, &c.device_name)), event, None, Some(id));
            emit_confirmation(ctx, id, ConfirmEnd::Closed.as_str(), None);
        }
        return out;
    };
    // the name the user gave the phone since it connected
    let renamed = crate::clients::phone_name(&ctx.boot_id, device_id);
    let device_name = renamed.as_deref().unwrap_or(device_name);
    let dangerous = info.is_some_and(|i| i.dangerous);
    if wire == "deny" || !dangerous || *approve_dangerous {
        let out = apply(ctx, id, wire, note, Resolver::Remote { device_id, device_name }).await;
        if out.is_ok() {
            // e.g. a phone denies what another phone asked the computer to confirm: that dialog is moot now
            close_confirmation(ctx, id, ConfirmEnd::Closed);
            audit(ctx, Some((device_id, device_name)), phone_answer_event(wire, dangerous), None, Some(id));
        }
        return out;
    }
    request_confirmation(ctx, device_id, device_name, id, wire, note)
}

/// What an approval asked for, as a reader in `turkish` (or English) sees it.
fn presentation(info: &crate::translate::ApprovalInfo, turkish: bool) -> Value {
    let payload = info.payload_in(turkish);
    let req = &payload["request"];
    match info.kind {
        ApprovalKind::Exec => json!({ "kind": "exec", "commandText": command_text(req), "allowedDecisions": req["allowedDecisions"], "agentId": req["agentId"] }),
        ApprovalKind::Plugin => {
            let severity = req["severity"].as_str().filter(|s| matches!(*s, "info" | "warning" | "critical")).unwrap_or("warning");
            let mut v = json!({
                "kind": "plugin", "title": clip(req["title"].as_str().unwrap_or(""), 80), "description": clip(req["description"].as_str().unwrap_or(""), 512),
                "severity": severity, "allowedDecisions": req["allowedDecisions"],
            });
            // optional in the schema, but never null or empty
            if let Some(d) = req["detail"].as_str().filter(|d| !d.trim().is_empty()) {
                v["detail"] = json!(d.chars().take(16_384).collect::<String>());
            }
            v
        }
    }
}

/// The one line of a command in the history. A council step is written as "[agent_write] <English sentence>", which the
/// Council page reads; its card has a title (and, in Turkish, the sentence) for people, so the history shows those.
fn command_text(req: &Value) -> Value {
    let step = req["toolName"].as_str().and_then(|t| req["command"].as_str()?.strip_prefix(&format!("[{t}] ")));
    let (Some(rest), Some(title)) = (step, req["title"].as_str()) else { return req["command"].clone() };
    let sentence = req["detail"].as_str().filter(|d| !d.trim().is_empty()).unwrap_or(rest);
    json!(format!("{title}: {sentence}"))
}

/// Where a stored row keeps its text for the other reader. Never sent: see [`row_for`].
const TURKISH: &str = "presentationTr";

/// A stored history row as the window that asks reads it.
fn row_for(row: &Value, turkish: bool) -> Value {
    let mut row = row.clone();
    if let Some(tr) = row.as_object_mut().and_then(|o| o.remove(TURKISH)).filter(|_| turkish) {
        row["presentation"] = tr;
    }
    row
}

/// The history row of an approval (`status`, `decision`, `reason` are set by the caller), as resolved now. It holds the
/// text in both languages; send it through [`row_for`].
fn snapshot(id: &str, info: &crate::translate::ApprovalInfo) -> Value {
    json!({
        "id": id,
        "urlPath": format!("/approval/{id}"),
        "createdAtMs": info.created_at,
        "expiresAtMs": info.expires_at,
        "presentation": presentation(info, false),
        TURKISH: presentation(info, true),
        "resolvedAtMs": now(),
    })
}

/// Already answered here? (the history row is written in the same locked step that claims the answer)
fn answered(ctx: &UiCtx, id: &str) -> bool {
    lk(&ctx.approval_log).iter().any(|a| a["id"].as_str() == Some(id))
}

/// Claim the answer of `id` and write its history row, in one locked step: the first answer wins, so a desktop
/// click and a phone tap (or a double click) that arrive together cannot both reach the engine.
fn claim(ctx: &UiCtx, id: &str, info: &crate::translate::ApprovalInfo, row: &Value, resolver: Value) -> bool {
    let mut item = row.clone();
    let req = &info.payload["request"];
    // the request names no chat when it belongs to none (a council run, a local install): then the row has no source,
    // a link to it would open a chat that does not exist
    if !req["sessionKey"].is_null() && !info.session_key.is_empty() {
        item["source"] = json!({ "sessionKey": info.session_key });
        if let Some(a) = req["agentId"].as_str().filter(|a| !a.is_empty()) {
            item["source"]["agentId"] = json!(a);
        }
    }
    item["resolver"] = resolver;
    let mut log = lk(&ctx.approval_log);
    if log.iter().any(|a| a["id"].as_str() == Some(id)) {
        return false;
    }
    log.push_front(item);
    log.truncate(HISTORY_MAX);
    true
}

/// Answer the engine's gate and write the history row (the former body of `resolve`).
async fn apply(ctx: &Arc<UiCtx>, id: &str, wire: &str, note: Option<&str>, resolver: Resolver<'_>) -> RpcResult {
    let decision = decision_from_wire(wire, note).ok_or_else(|| RpcError::invalid(format!("invalid decision: {wire}")))?;
    let Some(info) = lk(&ctx.approvals).get(id).cloned() else {
        // No record to show. The computer still answers an engine that is waiting; a phone never does, since
        // without the record it cannot be told whether the action is dangerous.
        if matches!(resolver, Resolver::Local) {
            ctx.deps.gate.respond(id, decision);
        }
        return Err(stale(id));
    };
    let allowed = wire != "deny";
    let mut approval = snapshot(id, &info);
    approval["status"] = json!(if allowed { "allowed" } else { "denied" });
    approval["decision"] = json!(wire);
    // a denied row of the closed history schema may say "user" or "no-route" (nobody could be asked)
    approval["reason"] = json!(if matches!(resolver, Resolver::System) { "no-route" } else { "user" });
    if !claim(ctx, id, &info, &approval, resolver.to_value()) {
        return Err(stale(id));
    }
    // Waiting at the gate: answered now. Not there yet: remembered for when the engine arrives.
    // "allow-always" grants are kept by the engine (and its store) once the gate answer reaches it.
    ctx.deps.gate.respond_or_remember(id, decision);
    Ok(json!({ "applied": true, "approval": row_for(&approval, crate::translate::prefers_turkish(ctx)) }))
}

/// An approval that ended without an answer from anyone (the gate's time ran out, or its run was stopped): write
/// its history row, `expired` / `timeout` or `cancelled` / `run-aborted`. Nothing when it was answered.
/// Returns why nobody answered (`timeout` or `run-aborted`), or `None` when someone did (their row is the record).
pub(crate) fn record_unanswered(ctx: &UiCtx, id: &str, info: &crate::translate::ApprovalInfo) -> Option<&'static str> {
    if answered(ctx, id) {
        return None;
    }
    let mut row = snapshot(id, info);
    let reason = unanswered_reason(now(), info.expires_at);
    row["status"] = json!(if reason == "timeout" { "expired" } else { "cancelled" });
    row["reason"] = json!(reason);
    claim(ctx, id, info, &row, json!({ "kind": "system" }));
    Some(reason)
}

/// The gate gives up at `expires_at` (a second of slack for the timer); before that, an unanswered request ended
/// because its run stopped.
fn unanswered_reason(now_ms: i64, expires_at: i64) -> &'static str {
    if now_ms + 1_000 >= expires_at {
        "timeout"
    } else {
        "run-aborted"
    }
}

// ------------------------------------------------------------------ desktop confirmation of phone decisions

/// Activity row: a phone's request ended without an answer to it (the chat was stopped, another phone answered, or the
/// phone lost its access).
const CONFIRM_CLOSED: &str = "approval_confirm_closed";

/// Activity row of a phone's answer that applied at once. A dangerous action the phone allowed without a confirmation at
/// the computer has its own event, so the owner can tell it from an ordinary answer (S2-186).
fn phone_answer_event(wire: &str, dangerous: bool) -> &'static str {
    if dangerous && wire != "deny" {
        "approval_dangerous_remote"
    } else {
        "approval_resolved_remote"
    }
}

fn audit(ctx: &UiCtx, device: Option<(&str, &str)>, event: &'static str, method: Option<&str>, approval_id: Option<&str>) {
    ctx.remote().record_audit(AuditRecord {
        device_id: device.map(|d| d.0.to_string()),
        device_name: device.map(|d| d.1.to_string()),
        event,
        method: method.map(str::to_string),
        approval_id: approval_id.map(str::to_string),
    });
}

fn emit_confirmation(ctx: &UiCtx, approval_id: &str, state: &str, confirmation: Option<Value>) {
    let mut p = json!({ "approvalId": approval_id, "state": state, "ts": now() });
    if let Some(c) = confirmation {
        p["confirmation"] = c;
    }
    ctx.emit_event("polymind.remote.confirmation", p);
}

/// The "pending" confirmation event, in English and Turkish: each window gets its own language (S2-144).
fn emit_pending(ctx: &UiCtx, approval_id: &str, en: Value, tr: Value) {
    let ts = now();
    let payload = json!({ "approvalId": approval_id, "state": "pending", "ts": ts, "confirmation": en });
    let other = json!({ "approvalId": approval_id, "state": "pending", "ts": ts, "confirmation": tr });
    let f = crate::hub::OutFrame::new("polymind.remote.confirmation", payload);
    ctx.emit(crate::translate::in_both(f, false, |p| *p = other));
}

/// The dialog's summary and detail of a dangerous approval, from the approval request as a reader in `turkish` (or
/// English) sees it: the title of a local install and the note on an edit that will fail follow that language.
fn confirmation_texts(info: &crate::translate::ApprovalInfo, turkish: bool) -> (String, Option<String>) {
    let payload = info.payload_in(turkish);
    let req = &payload["request"];
    let (summary, detail) = match info.kind {
        ApprovalKind::Exec => (req["command"].as_str().unwrap_or(""), req["detail"].as_str()),
        ApprovalKind::Plugin => (req["title"].as_str().unwrap_or(""), req["detail"].as_str()),
    };
    // Never an empty dialog: without a command or title the tool name is what the user can judge.
    let summary = if summary.trim().is_empty() { req["toolName"].as_str().unwrap_or("") } else { summary };
    let detail = detail.filter(|d| !d.trim().is_empty());
    (clip(summary, 500), detail.map(|d| d.chars().take(2000).collect()))
}

/// A confirmation as a reader in `turkish` (or English) sees it.
fn confirmation_value_from(info: &crate::translate::ApprovalInfo, c: &Confirmation, turkish: bool) -> Value {
    let mut v = c.to_value();
    let (summary, detail) = confirmation_texts(info, turkish);
    v["summary"] = json!(summary);
    v["detail"] = json!(detail.unwrap_or_default());
    v
}

fn needs_confirm(approval_id: &str, expires_ms: i64) -> RpcError {
    RpcError::new(codes::NEEDS_DESKTOP_CONFIRM, "waiting for confirmation on your computer")
        .with_details(json!({ "code": codes::NEEDS_DESKTOP_CONFIRM, "reason": codes::NEEDS_DESKTOP_CONFIRM, "approvalId": approval_id, "expiresAtMs": expires_ms }))
}

/// A phone wants to allow a dangerous approval it may not decide alone: park it, tell the desktop, answer the phone.
fn request_confirmation(ctx: &Arc<UiCtx>, device_id: &str, device_name: &str, id: &str, wire: &str, note: Option<&str>) -> RpcResult {
    let info = lk(&ctx.approvals).get(id).cloned().ok_or_else(|| stale(id))?;
    if answered(ctx, id) {
        // answered at the computer a moment ago (the engine has not reported it yet)
        return Err(stale(id));
    }
    if let Some(existing) = lk(&ctx.confirmations).get(id) {
        // a retry (or another phone) does not create a second dialog
        return Err(needs_confirm(id, existing.expires_ms));
    }
    let req = &info.payload["request"];
    // stored in English; each window gets the dialog text in its own language (see `confirmation_value`)
    let (summary, detail) = confirmation_texts(&info, false);
    let timeout = ctx.confirm_timeout_ms.load(std::sync::atomic::Ordering::SeqCst) as i64;
    let t = now();
    let c = Confirmation {
        approval_id: id.to_string(),
        kind: info.kind.prefix(),
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
        decision: wire.to_string(),
        note: note.map(str::to_string),
        summary,
        detail,
        cwd: req["cwd"].as_str().map(str::to_string),
        tool: req["toolName"].as_str().unwrap_or("").to_string(),
        agent_id: req["agentId"].as_str().unwrap_or("").to_string(),
        session_key: info.session_key.clone(),
        requested_ms: t,
        expires_ms: t + timeout,
    };
    let expires = c.expires_ms;
    let value = confirmation_value_from(&info, &c, false);
    let value_tr = confirmation_value_from(&info, &c, true);
    {
        let mut m = lk(&ctx.confirmations);
        if let Some(existing) = m.get(id) {
            return Err(needs_confirm(id, existing.expires_ms));
        }
        m.insert(id.to_string(), c);
    }
    audit(ctx, Some((device_id, device_name)), "approval_needs_confirm", None, Some(id));
    emit_pending(ctx, id, value, value_tr);
    let weak = Arc::downgrade(ctx);
    let approval_id = id.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(timeout.max(0) as u64)).await;
        let Some(ctx) = weak.upgrade() else { return };
        let c = {
            let mut m = lk(&ctx.confirmations);
            // only the confirmation this timer was started for (a later one for the same id has its own timer)
            if m.get(&approval_id).map(|c| c.requested_ms) != Some(t) {
                return;
            }
            let Some(c) = m.remove(&approval_id) else { return };
            c
        };
        // no answer at the computer: deny (remembered when the engine has not reached the gate yet), with a history
        // row "expired". Skipped when the approval was answered some other way in the meantime.
        let deny = PermissionDecision::Deny { reason: Some("no confirmation at the computer".into()) };
        let info = lk(&ctx.approvals).get(&approval_id).cloned();
        match info {
            Some(info) => {
                let mut row = snapshot(&approval_id, &info);
                row["status"] = json!("expired");
                row["reason"] = json!("timeout");
                if claim(&ctx, &approval_id, &info, &row, json!({ "kind": "system" })) {
                    ctx.deps.gate.respond_or_remember(&approval_id, deny);
                }
            }
            None => {
                ctx.deps.gate.respond(&approval_id, deny);
            }
        }
        audit(&ctx, Some((&c.device_id, &c.device_name)), "approval_confirm_expired", None, Some(&approval_id));
        emit_confirmation(&ctx, &approval_id, ConfirmEnd::Expired.as_str(), None);
    });
    Err(needs_confirm(id, expires))
}

/// Drop the confirmation of `id` (if any), write how the phone's request ended and tell the desktop UI. For an approval
/// that ended without the user answering the phone's request (see [`resolve_as`] and [`confirm`] for those).
pub(crate) fn close_confirmation(ctx: &UiCtx, id: &str, end: ConfirmEnd) -> Option<Confirmation> {
    let c = lk(&ctx.confirmations).remove(id)?;
    audit(ctx, Some((&c.device_id, &c.device_name)), CONFIRM_CLOSED, None, Some(id));
    emit_confirmation(ctx, id, end.as_str(), None);
    Some(c)
}

/// A phone was renamed: its waiting confirmations name it anew, in every open dialog.
pub(crate) fn rename_phone(ctx: &UiCtx, device_id: &str, name: &str) {
    let renamed: Vec<Confirmation> = lk(&ctx.confirmations)
        .values_mut()
        .filter(|c| c.device_id == device_id && c.device_name != name)
        .map(|c| {
            c.device_name = name.to_string();
            c.clone()
        })
        .collect();
    for c in renamed {
        let Some(info) = lk(&ctx.approvals).get(&c.approval_id).cloned() else { continue };
        emit_pending(ctx, &c.approval_id, confirmation_value_from(&info, &c, false), confirmation_value_from(&info, &c, true));
    }
}

/// May this phone still have a dangerous action allowed? Not when it was removed, may no longer answer approvals, or
/// remote access was switched off (or signed out) by the service itself since it asked.
async fn phone_may_ask(ctx: &UiCtx, device_id: &str) -> bool {
    let remote = ctx.remote();
    if remote.device_revoked(device_id) || remote.live_grant(device_id).is_some_and(|g| g.scope < Scope::Approve) {
        return false;
    }
    let st = remote.status().await;
    !st.available || (st.signed_in && st.enabled)
}

pub(crate) fn pending_confirmation_count(ctx: &UiCtx) -> usize {
    lk(&ctx.confirmations).len()
}

/// The waiting confirmations, oldest first, in the language of the window that asks.
pub(crate) fn pending_confirmations(ctx: &UiCtx) -> Vec<Value> {
    let mut v: Vec<Confirmation> = lk(&ctx.confirmations).values().cloned().collect();
    v.sort_by_key(|c| c.requested_ms);
    let tr = crate::translate::prefers_turkish(ctx);
    let approvals = lk(&ctx.approvals);
    v.iter()
        .map(|c| match approvals.get(&c.approval_id) {
            Some(info) => confirmation_value_from(info, c, tr),
            None => c.to_value(),
        })
        .collect()
}

/// The phone behind a waiting request (already taken off the list) may not have it allowed any more: the action is denied
/// and every record says that the request was closed, not that the user declined it.
async fn refuse_for_lost_access(ctx: &Arc<UiCtx>, c: &Confirmation) {
    let id = c.approval_id.as_str();
    let _ = apply(ctx, id, "deny", Some("the phone no longer has access"), Resolver::System).await;
    audit(ctx, Some((&c.device_id, &c.device_name)), CONFIRM_CLOSED, None, Some(id));
    emit_confirmation(ctx, id, ConfirmEnd::Closed.as_str(), None);
}

/// A phone lost its access (`None`: all of them): what it asked for is refused, so it cannot be allowed afterwards.
pub(crate) async fn refuse_requests_of(ctx: &Arc<UiCtx>, device_id: Option<&str>) {
    let gone: Vec<Confirmation> = {
        let mut m = lk(&ctx.confirmations);
        let ids: Vec<String> = m.values().filter(|c| device_id.is_none_or(|d| c.device_id == d)).map(|c| c.approval_id.clone()).collect();
        ids.iter().filter_map(|id| m.remove(id)).collect()
    };
    for c in &gone {
        refuse_for_lost_access(ctx, c).await;
    }
}

/// `polymind.remote.confirmApproval` (local principal only): the user at the computer answers a phone's dangerous allow.
pub(crate) async fn confirm(ctx: &Arc<UiCtx>, id: &str, confirm: bool) -> RpcResult {
    let not_waiting = || RpcError::invalid("no phone confirmation is waiting for this approval").with_detail_code("REMOTE_CONFIRMATION_NOT_FOUND");
    let Some(c) = lk(&ctx.confirmations).remove(id) else {
        return Err(not_waiting());
    };
    let who = Some((c.device_id.as_str(), c.device_name.as_str()));
    if !confirm {
        let r = apply(ctx, id, "deny", Some("declined on the computer"), Resolver::Local).await;
        audit(ctx, who, "approval_declined", None, Some(id));
        emit_confirmation(ctx, id, ConfirmEnd::Declined.as_str(), None);
        return r.map(|_| json!({ "declined": true }));
    }
    if !phone_may_ask(ctx, &c.device_id).await {
        refuse_for_lost_access(ctx, &c).await;
        return Err(not_waiting());
    }
    let r = apply(ctx, id, &c.decision, c.note.as_deref(), Resolver::RemoteConfirmed { device_id: &c.device_id, device_name: &c.device_name }).await;
    if r.is_ok() {
        audit(ctx, who, "approval_confirmed", None, Some(id));
        emit_confirmation(ctx, id, ConfirmEnd::Confirmed.as_str(), None);
    } else {
        // the approval is gone (answered or expired meanwhile)
        audit(ctx, who, CONFIRM_CLOSED, None, Some(id));
        emit_confirmation(ctx, id, ConfirmEnd::Closed.as_str(), None);
    }
    r
}

pub(crate) async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    match method {
        "approval.history" => Some(history(ctx, p)),
        "approval.get" => Some(get(ctx, p)),
        "exec.approval.grants.list" => Some(grants_list(ctx).await),
        "exec.approval.grants.revoke" => Some(grants_revoke(ctx, p).await),
        _ => None,
    }
}

/// `approval.get`: one approval, waiting or already answered. With `includeReviewEvidence` a waiting edit also carries its
/// whole diff (the card shows at most 16 KB of it).
fn get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let tr = crate::translate::prefers_turkish(ctx);
    // answered first: for a moment after the answer the engine still lists the request
    if let Some(row) = lk(&ctx.approval_log).iter().find(|a| a["id"].as_str() == Some(id)) {
        return Ok(json!({ "approval": row_for(row, tr) }));
    }
    let info = lk(&ctx.approvals).get(id).cloned().ok_or_else(|| stale(id))?;
    let mut approval = row_for(&snapshot(id, &info), tr);
    if let Some(o) = approval.as_object_mut() {
        o.remove("resolvedAtMs");
    }
    approval["status"] = json!("pending");
    let diff = info.full_diff.as_deref().filter(|d| !d.trim().is_empty());
    if diff.is_some() && info.kind == ApprovalKind::Plugin {
        approval["presentation"]["hasReviewEvidence"] = json!(true);
    }
    let mut out = json!({ "approval": approval, "canDecide": true });
    if let (Some(d), true) = (diff, p_bool(p, "includeReviewEvidence") == Some(true)) {
        out["reviewEvidence"] = json!(d);
    }
    Ok(out)
}

/// `approval.history`: newest first, `limit` rows (1-100, default 50) per page. `nextCursor` is the id of the last row
/// of the page; the next page starts after it (an id that is gone gives an empty page, not the first page again).
fn history(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let limit = p_u64(p, "limit").unwrap_or(50).clamp(1, 100) as usize;
    let kind = p_str(p, "kind");
    let cursor = p_str(p, "cursor");
    let tr = crate::translate::prefers_turkish(ctx);
    let log = lk(&ctx.approval_log);
    let all: Vec<&Value> = log.iter().filter(|a| kind.map(|k| a["presentation"]["kind"].as_str() == Some(k)).unwrap_or(true)).collect();
    let start = match cursor {
        None => 0,
        Some(c) => match all.iter().position(|a| a["id"].as_str() == Some(c)) {
            Some(i) => i + 1,
            None => all.len(),
        },
    };
    let page: Vec<Value> = all.iter().skip(start).take(limit).map(|v| row_for(v, tr)).collect();
    let mut out = json!({ "items": page });
    if start + limit < all.len() {
        if let Some(last) = out["items"].as_array().and_then(|a| a.last()).and_then(|a| a["id"].as_str()).map(str::to_string) {
            out["nextCursor"] = json!(last);
        }
    }
    Ok(out)
}

/// The standing grants ("Always allow") of every session, from the engine (which keeps them in the store, so they
/// survive a restart). The grant id is `<session key>|<engine grant key>`; the engine key is `tool|Risk|scope`.
async fn grants_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let mut grants: Vec<Value> = Vec::new();
    let mut sessions: HashMap<String, Option<(String, SessionMeta)>> = HashMap::new();
    for g in ctx.deps.engine.standing_grants().await {
        if !sessions.contains_key(&g.session_id) {
            let found = match ctx.deps.store.get_session(&g.session_id).await {
                Ok(Some(meta)) => Some((ctx.key_for_id(&g.session_id).await, meta)),
                _ => None,
            };
            sessions.insert(g.session_id.clone(), found);
        }
        // a grant of a session that no longer exists is not listed (deleting the session drops its stored grants)
        let Some(Some((sk, meta))) = sessions.get(&g.session_id) else { continue };
        let mut parts = g.grant_key.splitn(3, '|');
        let tool = parts.next().unwrap_or("");
        let scope = parts.nth(1).unwrap_or("");
        let command = if scope.is_empty() { tool.to_string() } else { format!("{tool} {scope}") };
        let (uses, last_used) = ctx.deps.engine.grant_usage(&g.session_id, &g.grant_key).await;
        grants.push(json!({
            "grantId": format!("{sk}|{}", g.grant_key),
            "mintedByApprovalId": g.approval_id.clone().unwrap_or_default(),
            "agentId": parse_key(sk).agent.unwrap_or_else(|| MAIN_AGENT.into()),
            "cronJobId": sk,
            "cronJobName": if meta.title.trim().is_empty() { Value::Null } else { json!(clip(&meta.title, 200)) },
            "command": clip(&command, 512),
            "cwd": meta.cwd.as_ref().map(|c| clip(&c.display().to_string(), 512)),
            "createdAtMs": g.created_at,
            "expiresAtMs": Value::Null,
            "revokedAtMs": Value::Null,
            "revokedBy": Value::Null,
            "lastUsedAtMs": last_used,
            "useCount": uses,
        }));
    }
    Ok(json!({ "grants": grants }))
}

async fn grants_revoke(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gid = p_str(p, "grantId").ok_or_else(|| RpcError::invalid("grantId required"))?;
    let Some((sk, gk)) = gid.split_once('|') else { return Ok(json!({ "outcome": "not-found" })) };
    let Ok(meta) = ctx.resolve_session(sk, None, false).await else { return Ok(json!({ "outcome": "not-found" })) };
    let removed = ctx.deps.engine.revoke_session_grant(&meta.id, gk).await;
    Ok(json!({ "outcome": if removed { "revoked" } else { "not-found" } }))
}

pub(crate) fn list(ctx: &Arc<UiCtx>, kind: &str) -> RpcResult {
    let g = lk(&ctx.approvals);
    let mut items: Vec<_> = g.values().filter(|a| a.kind.prefix() == kind).collect();
    items.sort_by_key(|a| a.created_at);
    let tr = crate::translate::prefers_turkish(ctx);
    // the whole request in the reader's language (warning line, install title, note on an edit that will fail): a
    // phone in Turkish gets Turkish while the computer shows English (S2-144)
    Ok(Value::Array(items.into_iter().map(|a| a.payload_in(tr)).collect()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unanswered_card_says_whether_the_run_stopped_or_the_time_ran_out() {
        assert_eq!(unanswered_reason(10_000, 300_000), "run-aborted");
        assert_eq!(unanswered_reason(299_500, 300_000), "timeout");
        assert_eq!(unanswered_reason(400_000, 300_000), "timeout");
    }

    #[test]
    fn a_phone_resolver_fits_the_history_schema() {
        let r = Resolver::Remote { device_id: "dev-1", device_name: "Phone" }.to_value();
        assert_eq!(r, json!({ "kind": "device", "id": "dev-1", "label": "Phone" }));
        let c = Resolver::RemoteConfirmed { device_id: "dev-1", device_name: "Phone" }.to_value();
        assert_eq!(c, json!({ "kind": "device", "id": "dev-1", "label": "Phone" }));
        assert_eq!(Resolver::Local.to_value(), json!({ "kind": "device" }));
    }

    #[test]
    fn the_history_names_the_phone_that_answered() {
        // S2-37: the name is the label; a blank name sends no label (the schema wants a non-empty string)
        let r = Resolver::Remote { device_id: "dev-1", device_name: "  " }.to_value();
        assert_eq!(r, json!({ "kind": "device", "id": "dev-1" }));
        let long = "ş".repeat(120);
        let r = Resolver::Remote { device_id: "dev-1", device_name: &long }.to_value();
        assert_eq!(r["label"].as_str().unwrap().chars().count(), 80);
        let r = Resolver::Remote { device_id: "", device_name: "Phone" }.to_value();
        assert_eq!(r, json!({ "kind": "device" }));
    }

    fn info(kind: ApprovalKind, en: Value, tr: Value) -> crate::translate::ApprovalInfo {
        crate::translate::ApprovalInfo {
            id: "a1".into(),
            kind,
            payload: en,
            engine_run_id: String::new(),
            session_key: String::new(),
            created_at: 0,
            expires_at: 0,
            full_diff: None,
            dangerous: true,
            turkish: false,
            payload_other: tr,
        }
    }

    #[test]
    fn the_history_row_follows_the_reader() {
        let command = "[agent_write] A will get WRITE access to folder /p";
        let en = json!({ "request": { "command": command, "toolName": "agent_write", "title": "Council: let an agent edit files", "allowedDecisions": ["deny"] } });
        let mut tr = en.clone();
        tr["request"]["title"] = json!("Konsey: izin ver");
        tr["request"]["detail"] = json!("A, /p klasöründe YAZMA izni alacak");
        let stored = snapshot("a1", &info(ApprovalKind::Exec, en, tr));
        let (e, t) = (row_for(&stored, false), row_for(&stored, true));
        assert_eq!(e["presentation"]["commandText"], "Council: let an agent edit files: A will get WRITE access to folder /p");
        assert_eq!(t["presentation"]["commandText"], "Konsey: izin ver: A, /p klasöründe YAZMA izni alacak");
        // the history schema is closed: the second text is never sent
        assert!(e.get(TURKISH).is_none() && t.get(TURKISH).is_none());

        // an ordinary command, and an install whose card has a title, keep the command that ran
        for req in [json!({ "command": "ls", "toolName": "bash" }), json!({ "command": "brew install x", "toolName": "local_install", "title": "Install x" })] {
            let p = json!({ "request": req });
            assert_eq!(row_for(&snapshot("a1", &info(ApprovalKind::Exec, p.clone(), p.clone())), true)["presentation"]["commandText"], req["command"]);
        }
    }

    #[test]
    fn the_confirmation_text_follows_the_reader() {
        // S2-144: the note on an edit that will fail, and an install title, are in the reader's language
        let en = json!({ "request": { "command": "edit_file a.txt", "detail": "Text to replace: x", "toolName": "edit_file" } });
        let tr = json!({ "request": { "command": "edit_file a.txt", "detail": "Değiştirilecek metin: x", "toolName": "edit_file" } });
        let i = info(ApprovalKind::Exec, en, tr);
        assert_eq!(confirmation_texts(&i, false), ("edit_file a.txt".to_string(), Some("Text to replace: x".to_string())));
        assert_eq!(confirmation_texts(&i, true), ("edit_file a.txt".to_string(), Some("Değiştirilecek metin: x".to_string())));

        let en = json!({ "request": { "title": "Install Ollama", "detail": "  ", "toolName": "local_install" } });
        let tr = json!({ "request": { "title": "Ollama kurulumu", "detail": "", "toolName": "local_install" } });
        let i = info(ApprovalKind::Plugin, en, tr);
        assert_eq!(confirmation_texts(&i, true), ("Ollama kurulumu".to_string(), None));
        assert_eq!(confirmation_texts(&i, false), ("Install Ollama".to_string(), None));

        // never an empty dialog
        let bare = json!({ "request": { "command": "", "toolName": "shell" } });
        let i = info(ApprovalKind::Exec, bare.clone(), bare);
        assert_eq!(confirmation_texts(&i, true).0, "shell");
    }
}
