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

/// Most attachments one message may carry (also advertised in `hello-ok.policy.attachments`).
pub(crate) const MAX_ATTACHMENTS: usize = 8;
/// Largest decoded attachment (also advertised in `hello-ok.policy.attachments`).
pub(crate) const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

fn attachment_error(code: &str, message: impl Into<String>) -> RpcError {
    RpcError::invalid(message).with_detail_code(code)
}

/// What [`build_attachments`] made of a message's attachments.
#[derive(Default)]
pub(crate) struct BuiltAttachments {
    pub images: Vec<ImageInput>,
    /// Paths of the other files, written to temp folders.
    pub files: Vec<String>,
    /// The temp folders to remove once the engine has read the files.
    pub temp_dirs: Vec<PathBuf>,
}

/// Images become inline `ImageInput`s; every other file is written to a temp dir and passed as a path. Refuses more
/// than [`MAX_ATTACHMENTS`] files, a file over [`MAX_ATTACHMENT_BYTES`] and content that is not base64, each with a
/// `details.code` the UI can translate (`attachment_too_many`, `attachment_too_large`, `attachment_invalid`).
pub(crate) async fn build_attachments(atts: &[Value]) -> Result<BuiltAttachments, RpcError> {
    let mut out = BuiltAttachments::default();
    let real: Vec<(&Value, String)> = atts
        .iter()
        .filter_map(|a| {
            let content = match a.get("content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Object(o)) => o.get("data").or_else(|| o.get("base64")).and_then(Value::as_str).unwrap_or_default().to_string(),
                _ => return None,
            };
            (!content.is_empty()).then_some((a, content))
        })
        .collect();
    if real.len() > MAX_ATTACHMENTS {
        return Err(attachment_error("attachment_too_many", format!("Too many attachments: at most {MAX_ATTACHMENTS} files per message.")));
    }
    let result = async {
        for (a, content) in &real {
            let mime = mime_of(a, content);
            // base64 is 4/3 of the data: refuse an obviously huge file before decoding it
            if content.len() / 4 * 3 > MAX_ATTACHMENT_BYTES + 3 {
                return Err(attachment_error("attachment_too_large", "An attachment is too large: at most 20 MB per file."));
            }
            let bytes = decode_b64(content).ok_or_else(|| attachment_error("attachment_invalid", "An attachment could not be read (its content is not valid base64)."))?;
            if bytes.len() > MAX_ATTACHMENT_BYTES {
                return Err(attachment_error("attachment_too_large", "An attachment is too large: at most 20 MB per file."));
            }
            if mime.starts_with("image/") {
                out.images.push(ImageInput { media_type: mime, data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes) });
            } else {
                let name = safe_name(p_str(a, "fileName").unwrap_or("attachment"));
                let dir: PathBuf = std::env::temp_dir().join("polymind-ui").join(new_id());
                out.temp_dirs.push(dir.clone());
                let path = dir.join(name);
                let p2 = path.clone();
                tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                    std::fs::create_dir_all(p2.parent().unwrap_or(&p2))?;
                    std::fs::write(&p2, bytes)
                })
                .await
                .map_err(|e| RpcError::invalid(e.to_string()))?
                .map_err(|e| attachment_error("attachment_store_failed", format!("Could not store an attachment: {e}")))?;
                out.files.push(path.display().to_string());
            }
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => Ok(out),
        Err(e) => {
            remove_temp_dirs(std::mem::take(&mut out.temp_dirs)).await;
            Err(e)
        }
    }
}

/// Remove attachment temp folders (the engine copies a file's text into the message when the run starts).
pub(crate) async fn remove_temp_dirs(dirs: Vec<PathBuf>) {
    if dirs.is_empty() {
        return;
    }
    let _ = tokio::task::spawn_blocking(move || {
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    })
    .await;
}

fn is_busy(ctx: &UiCtx, session_id: &str) -> bool {
    ctx.deps.engine.active_runs().iter().any(|(_, s)| s == session_id) || !ctx.active_runs_of(session_id).is_empty()
}

/// The lock that keeps sends (and queue drains) of one session in order.
fn session_lock(ctx: &UiCtx, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    lk(&ctx.send_locks).entry(session_id.to_string()).or_default().clone()
}

/// Releases a claimed idempotency key when the send is handled (or its future is dropped).
struct Claim<'a>(&'a UiCtx, String);
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        lk(&self.0.sending).remove(&self.1);
    }
}

/// Is this idempotency key already started, waiting, queued or done?
fn known_status(ctx: &UiCtx, session_id: &str, run_id: &str) -> Option<SendStatus> {
    if ctx.run_active(run_id)
        || lk(&ctx.queue).get(session_id).is_some_and(|q| q.iter().any(|x| x.run_id == run_id))
        || lk(&ctx.pending).values().any(|q| q.iter().any(|k| k == run_id))
    {
        return Some(SendStatus::InFlight);
    }
    ctx.run_known_done(run_id).then_some(SendStatus::Done)
}

/// Start (or queue) a run for `session`. When `hold` is set, frames of the run are held back until
/// the caller released them (after the `res` frame was written).
///
/// The idempotency key is claimed before the first await (the same key sent twice at once makes one run), and sends of
/// one session are handled one at a time: a second send that arrives while the first is still starting its run is
/// queued behind it instead of starting a parallel run.
pub(crate) async fn send_message(ctx: &Arc<UiCtx>, session: &SessionMeta, req: SendRequest, hold: bool) -> Result<SendStatus, RpcError> {
    if !lk(&ctx.sending).insert(req.run_id.clone()) {
        return Ok(SendStatus::InFlight);
    }
    let _claim = Claim(ctx, req.run_id.clone());
    if let Some(s) = known_status(ctx, &session.id, &req.run_id) {
        return Ok(s);
    }
    let mut text = req.message.clone();
    if !req.mentions.is_empty() {
        let prefix: Vec<String> = req.mentions.iter().map(|m| format!("@{}", m.trim_start_matches('@'))).collect();
        if !text.trim_start().starts_with('@') {
            text = format!("{} {}", prefix.join(" "), text);
        }
    }
    let built = build_attachments(&req.attachments).await?;
    if text.trim().is_empty() && built.images.is_empty() && built.files.is_empty() {
        return Err(RpcError::invalid("message is empty").with_detail_code("message_empty"));
    }
    let mut args = SendArgs::text(session.id.clone(), text.clone());
    args.images = built.images;
    args.attachments = built.files;
    let temp_dirs = built.temp_dirs;

    let lock = session_lock(ctx, &session.id);
    let _g = lock.lock().await;
    // a send with this key may have finished while this one waited for the lock
    if let Some(s) = known_status(ctx, &session.id, &req.run_id) {
        remove_temp_dirs(temp_dirs).await;
        return Ok(s);
    }
    let mode = req.queue_mode.as_deref().unwrap_or("followup");
    if is_busy(ctx, &session.id) {
        if req.require_idle {
            remove_temp_dirs(temp_dirs).await;
            return Err(RpcError::invalid("session busy").with_details(json!({ "reason": "session_active", "code": "session_active" })));
        }
        if mode == "interrupt" {
            ctx.deps.engine.cancel_session(&session.id);
            ctx.deps.gate.cancel_all_for_session(&session.id);
        }
        lk(&ctx.queue).entry(session.id.clone()).or_default().push_back(QueuedSend { run_id: req.run_id.clone(), args, text, temp_dirs });
        // The run may have finished (and drained an empty queue) between the busy check and the push: nothing would
        // start this message until the next run of the session ends, so start it now.
        if !is_busy(ctx, &session.id) {
            drain_locked(ctx, &session.id).await;
        }
        return Ok(SendStatus::Started);
    }
    dispatch(ctx, &session.id, req.run_id.clone(), args, temp_dirs, hold).await?;
    Ok(SendStatus::Started)
}

async fn dispatch(ctx: &Arc<UiCtx>, session_id: &str, run_id: String, args: SendArgs, temp_dirs: Vec<PathBuf>, hold: bool) -> Result<(), RpcError> {
    if hold {
        ctx.hold(&run_id);
    }
    lk(&ctx.pending).entry(session_id.to_string()).or_default().push_back(run_id.clone());
    let res = ctx.deps.engine.send(args).await;
    // the engine has read the files into the message (or failed): the copies are not needed any more
    remove_temp_dirs(temp_dirs).await;
    match res {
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
    let lock = session_lock(ctx, session_id);
    let _g = lock.lock().await;
    drain_locked(ctx, session_id).await;
}

/// [`drain_queue`] for a caller that already holds the session's send lock.
async fn drain_locked(ctx: &Arc<UiCtx>, session_id: &str) {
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
        match dispatch(ctx, session_id, q.run_id.clone(), q.args, q.temp_dirs, false).await {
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
    // Stop keeps messages typed while the run was going (they start next) unless the caller asks to drop them; a
    // queued message named by its own run id is dropped.
    let dropped: Vec<QueuedSend> = {
        let mut queue = lk(&ctx.queue);
        let out = if clear_queued {
            queue.remove(session_id).map(Vec::from).unwrap_or_default()
        } else if let (Some(id), Some(q)) = (run_id, queue.get_mut(session_id)) {
            let (gone, keep): (Vec<QueuedSend>, Vec<QueuedSend>) = std::mem::take(q).into_iter().partition(|x| x.run_id == id);
            *q = keep.into();
            gone
        } else {
            Vec::new()
        };
        if queue.get(session_id).is_some_and(|q| q.is_empty()) {
            queue.remove(session_id);
        }
        out
    };
    let dirs: Vec<PathBuf> = dropped.into_iter().flat_map(|q| q.temp_dirs).collect();
    if !dirs.is_empty() {
        tokio::spawn(remove_temp_dirs(dirs));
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
        let b = build_attachments(&atts).await.unwrap();
        assert_eq!(b.images.len(), 1);
        assert_eq!(b.images[0].data_base64, "aGk=");
        assert_eq!(b.files.len(), 1);
        assert_eq!(std::fs::read(&b.files[0]).unwrap(), b"hi");
        assert_eq!(b.temp_dirs.len(), 1);
        remove_temp_dirs(b.temp_dirs.clone()).await;
        assert!(!std::path::Path::new(&b.files[0]).exists(), "the temp copy is removed");
    }

    #[tokio::test]
    async fn attachments_are_checked_on_the_server() {
        let code = |e: RpcError| e.details.and_then(|d| d["code"].as_str().map(str::to_string)).unwrap_or_default();
        let one = json!({"mimeType":"text/plain","fileName":"n.txt","content":"aGk="});
        let nine: Vec<Value> = (0..9).map(|_| one.clone()).collect();
        assert_eq!(code(build_attachments(&nine).await.err().unwrap()), "attachment_too_many");
        let big = base64::engine::general_purpose::STANDARD.encode(vec![0u8; MAX_ATTACHMENT_BYTES + 10]);
        let e = build_attachments(&[json!({"mimeType":"application/zip","fileName":"a.zip","content": big})]).await.err().unwrap();
        assert_eq!(code(e), "attachment_too_large");
        // a bad file after a good one leaves no temp folder behind
        let e = build_attachments(&[one.clone(), json!({"mimeType":"text/plain","content":"***"})]).await.err().unwrap();
        assert_eq!(code(e), "attachment_invalid");
        // empty entries do not count
        let mut eight: Vec<Value> = (0..8).map(|_| one.clone()).collect();
        eight.push(json!({"mimeType":"text/plain","content":""}));
        let b = build_attachments(&eight).await.unwrap();
        assert_eq!(b.files.len(), 8);
        remove_temp_dirs(b.temp_dirs).await;
    }
}
