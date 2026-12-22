//! Sending messages into the engine, run adoption by idempotency key, queueing and aborting.

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use pm_engine::{ImageInput, SendArgs};
use pm_types::*;
use serde_json::{json, Value};

use crate::ctx::{lk, UiCtx, QueuedSend};
use crate::wire::{p_str, RpcError};

/// Result of [`send_message`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendStatus {
    Started,
    InFlight,
    Done,
}

impl SendStatus {
    pub fn wire(self) -> &'static str {
        match self {
            SendStatus::Started => "started",
            SendStatus::InFlight => "in_flight",
            SendStatus::Done => "ok",
        }
    }
}

pub(crate) struct SendRequest {
    /// `chat.send.idempotencyKey` = the OpenClaw run id.
    pub run_id: String,
    pub message: String,
    pub attachments: Vec<Value>,
    pub queue_mode: Option<String>,
    pub require_idle: bool,
    pub mentions: Vec<String>,
}

fn decode_b64(s: &str) -> Option<Vec<u8>> {
    let raw = match s.strip_prefix("data:") {
        Some(rest) => rest.split_once(',').map(|(_, d)| d).unwrap_or(rest),
        None => s,
    };
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(compact.as_bytes()))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(compact.as_bytes()))
        .ok()
}

fn mime_of(att: &Value, content: &str) -> String {
    if let Some(m) = p_str(att, "mimeType") {
        return m.to_string();
    }
    if let Some(rest) = content.strip_prefix("data:") {
        if let Some((m, _)) = rest.split_once([';', ',']) {
            return m.to_string();
        }
    }
    "application/octet-stream".into()
}

fn safe_name(n: &str) -> String {
    let base = n.rsplit(['/', '\\']).next().unwrap_or(n);
    let s: String = base.chars().map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c }).collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "attachment".into()
    } else {
        s
    }
}

/// Images become inline `ImageInput`s; every other file is written to a temp dir and passed as a path.
pub(crate) async fn build_attachments(atts: &[Value]) -> Result<(Vec<ImageInput>, Vec<String>), RpcError> {
    let mut images = Vec::new();
    let mut files = Vec::new();
    for a in atts {
        let content = match a.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Object(o)) => o.get("data").or_else(|| o.get("base64")).and_then(Value::as_str).unwrap_or_default().to_string(),
            _ => continue,
        };
        if content.is_empty() {
            continue;
        }
        let mime = mime_of(a, &content);
        let bytes = decode_b64(&content).ok_or_else(|| RpcError::invalid("attachment content is not valid base64"))?;
        if mime.starts_with("image/") {
            images.push(ImageInput { media_type: mime, data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes) });
        } else {
            let name = safe_name(p_str(a, "fileName").unwrap_or("attachment"));
            let dir: PathBuf = std::env::temp_dir().join("polymind-ui").join(new_id());
            let path = dir.join(name);
            let p2 = path.clone();
            tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                std::fs::create_dir_all(p2.parent().unwrap_or(&p2))?;
                std::fs::write(&p2, bytes)
            })
            .await
            .map_err(|e| RpcError::invalid(e.to_string()))?
            .map_err(|e| RpcError::invalid(format!("could not store attachment: {e}")))?;
            files.push(path.display().to_string());
        }
    }
    Ok((images, files))
}

fn is_busy(ctx: &UiCtx, session_id: &str) -> bool {
    ctx.deps.engine.active_runs().iter().any(|(_, s)| s == session_id) || !ctx.active_runs_of(session_id).is_empty()
}

/// Start (or queue) a run for `session`. When `hold` is set, frames of the run are held back until
/// the caller released them (after the `res` frame was written).
pub(crate) async fn send_message(ctx: &Arc<UiCtx>, session: &SessionMeta, req: SendRequest, hold: bool) -> Result<SendStatus, RpcError> {
    if ctx.run_active(&req.run_id) {
        return Ok(SendStatus::InFlight);
    }
    if lk(&ctx.queue).get(&session.id).is_some_and(|q| q.iter().any(|x| x.run_id == req.run_id)) {
        return Ok(SendStatus::InFlight);
    }
    if ctx.run_known_done(&req.run_id) {
        return Ok(SendStatus::Done);
    }
    let mut text = req.message.clone();
    if !req.mentions.is_empty() {
        let prefix: Vec<String> = req.mentions.iter().map(|m| format!("@{}", m.trim_start_matches('@'))).collect();
        if !text.trim_start().starts_with('@') {
            text = format!("{} {}", prefix.join(" "), text);
        }
    }
    let (images, files) = build_attachments(&req.attachments).await?;
    if text.trim().is_empty() && images.is_empty() && files.is_empty() {
        return Err(RpcError::invalid("message is empty"));
    }
    let mut args = SendArgs::text(session.id.clone(), text.clone());
    args.images = images;
    args.attachments = files;

    let mode = req.queue_mode.as_deref().unwrap_or("followup");
    if is_busy(ctx, &session.id) {
        if req.require_idle {
            return Err(RpcError::invalid("session busy").with_details(json!({ "reason": "session_active", "code": "session_active" })));
        }
        if mode == "interrupt" {
            ctx.deps.engine.cancel_session(&session.id);
            ctx.deps.gate.cancel_all_for_session(&session.id);
        }
        lk(&ctx.queue).entry(session.id.clone()).or_default().push_back(QueuedSend { run_id: req.run_id.clone(), args, text });
        // The run may have finished (and drained an empty queue) between the busy check and the push: nothing would
        // start this message until the next run of the session ends, so start it now.
        if !is_busy(ctx, &session.id) {
            drain_queue(ctx, &session.id).await;
        }
        return Ok(SendStatus::Started);
    }
    dispatch(ctx, &session.id, req.run_id.clone(), args, hold).await?;
    Ok(SendStatus::Started)
}

async fn dispatch(ctx: &Arc<UiCtx>, session_id: &str, run_id: String, args: SendArgs, hold: bool) -> Result<(), RpcError> {
    if hold {
        ctx.hold(&run_id);
    }
    lk(&ctx.pending).entry(session_id.to_string()).or_default().push_back(run_id.clone());
    match ctx.deps.engine.send(args).await {
        Ok(_engine_run) => Ok(()),
        Err(e) => {
            if let Some(q) = lk(&ctx.pending).get_mut(session_id) {
                q.retain(|k| k != &run_id);
            }
            if hold {
                ctx.release_hold(&run_id);
            }
            Err(e.into())
        }
    }
}

/// Called when a top-level run ended: start the next queued message of that session. A queued message that cannot
/// start is reported as failed and the next one is tried, so one bad message does not strand the rest of the queue.
pub(crate) async fn drain_queue(ctx: &Arc<UiCtx>, session_id: &str) {
    loop {
        // a run already going (started by a concurrent drain) drains the queue itself when it ends
        if is_busy(ctx, session_id) {
            return;
        }
        let next = {
            let mut queue = lk(&ctx.queue);
            let q = queue.get_mut(session_id).and_then(|q| q.pop_front());
            if queue.get(session_id).is_some_and(|q| q.is_empty()) {
                queue.remove(session_id);
            }
            q
        };
        let Some(q) = next else { return };
        match dispatch(ctx, session_id, q.run_id.clone(), q.args, false).await {
            Ok(()) => return,
            Err(e) => {
                tracing::warn!("queued send failed: {e}");
                let key = ctx.key_for_id(session_id).await;
                ctx.emit(crate::hub::OutFrame::new(
                    "chat",
                    json!({ "runId": q.run_id, "sessionKey": key, "seq": 0, "state": "error", "errorMessage": e.message, "errorKind": "unknown" }),
                ));
            }
        }
    }
}

/// Abort active runs of a session (optionally just `run_id`). Returns the aborted OpenClaw run ids.
pub(crate) fn abort_session(ctx: &Arc<UiCtx>, session_id: &str, run_id: Option<&str>, clear_queued: bool) -> Vec<String> {
    let mut targets: Vec<(String, String)> = {
        let runs = lk(&ctx.runs);
        runs.iter()
            .filter(|(k, r)| r.session_id == session_id && !r.terminal_sent && run_id.is_none_or(|id| id == r.oc_run_id || id == k.as_str()))
            .map(|(k, r)| (k.clone(), r.oc_run_id.clone()))
            .collect()
    };
    // runs the hub has not seen yet
    for (eid, sid) in ctx.deps.engine.active_runs() {
        if sid == session_id && !targets.iter().any(|(k, _)| k == &eid) && run_id.is_none_or(|id| id == eid) {
            targets.push((eid.clone(), eid));
        }
    }
    for (eid, _) in &targets {
        ctx.deps.engine.cancel(eid);
        ctx.deps.gate.cancel_run(eid);
    }
    if run_id.is_none() || clear_queued {
        lk(&ctx.queue).remove(session_id);
    } else if let Some(id) = run_id {
        if let Some(q) = lk(&ctx.queue).get_mut(session_id) {
            q.retain(|x| x.run_id != id);
        }
    }
    targets.into_iter().map(|(_, oc)| oc).collect()
}

pub(crate) fn queued_items(ctx: &UiCtx, session_id: &str) -> Vec<Value> {
    lk(&ctx.queue)
        .get(session_id)
        .map(|q| q.iter().map(|x| json!({ "runId": x.run_id, "text": x.text, "queuedAt": crate::wire::now() })).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_variants() {
        assert_eq!(decode_b64("aGk=").unwrap(), b"hi");
        assert_eq!(decode_b64("data:text/plain;base64,aGk=").unwrap(), b"hi");
        assert_eq!(decode_b64("aGk").unwrap(), b"hi");
        assert!(decode_b64("***").is_none());
    }

    #[test]
    fn names_are_sanitised() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_name(".."), "attachment");
    }

    #[tokio::test]
    async fn images_inline_files_to_disk() {
        let atts = vec![
            json!({"mimeType":"image/png","content":"data:image/png;base64,aGk="}),
            json!({"mimeType":"text/plain","fileName":"n.txt","content":"aGk="}),
        ];
        let (imgs, files) = build_attachments(&atts).await.unwrap();
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].data_base64, "aGk=");
        assert_eq!(files.len(), 1);
        assert_eq!(std::fs::read(&files[0]).unwrap(), b"hi");
        let _ = std::fs::remove_dir_all(std::path::Path::new(&files[0]).parent().unwrap());
    }
}
