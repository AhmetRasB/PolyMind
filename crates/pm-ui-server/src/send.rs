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

/// The file name an attachment is stored and shown under: the last part of the path, without characters a file system
/// refuses and without marks that cannot be seen (`gnp<U+202E>exe.txt` would read as "gnptxt.exe").
fn safe_name(n: &str) -> String {
    let base = n.rsplit(['/', '\\']).next().unwrap_or(n);
    let base = pm_remote_proto::names::clean_name(base, MAX_FILE_NAME).unwrap_or_default();
    let s: String = base.chars().map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c }).collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "attachment".into()
    } else {
        s
    }
}

/// Longest attachment name kept (characters; 4 bytes each still fit the 255 bytes of common file systems).
const MAX_FILE_NAME: usize = 60;
/// Most attachments one message may carry (also advertised in `hello-ok.policy.attachments`).
pub(crate) const MAX_ATTACHMENTS: usize = 8;
/// Largest decoded attachment (also advertised in `hello-ok.policy.attachments`).
pub(crate) const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;
/// The attachment size to advertise: a file travels as base64 (4/3 of its size) inside one frame, so a frame limit can
/// be the smaller one. 64 KB are left for the rest of the request.
pub(crate) const fn attachment_bytes_in(max_frame: usize) -> usize {
    let fits = (max_frame - 64 * 1024) / 4 * 3;
    if fits < MAX_ATTACHMENT_BYTES { fits } else { MAX_ATTACHMENT_BYTES }
}

/// `tr`: in Turkish.
fn attachment_error(code: &str, tr: bool, en_text: impl Into<String>, tr_text: impl Into<String>) -> RpcError {
    RpcError::invalid(if tr { tr_text.into() } else { en_text.into() }).with_detail_code(code)
}

fn too_large(tr: bool) -> RpcError {
    attachment_error("attachment_too_large", tr, "An attachment is too large: at most 20 MB per file.", "Eklerden biri çok büyük: dosya başına en çok 20 MB.")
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
pub(crate) async fn build_attachments(atts: &[Value], tr: bool) -> Result<BuiltAttachments, RpcError> {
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
        return Err(attachment_error(
            "attachment_too_many",
            tr,
            format!("Too many attachments: at most {MAX_ATTACHMENTS} files per message."),
            format!("Çok fazla ek: bir mesajda en çok {MAX_ATTACHMENTS} dosya olabilir."),
        ));
    }
    let result = async {
        for (a, content) in &real {
            let mime = mime_of(a, content);
            // base64 is 4/3 of the data: refuse an obviously huge file before decoding it
            if content.len() / 4 * 3 > MAX_ATTACHMENT_BYTES + 3 {
                return Err(too_large(tr));
            }
            let bytes = decode_b64(content).ok_or_else(|| {
                attachment_error("attachment_invalid", tr, "An attachment could not be read (its content is not valid base64).", "Eklerden biri okunamadı (içeriği geçerli base64 değil).")
            })?;
            if bytes.len() > MAX_ATTACHMENT_BYTES {
                return Err(too_large(tr));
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
                .map_err(|e| attachment_error("attachment_store_failed", tr, format!("Could not store an attachment: {e}"), format!("Ek kaydedilemedi: {e}")))?;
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

pub(crate) fn is_busy(ctx: &UiCtx, session_id: &str) -> bool {
    ctx.deps.engine.active_runs().iter().any(|(_, s)| s == session_id) || !ctx.active_runs_of(session_id).is_empty()
}

/// The lock that keeps sends (and queue drains) of one session in order.
pub(crate) fn session_lock(ctx: &UiCtx, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    lk(&ctx.send_locks).entry(session_id.to_string()).or_default().clone()
}

/// Releases a claimed idempotency key when the send is handled (or its future is dropped).
struct Claim<'a>(&'a UiCtx, (String, String));
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        lk(&self.0.sending).remove(&self.1);
    }
}

/// Is this idempotency key already started, waiting, queued or done in this chat? A key belongs to its chat: the same
/// one in another chat is another message.
fn known_status(ctx: &UiCtx, session_id: &str, run_id: &str) -> Option<SendStatus> {
    if ctx.run_active(session_id, run_id)
        || lk(&ctx.queue).get(session_id).is_some_and(|q| q.iter().any(|x| x.run_id == run_id))
        || lk(&ctx.pending).get(session_id).is_some_and(|q| q.iter().any(|(_, k)| k == run_id))
    {
        return Some(SendStatus::InFlight);
    }
    ctx.run_known_done(session_id, run_id).then_some(SendStatus::Done)
}

/// Start (or queue) a run for `session`. When `hold` is set, frames of the run are held back until
/// the caller released them (after the `res` frame was written).
///
/// The idempotency key is claimed before the first await (the same key sent twice at once makes one run), and sends of
/// one session are handled one at a time: a second send that arrives while the first is still starting its run is
/// queued behind it instead of starting a parallel run.
pub(crate) async fn send_message(ctx: &Arc<UiCtx>, session: &SessionMeta, req: SendRequest, hold: bool) -> Result<SendStatus, RpcError> {
    let claim = (session.id.clone(), req.run_id.clone());
    if !lk(&ctx.sending).insert(claim.clone()) {
        return Ok(SendStatus::InFlight);
    }
    let _claim = Claim(ctx, claim);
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
    let tr = crate::translate::prefers_turkish(ctx);
    // `/stop` takes no files: one that cannot be sent (unreadable, too many, too large) must not keep the reply going
    let files: &[Value] = if pm_engine::slash_text::is_stop_command(&text) { &[] } else { &req.attachments };
    let built = build_attachments(files, tr).await?;
    if text.trim().is_empty() && built.images.is_empty() && built.files.is_empty() {
        return Err(RpcError::invalid(if tr { "Mesaj boş." } else { "message is empty" }).with_detail_code("message_empty"));
    }
    let mut args = SendArgs::text(session.id.clone(), text.clone());
    args.turkish = tr;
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
    // the chat may have been deleted while this send waited for the lock
    match ctx.deps.store.get_session(&session.id).await {
        Ok(Some(_)) => {}
        gone => {
            remove_temp_dirs(temp_dirs).await;
            return Err(match gone {
                Err(e) => e.into(),
                _ => crate::ctx::session_not_found(&ctx.key_of(session, &ctx.load_agents().await)),
            });
        }
    }
    let mode = req.queue_mode.as_deref().unwrap_or("followup");
    // messages may still wait for a drain that is about to run: a new one goes behind them
    let waiting = lk(&ctx.queue).get(&session.id).is_some_and(|q| !q.is_empty());
    if is_busy(ctx, &session.id) && pm_engine::slash_text::is_stop_command(&text) {
        // `/stop` typed as a message (with or without a file): waiting behind the reply it should stop would make it
        // useless
        let session_id = session.id.clone();
        dispatch(ctx, &session_id, req.run_id.clone(), args, temp_dirs, hold).await?;
        ctx.deps.gate.cancel_all_for_session(&session_id);
        return Ok(SendStatus::Started);
    }
    if waiting || is_busy(ctx, &session.id) {
        if req.require_idle {
            remove_temp_dirs(temp_dirs).await;
            return Err(RpcError::invalid("session busy").with_details(json!({ "reason": "session_active", "code": "session_active" })));
        }
        if mode == "interrupt" {
            ctx.deps.engine.cancel_session(&session.id);
            ctx.deps.gate.cancel_all_for_session(&session.id);
        }
        lk(&ctx.queue).entry(session.id.clone()).or_default().push_back(QueuedSend { run_id: req.run_id.clone(), args, text, temp_dirs, queued_at: crate::wire::now() });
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
    // the chat's project role is settled before anything can run (a queued message and a meeting's action items too)
    if let Err(e) = crate::methods::feat_access::roles::before_run(ctx, session_id).await {
        remove_temp_dirs(temp_dirs).await;
        return Err(e);
    }
    if hold {
        ctx.hold(&run_id);
    }
    let engine_run = pm_types::new_id();
    lk(&ctx.pending).entry(session_id.to_string()).or_default().push_back((engine_run.clone(), run_id.clone()));
    let res = ctx.deps.engine.send_as(args, engine_run.clone()).await;
    // the engine has read the files into the message (or failed): the copies are not needed any more
    remove_temp_dirs(temp_dirs).await;
    match res {
        Ok(_engine_run) => Ok(()),
        Err(e) => {
            if let Some(q) = lk(&ctx.pending).get_mut(session_id) {
                q.retain(|(e, _)| e != &engine_run);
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
                ctx.emit(queued_failure_frame(&q.run_id, &key, &e));
            }
        }
    }
}

/// Why a queued message did not start, for its window: `(stable code, text)`. The raw text of an unknown failure (a
/// database or file error, in English) stays in the log.
fn queued_failure_text(e: &RpcError, tr: bool) -> (String, String) {
    let code = e.details.as_ref().and_then(|d| d["code"].as_str());
    if code == Some("session_not_found") {
        let text = if tr { "Bu sohbet artık yok. Başka bir pencerede silinmiş olabilir." } else { "This chat no longer exists. It may have been deleted in another window." };
        return ("session_not_found".into(), text.into());
    }
    let code = code.unwrap_or("queued_send_failed").to_string();
    let (en_text, tr_text) = (crate::translate::friendly_error(&e.message, false), crate::translate::friendly_error(&e.message, true));
    if en_text != tr_text {
        return (code, if tr { tr_text } else { en_text });
    }
    let text = if tr { "Sırada bekleyen bu mesaj gönderilemedi. Yeniden gönderin." } else { "This waiting message could not be sent. Send it again." };
    (code, text.into())
}

/// The `chat` error event of a queued message that could not start, in each window's language (S2-174).
fn queued_failure_frame(run_id: &str, key: &str, e: &RpcError) -> crate::hub::OutFrame {
    let (code, text) = queued_failure_text(e, false);
    let f = crate::hub::OutFrame::new(
        "chat",
        json!({ "runId": run_id, "sessionKey": key, "seq": 0, "state": "error", "errorMessage": text, "errorKind": "unknown", "errorCode": code }),
    );
    crate::translate::in_both(f, false, |p| p["errorMessage"] = json!(queued_failure_text(e, true).1))
}

/// A run listed in `ctx.runs` before the engine started it. Dropped without `started` (the engine refused, or the request
/// went away), it is taken off the list: no end event would do that, and the chat would stay busy.
struct KnownRun<'a> {
    ctx: &'a UiCtx,
    engine_run: String,
    started: bool,
}
impl Drop for KnownRun<'_> {
    fn drop(&mut self) {
        if !self.started {
            lk(&self.ctx.runs).remove(&self.engine_run);
        }
    }
}

/// A `chat.send` that answers a stored message again instead of adding one.
pub(crate) struct RetryRequest {
    pub run_id: String,
    pub message_id: String,
    /// How many stored messages after it the user agreed to remove (`details.removes` of the refusal).
    pub removes: Option<u64>,
}

fn retry_refused(code: &str, tr: bool, en_text: &str, tr_text: &str) -> RpcError {
    RpcError::invalid(if tr { tr_text } else { en_text }).with_detail_code(code)
}

/// Who answers a team task whose team is not known any more, in the language of `tr`. `compare`: a Compare chat has
/// several models.
fn team_unknown_text(compare: bool, tr: bool) -> &'static str {
    match (compare, tr) {
        (false, false) => "The members of this team were not saved with the task, so only this chat's own model answers it.",
        (false, true) => "Bu ekibin üyeleri görevle birlikte kaydedilmemiş; bu yüzden yalnızca bu sohbetin kendi modeli yanıt verir.",
        (true, false) => "The members of this team were not saved with the task, so only the models of this chat answer it.",
        (true, true) => "Bu ekibin üyeleri görevle birlikte kaydedilmemiş; bu yüzden yalnızca bu sohbetin modelleri yanıt verir.",
    }
}

/// Retry in place (S2-29): drop everything after the user message `message_id` and answer it again. The message keeps
/// its id, text and attachments; nothing is added to the chat. Files in the project are not touched. Returns the run
/// id the events of the new answer carry (the caller's).
///
/// Nothing is removed unasked: when messages follow, the call is refused with `retry_removes_messages` and their
/// number, and the caller repeats it with that number once the user agreed. A message that arrived in between changes
/// the number, so it is never removed unseen.
pub(crate) async fn retry_in_place(ctx: &Arc<UiCtx>, session: &SessionMeta, req: RetryRequest) -> Result<(String, SendStatus), RpcError> {
    let sid = &session.id;
    let claim = (sid.clone(), req.run_id.clone());
    if !lk(&ctx.sending).insert(claim.clone()) {
        return Ok((req.run_id, SendStatus::InFlight));
    }
    let _claim = Claim(ctx, claim);
    let tr = crate::translate::prefers_turkish(ctx);
    let lock = session_lock(ctx, sid);
    let _g = lock.lock().await;
    if let Some(s) = known_status(ctx, sid, &req.run_id) {
        return Ok((req.run_id, s));
    }
    if is_busy(ctx, sid) || lk(&ctx.queue).get(sid).is_some_and(|q| !q.is_empty()) {
        return Err(retry_refused(
            "session_active",
            tr,
            "This chat is still answering. Wait until it is done or stop it, then try again.",
            "Bu sohbette yanıt sürüyor. Bitmesini bekleyin ya da durdurun, sonra yeniden deneyin.",
        ));
    }
    let store = &ctx.deps.store;
    let msgs = store.list_messages(sid).await?;
    let Some(idx) = msgs.iter().position(|m| m.id == req.message_id && m.role == Role::User) else {
        return Err(retry_refused("retry_message_gone", tr, "This message is no longer in the chat.", "Bu mesaj artık sohbette yok."));
    };
    // (the engine asks the chosen models of an `@` message, those of a Compare chat, the council and a team again)
    // A team is asked again as a team. When one of its members is gone nothing is removed, and the user is not asked to
    // agree to it either.
    if let Some(member) = ctx.deps.engine.missing_team_member(sid, &msgs[idx]).await? {
        return Err(retry_refused(
            "unknown_team_member",
            tr,
            &format!("This team cannot be asked again: its member '{member}' no longer exists. Nothing was removed."),
            &format!("Bu ekibe yeniden sorulamıyor: '{member}' adlı üyesi artık yok. Hiçbir şey silinmedi."),
        ));
    }
    // A team task without a record of its team is answered by the chat itself (S2-300): said before anything is removed,
    // and again in the run.
    let team_unknown = ctx.deps.engine.team_is_unknown(sid, &msgs[idx]).await;
    let compare = session.kind == SessionKind::Compare;
    let removes = (msgs.len() - idx - 1) as u64;
    if removes > 0 && req.removes != Some(removes) {
        let mut text = if tr {
            "Bu mesajı yeniden yanıtlamak, sohbette ondan sonra gelen her şeyi siler."
        } else {
            "Answering this message again removes everything after it in this chat."
        }
        .to_string();
        if team_unknown {
            text = format!("{text} {}", team_unknown_text(compare, tr));
        }
        return Err(RpcError::invalid(text).with_details(
            json!({ "code": "retry_removes_messages", "reason": "retry_removes_messages", "removes": removes, "teamUnknown": team_unknown }),
        ));
    }

    // the role is settled before anything is removed: a refusal here leaves the chat as it was
    crate::methods::feat_access::roles::before_run(ctx, sid).await?;
    // A summary that covers the message or something after it would bring removed text back to the model.
    let summary_key = format!("engine:summary:{sid}");
    if let Some(sum) = store.kv_get(&summary_key).await? {
        let upto = sum["uptoMessageId"].as_str().unwrap_or_default();
        if !msgs[..idx].iter().any(|m| m.id == upto) {
            store.kv_delete(&summary_key).await?;
        }
    }
    store.truncate_after(sid, &req.message_id).await?;
    // "Stopped before an answer" is no longer true
    let _ = store.kv_delete(&format!("{}{sid}/{}/{}", pm_engine::msgmeta::PREFIX, req.message_id, pm_engine::msgmeta::UNANSWERED)).await;
    lk(&ctx.seq).remove(sid);
    lk(&ctx.status).remove(sid);
    // The transcript changed under every window: they reload it (a new wire session id), like after a restore.
    ctx.bump_epoch(sid).await;
    ctx.emit_session_changed(session, "rewind").await;

    // The run is known here before the engine starts it: all its events carry the caller's id, and a note about it comes
    // before them.
    let engine_run = new_id();
    let key = ctx.key_for_id(sid).await;
    let agent = crate::convert::parse_key(&key).agent.unwrap_or_else(|| crate::convert::MAIN_AGENT.to_string());
    let mut run = crate::translate::RunState::new(req.run_id.clone(), sid.clone(), key, agent, None);
    let note = team_unknown.then(|| {
        let f = run.agent("notice", json!({ "phase": "warning", "message": team_unknown_text(compare, tr), "code": "team_unknown" }));
        crate::translate::in_both(f, tr, |p| p["data"]["message"] = json!(team_unknown_text(compare, !tr)))
    });
    lk(&ctx.runs).insert(engine_run.clone(), run);
    let mut known = KnownRun { ctx, engine_run: engine_run.clone(), started: false };
    if let Some(f) = note {
        ctx.emit(f);
    }
    ctx.deps.engine.regenerate_as(sid, None, engine_run).await?;
    known.started = true;
    lk(&ctx.user_idem).insert(req.message_id, req.run_id.clone());
    Ok((req.run_id, SendStatus::Started))
}

/// What [`abort_session`] stopped.
#[derive(Debug, Default)]
pub(crate) struct Aborted {
    /// Runs that were still going and were told to stop (the ids the client knows).
    pub runs: Vec<String>,
    /// Queued messages dropped before they started.
    pub dropped: Vec<String>,
}

/// Abort active runs of a session (optionally just `run_id`). The caller holds the session's send lock, so no run is
/// half started: it is either known to the engine or not sent.
pub(crate) async fn abort_session(ctx: &Arc<UiCtx>, session_id: &str, run_id: Option<&str>, clear_queued: bool) -> Aborted {
    let mut targets: Vec<(String, String)> = {
        let runs = lk(&ctx.runs);
        runs.iter()
            .filter(|(k, r)| r.session_id == session_id && !r.terminal_sent && run_id.is_none_or(|id| id == r.oc_run_id || id == k.as_str()))
            .map(|(k, r)| (k.clone(), r.oc_run_id.clone()))
            .collect()
    };
    // Runs the hub has not seen yet. The client was already told "started" for its own id, which waits in `pending`
    // until the hub sees the run.
    let unseen: Vec<String> = {
        let known = lk(&ctx.runs);
        ctx.deps.engine.active_runs().into_iter().filter(|(eid, sid)| sid == session_id && !known.contains_key(eid)).map(|(eid, _)| eid).collect()
    };
    let waiting: Vec<(String, String)> = lk(&ctx.pending).get(session_id).map(|q| q.iter().cloned().collect()).unwrap_or_default();
    for eid in unseen {
        let oc = waiting.iter().find(|(e, _)| *e == eid).map_or_else(|| eid.clone(), |(_, oc)| oc.clone());
        if run_id.is_none_or(|id| id == eid || id == oc) {
            targets.push((eid, oc));
        }
    }
    // Only runs that were still going count as stopped. One whose end is on its way to the windows is over: its answer
    // is complete, and calling it stopped would show a "Stopped" that is gone after a reload (S2-217).
    targets.retain(|(eid, _)| {
        let was_going = ctx.deps.engine.cancel(eid);
        ctx.deps.gate.cancel_run(eid);
        was_going
    });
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
    let mut out = Aborted { runs: targets.into_iter().map(|(_, oc)| oc).collect(), dropped: Vec::new() };
    if dropped.is_empty() {
        return out;
    }
    // every window shows the message as waiting: tell them it will not run
    let key = ctx.key_for_id(session_id).await;
    let mut dirs = Vec::new();
    for q in dropped {
        ctx.emit(crate::hub::OutFrame::new("chat", json!({ "runId": q.run_id, "sessionKey": key, "seq": 0, "state": "aborted", "stopReason": "aborted" })));
        out.dropped.push(q.run_id);
        dirs.extend(q.temp_dirs);
    }
    if !dirs.is_empty() {
        tokio::spawn(remove_temp_dirs(dirs));
    }
    out
}

/// How long a delete or reset waits for the replies it stopped.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Stop everything in these chats, drop their queued messages and wait until the last run has left: a stopped run
/// still stores its partial answer, which must not land in a chat that was deleted or cleared meanwhile. Returns the
/// send locks of the chats; while they are held no new run starts there.
pub(crate) async fn stop_and_wait(ctx: &Arc<UiCtx>, session_ids: &[String]) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
    // always locked in the same order, so two deletes of overlapping trees never wait for each other
    let mut ids = session_ids.to_vec();
    ids.sort();
    ids.dedup();
    let mut guards = Vec::with_capacity(ids.len());
    for id in &ids {
        guards.push(session_lock(ctx, id).lock_owned().await);
    }
    for id in &ids {
        abort_session(ctx, id, None, true).await;
        ctx.deps.engine.cancel_session(id);
    }
    let until = tokio::time::Instant::now() + STOP_WAIT;
    let busy = |id: &String| is_busy(ctx, id) || lk(&ctx.finishing).contains(id);
    while ids.iter().any(busy) {
        if tokio::time::Instant::now() >= until {
            tracing::warn!("a stopped reply did not end within {STOP_WAIT:?}");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    guards
}

pub(crate) fn queued_items(ctx: &UiCtx, session_id: &str) -> Vec<Value> {
    lk(&ctx.queue)
        .get(session_id)
        .map(|q| q.iter().map(|x| json!({ "runId": x.run_id, "text": x.text, "queuedAt": x.queued_at })).collect())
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
    fn a_queued_failure_is_worded_in_both_languages_without_the_raw_text() {
        let raw: RpcError = PmError::other("db: disk I/O error at /somewhere").into();
        let f = queued_failure_frame("r1", "agent:main:x", &raw);
        assert_eq!(f.payload_for(false)["errorMessage"], "This waiting message could not be sent. Send it again.");
        assert_eq!(f.payload_for(true)["errorMessage"], "Sırada bekleyen bu mesaj gönderilemedi. Yeniden gönderin.");
        assert_eq!(f.payload_for(true)["errorCode"], "queued_send_failed");
        assert_eq!((&f.payload_for(true)["runId"], &f.payload_for(true)["state"]), (&json!("r1"), &json!("error")));
        // a failure the server knows keeps its own sentence
        let known: RpcError = PmError::other("preset 'fast' not found").into();
        let f = queued_failure_frame("r1", "k", &known);
        assert!(f.payload_for(false)["errorMessage"].as_str().unwrap().starts_with("The model preset 'fast'"));
        assert!(f.payload_for(true)["errorMessage"].as_str().unwrap().starts_with("'fast' adlı"));
    }

    #[test]
    fn names_are_sanitised() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_name(".."), "attachment");
        // marks that turn the shown name around, or cannot be seen at all
        assert_eq!(safe_name("gnp\u{202E}exe.txt"), "gnpexe.txt");
        assert_eq!(safe_name("\u{200B}\u{2060}"), "attachment");
        assert_eq!(safe_name("Şirket planı 👩\u{200D}💻.txt"), "Şirket planı 👩\u{200D}💻.txt");
        assert!(safe_name(&"ş".repeat(300)).len() <= 255);
    }

    #[test]
    fn the_advertised_size_fits_one_frame() {
        let max = attachment_bytes_in(crate::conn::MAX_PAYLOAD);
        assert!(max.div_ceil(3) * 4 + 32 * 1024 < crate::conn::MAX_PAYLOAD, "base64 and the request around it: {max}");
        assert!(max > 18 * 1024 * 1024);
        assert_eq!(attachment_bytes_in(1 << 30), MAX_ATTACHMENT_BYTES);
    }

    #[tokio::test]
    async fn images_inline_files_to_disk() {
        let atts = vec![
            json!({"mimeType":"image/png","content":"data:image/png;base64,aGk="}),
            json!({"mimeType":"text/plain","fileName":"n.txt","content":"aGk="}),
        ];
        let b = build_attachments(&atts, false).await.unwrap();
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
        assert_eq!(code(build_attachments(&nine, false).await.err().unwrap()), "attachment_too_many");
        let big = base64::engine::general_purpose::STANDARD.encode(vec![0u8; MAX_ATTACHMENT_BYTES + 10]);
        let e = build_attachments(&[json!({"mimeType":"application/zip","fileName":"a.zip","content": big})], false).await.err().unwrap();
        assert_eq!(code(e), "attachment_too_large");
        // a bad file after a good one leaves no temp folder behind
        let e = build_attachments(&[one.clone(), json!({"mimeType":"text/plain","content":"***"})], true).await.err().unwrap();
        assert!(e.message.starts_with("Eklerden biri okunamadı"), "{}", e.message);
        assert_eq!(code(e), "attachment_invalid");
        // empty entries do not count
        let mut eight: Vec<Value> = (0..8).map(|_| one.clone()).collect();
        eight.push(json!({"mimeType":"text/plain","content":""}));
        let b = build_attachments(&eight, false).await.unwrap();
        assert_eq!(b.files.len(), 8);
        remove_temp_dirs(b.temp_dirs).await;
    }
}
