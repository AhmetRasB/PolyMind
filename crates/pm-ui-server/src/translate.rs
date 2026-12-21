//! `AgentEvent` -> OpenClaw event translation (spec 5.2 / part A.3).
//!
//! Events are processed strictly in order by one task ([`run_loop`]). Text deltas are coalesced
//! (~40 ms) and always carry both the cumulative `message` and the increment `deltaText`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pm_types::*;
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::convert::*;
use crate::ctx::{lk, UiCtx};
use crate::hub::OutFrame;
use crate::wire::now;

const COALESCE: Duration = Duration::from_millis(40);
const MAX_TOOL_BUF: usize = 20_000;
const MAX_DIFF_DETAIL: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct SessionStatus {
    pub status: &'static str,
    pub run_id: String,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct SeqCache {
    pub next: u64,
    pub ids: HashMap<String, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalKind {
    Exec,
    Plugin,
}

impl ApprovalKind {
    pub fn prefix(self) -> &'static str {
        match self {
            ApprovalKind::Exec => "exec",
            ApprovalKind::Plugin => "plugin",
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct ApprovalInfo {
    pub id: String,
    pub kind: ApprovalKind,
    /// `{id, createdAtMs, expiresAtMs, canDecide, request}` as sent in the requested event.
    pub payload: Value,
    pub engine_run_id: String,
    pub session_key: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub full_diff: Option<String>,
}

pub(crate) struct RunState {
    pub oc_run_id: String,
    pub session_id: String,
    pub session_key: String,
    pub agent_id: String,
    pub parent: Option<String>,
    pub started_at: i64,
    pub text: String,
    pub pending_text: String,
    pub last_flush: Instant,
    pub thinking: String,
    pub chat_seq: u64,
    pub agent_seq: u64,
    pub tools: HashMap<String, String>,
    pub open_tools: Vec<String>,
    pub tool_buf: HashMap<String, String>,
    pub committed_len: usize,
    pub last_assistant: Option<Value>,
    pub usage: Usage,
    pub model: Option<ModelRef>,
    pub terminal_sent: bool,
}

impl RunState {
    pub(crate) fn new(oc_run_id: String, session_id: String, session_key: String, agent_id: String, parent: Option<String>) -> Self {
        Self {
            oc_run_id,
            session_id,
            session_key,
            agent_id,
            parent,
            started_at: now(),
            text: String::new(),
            pending_text: String::new(),
            last_flush: Instant::now() - COALESCE,
            thinking: String::new(),
            chat_seq: 0,
            agent_seq: 0,
            tools: HashMap::new(),
            open_tools: vec![],
            tool_buf: HashMap::new(),
            committed_len: 0,
            last_assistant: None,
            usage: Usage::default(),
            model: None,
            terminal_sent: false,
        }
    }

    /// `chat` event with run identity and the next per-run seq.
    pub(crate) fn chat(&mut self, state: &str, mut extra: Value) -> OutFrame {
        let seq = self.chat_seq;
        self.chat_seq += 1;
        extra["runId"] = json!(self.oc_run_id);
        extra["sessionKey"] = json!(self.session_key);
        extra["agentId"] = json!(self.agent_id);
        extra["seq"] = json!(seq);
        extra["state"] = json!(state);
        OutFrame::new("chat", extra).for_run(&self.oc_run_id)
    }

    /// `agent` event with run identity and the next per-run seq.
    pub(crate) fn agent(&mut self, stream: &str, data: Value) -> OutFrame {
        let seq = self.agent_seq;
        self.agent_seq += 1;
        OutFrame::new(
            "agent",
            json!({
                "runId": self.oc_run_id,
                "seq": seq,
                "stream": stream,
                "ts": now(),
                "sessionKey": self.session_key,
                "agentId": self.agent_id,
                "data": data,
            }),
        )
        .for_run(&self.oc_run_id)
    }

    pub(crate) fn lifecycle(&mut self, phase: &str, extra: Value) -> OutFrame {
        let mut d = json!({ "phase": phase });
        if let Value::Object(m) = extra {
            for (k, v) in m {
                d[k] = v;
            }
        }
        self.agent("lifecycle", d)
    }

    /// Emit the pending text as one delta (cumulative `message` + `deltaText`).
    pub(crate) fn flush_text(&mut self) -> Option<OutFrame> {
        if self.pending_text.is_empty() {
            return None;
        }
        let delta = std::mem::take(&mut self.pending_text);
        self.last_flush = Instant::now();
        let msg = live_assistant(&self.text, now());
        Some(self.chat("delta", json!({ "deltaText": delta, "message": msg })))
    }

    fn flush_due(&self) -> Option<Instant> {
        if self.pending_text.is_empty() {
            None
        } else {
            Some(self.last_flush + COALESCE)
        }
    }
}

// --------------------------------------------------------------- run loop

/// Consume events until the hub is dropped. Spawned by `UiServer::start`.
pub(crate) async fn run_loop(ctx: Arc<UiCtx>, mut rx: UnboundedReceiver<AgentEvent>) {
    loop {
        let due = {
            let runs = lk(&ctx.runs);
            runs.values().filter_map(|r| r.flush_due()).min()
        };
        let ev = match due {
            Some(at) => {
                tokio::select! {
                    e = rx.recv() => e,
                    _ = tokio::time::sleep_until(at.into()) => {
                        flush_all_due(&ctx);
                        continue;
                    }
                }
            }
            None => rx.recv().await,
        };
        match ev {
            Some(e) => process_event(&ctx, e).await,
            None => break,
        }
    }
}

fn flush_all_due(ctx: &Arc<UiCtx>) {
    let mut frames = Vec::new();
    {
        let mut runs = lk(&ctx.runs);
        let now = Instant::now();
        for r in runs.values_mut() {
            if r.flush_due().is_some_and(|t| t <= now) {
                frames.extend(r.flush_text());
            }
        }
    }
    for f in frames {
        ctx.emit(f);
    }
}

// ---------------------------------------------------------------- helpers

async fn ensure_run(ctx: &Arc<UiCtx>, run_id: &str, session_id: &str, parent: Option<&String>) {
    if lk(&ctx.runs).contains_key(run_id) {
        return;
    }
    let key = ctx.key_for_id(session_id).await;
    let agent = parse_key(&key).agent.unwrap_or_else(|| MAIN_AGENT.to_string());
    let mut runs = lk(&ctx.runs);
    if runs.contains_key(run_id) {
        return;
    }
    let oc = if parent.is_none() { lk(&ctx.pending).get_mut(session_id).and_then(|q| q.pop_front()) } else { None };
    runs.insert(run_id.to_string(), RunState::new(oc.unwrap_or_else(|| run_id.to_string()), session_id.to_string(), key, agent, parent.cloned()));
}

/// Engine run id of the most recent active run of a session.
fn run_id_for_session(ctx: &UiCtx, session_id: &str) -> Option<String> {
    let runs = lk(&ctx.runs);
    runs.iter().filter(|(_, r)| r.session_id == session_id && !r.terminal_sent).max_by_key(|(_, r)| r.started_at).map(|(k, _)| k.clone())
}

async fn seq_for(ctx: &UiCtx, session_id: &str, m: &Message) -> u64 {
    let need_init = !lk(&ctx.seq).contains_key(session_id);
    let init = if need_init { ctx.deps.store.list_messages(session_id).await.ok() } else { None };
    let mut g = lk(&ctx.seq);
    let c = g.entry(session_id.to_string()).or_insert_with(|| {
        let mut c = SeqCache { next: 1, ids: HashMap::new() };
        for x in init.iter().flatten() {
            c.ids.insert(x.id.clone(), c.next);
            c.next += converted_count(x) as u64;
        }
        c
    });
    if let Some(s) = c.ids.get(&m.id) {
        return *s;
    }
    let s = c.next;
    c.ids.insert(m.id.clone(), s);
    c.next += converted_count(m) as u64;
    s
}

fn clip_detail(s: &str) -> String {
    if s.len() <= MAX_DIFF_DETAIL {
        return s.to_string();
    }
    let mut end = MAX_DIFF_DETAIL;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n... [diff truncated]", &s[..end])
}

fn only_text_blocks(msg: &Value) -> Option<Value> {
    let blocks: Vec<Value> = msg["content"].as_array()?.iter().filter(|b| b["type"] == "text").cloned().collect();
    if blocks.iter().all(|b| b["text"].as_str().is_none_or(str::is_empty)) {
        return None;
    }
    let mut m = msg.clone();
    m["content"] = Value::Array(blocks);
    Some(m)
}

// ------------------------------------------------------------ processing

pub(crate) async fn process_event(ctx: &Arc<UiCtx>, ev: AgentEvent) {
    match ev {
        AgentEvent::RunStarted { run_id, session_id, model, parent_run_id, agent: _, mode: _ } => {
            ensure_run(ctx, &run_id, &session_id, parent_run_id.as_ref()).await;
            let mut frames = Vec::new();
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    r.model = model.clone();
                    frames.push(r.lifecycle("start", json!({})));
                    if let Some(m) = &model {
                        frames.push(r.lifecycle("model", json!({ "provider": m.provider, "model": m.model })));
                    }
                    frames.push(r.chat("status", json!({ "phase": "starting_model" })));
                }
            }
            if let Ok(Some(meta)) = ctx.deps.store.get_session(&session_id).await {
                ctx.emit_session_changed(&meta, "run-start").await;
            }
            for f in frames {
                ctx.emit(f);
            }
        }
        AgentEvent::TextDelta { run_id, session_id, text, .. } => {
            ensure_run(ctx, &run_id, &session_id, None).await;
            let mut out = None;
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    r.text.push_str(&text);
                    r.pending_text.push_str(&text);
                    if r.last_flush.elapsed() >= COALESCE {
                        out = r.flush_text();
                    }
                }
            }
            if let Some(f) = out {
                ctx.emit(f);
            }
        }
        AgentEvent::ThinkingDelta { run_id, session_id, text, .. } => {
            ensure_run(ctx, &run_id, &session_id, None).await;
            let mut out = None;
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    r.thinking.push_str(&text);
                    let cum = r.thinking.clone();
                    out = Some(r.agent("thinking", json!({ "delta": text, "text": cum })));
                }
            }
            if let Some(f) = out {
                ctx.emit(f);
            }
        }
        AgentEvent::ToolCallStarted { run_id, session_id, call_id, name, input, summary, .. } => {
            ensure_run(ctx, &run_id, &session_id, None).await;
            let mut frames = Vec::new();
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    frames.extend(r.flush_text());
                    r.tools.insert(call_id.clone(), name.clone());
                    r.open_tools.push(call_id.clone());
                    let args = if input.is_null() || input.as_object().is_some_and(|o| o.is_empty()) { json!({ "summary": summary }) } else { input };
                    let anchor = r.committed_len.max(r.text.len());
                    frames.push(r.agent("tool", json!({ "phase": "start", "toolCallId": call_id, "name": name, "args": args, "textLengthBeforeTool": anchor })));
                }
            }
            for f in frames {
                ctx.emit(f);
            }
        }
        AgentEvent::ToolCallProgress { run_id, session_id, call_id, text } => {
            ensure_run(ctx, &run_id, &session_id, None).await;
            let mut out = None;
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    let name = r.tools.get(&call_id).cloned().unwrap_or_default();
                    let buf = r.tool_buf.entry(call_id.clone()).or_default();
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(&text);
                    if buf.len() > MAX_TOOL_BUF {
                        let mut cut = buf.len() - MAX_TOOL_BUF;
                        while !buf.is_char_boundary(cut) {
                            cut += 1;
                        }
                        *buf = buf[cut..].to_string();
                    }
                    let content = buf.clone();
                    out = Some(r.agent("tool", json!({ "phase": "update", "toolCallId": call_id, "name": name, "partialResult": { "content": [{ "type": "text", "text": content }] } })));
                }
            }
            if let Some(f) = out {
                ctx.emit(f);
            }
        }
        AgentEvent::ToolCallFinished { run_id, session_id, call_id, output, is_error, metadata } => {
            ensure_run(ctx, &run_id, &session_id, None).await;
            let mut out = None;
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    let name = r.tools.get(&call_id).cloned().unwrap_or_default();
                    r.open_tools.retain(|c| c != &call_id);
                    r.tool_buf.remove(&call_id);
                    let mut result = json!({ "content": [{ "type": "text", "text": output }] });
                    if let Some(m) = metadata {
                        result["details"] = m;
                    }
                    // Why the tool did not run, so the UI can say "Denied" / "Blocked in Plan mode" instead of "failed".
                    let outcome = if !is_error {
                        None
                    } else if output.starts_with("The user denied permission") {
                        Some("denied")
                    } else if output.starts_with("Plan mode is active") {
                        Some("plan-blocked")
                    } else {
                        None
                    };
                    if let Some(o) = outcome {
                        if !result["details"].is_object() {
                            result["details"] = json!({});
                        }
                        result["details"]["polymindOutcome"] = json!(o);
                    }
                    out = Some(r.agent("tool", json!({ "phase": "result", "toolCallId": call_id, "name": name, "isError": is_error, "outcome": outcome, "result": result })));
                }
            }
            if let Some(f) = out {
                ctx.emit(f);
            }
        }
        AgentEvent::PermissionRequested { request } => on_permission_requested(ctx, request).await,
        AgentEvent::PermissionResolved { request_id, allowed } => {
            let info = lk(&ctx.approvals).remove(&request_id);
            if let Some(info) = info {
                ctx.emit_event(
                    &format!("{}.approval.resolved", info.kind.prefix()),
                    json!({ "id": request_id, "decision": if allowed { "allow-once" } else { "deny" }, "ts": now() }),
                );
                let mut out = None;
                {
                    let mut runs = lk(&ctx.runs);
                    if let Some(r) = runs.get_mut(&info.engine_run_id) {
                        out = Some(r.lifecycle("approval-resolved", json!({ "approvalId": request_id })));
                    }
                }
                if let Some(f) = out {
                    ctx.emit(f);
                }
            }
        }
        AgentEvent::MessageCompleted { session_id, message } => on_message_completed(ctx, session_id, message).await,
        AgentEvent::UsageUpdated { run_id, usage, model, .. } => {
            if let Some(r) = lk(&ctx.runs).get_mut(&run_id) {
                r.usage.add(&usage);
                r.model = Some(model);
            }
        }
        AgentEvent::ModelFallback { run_id, from, to, reason, .. } => {
            let mut frames = Vec::new();
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    frames.push(r.lifecycle("fallback", json!({ "from": from.to_string(), "to": to.to_string(), "reason": reason })));
                    frames.push(r.agent("notice", json!({ "phase": "warning", "message": format!("Switched {from} -> {to}: {reason}") })));
                    r.model = Some(to);
                }
            }
            for f in frames {
                ctx.emit(f);
            }
        }
        AgentEvent::SubAgentSpawned { child_session_id, .. } => {
            if let Ok(Some(meta)) = ctx.deps.store.get_session(&child_session_id).await {
                ctx.emit_session_changed(&meta, "created").await;
            }
        }
        AgentEvent::CheckpointCreated { session_id, .. } => {
            let key = ctx.key_for_id(&session_id).await;
            ctx.emit_event("sessions.changed", json!({ "sessionKey": key, "reason": "checkpoint", "ts": now() }));
        }
        AgentEvent::ModeChanged { session_id, .. } => {
            if let Ok(Some(meta)) = ctx.deps.store.get_session(&session_id).await {
                ctx.emit_session_changed(&meta, "patch").await;
            }
        }
        AgentEvent::RunFinished { run_id, session_id, stop_reason, error, usage } => {
            on_run_finished(ctx, run_id, session_id, stop_reason, error, usage).await;
        }
        AgentEvent::SessionUpdated { session } => {
            ctx.emit_session_changed(&session, "patch").await;
        }
        AgentEvent::Status { topic, payload } => {
            // POLYMIND: studio (live MCP server status / media job progress for the Studio page)
            if topic.starts_with("mcp") {
                // never forward the config (env values / headers are secrets): the UI re-reads `polymind.mcp.list`
                ctx.emit_event("polymind.mcp.status", json!({ "name": payload["config"]["name"], "state": payload["state"], "ts": now() }));
            } else if topic == "media_job" {
                ctx.emit_event("polymind.media.job", payload.clone());
            }
            if topic.starts_with("mcp") {
                ctx.emit_event("config.changed", json!({ "path": "", "changedPaths": ["mcp"], "hash": Value::Null, "ts": now() }));
            } else if topic == "catalog" || topic.starts_with("model") || topic.starts_with("provider") {
                ctx.emit_event("chat.metadata.changed", json!({ "agentId": MAIN_AGENT }));
            }
        }
        AgentEvent::Notice { level, message } => {
            let lower = message.to_lowercase();
            let mut out = None;
            {
                let mut runs = lk(&ctx.runs);
                let target = runs.values_mut().filter(|r| !r.terminal_sent).max_by_key(|r| r.started_at);
                if let Some(r) = target {
                    out = Some(if lower.contains("compact") {
                        r.agent("compaction", json!({ "phase": "end", "message": message }))
                    } else if level == NoticeLevel::Info {
                        r.agent("notice", json!({ "phase": "info", "message": message }))
                    } else {
                        r.agent("notice", json!({ "phase": "warning", "message": message }))
                    });
                }
            }
            if let Some(f) = out {
                ctx.emit(f);
            }
        }
    }
}

async fn on_permission_requested(ctx: &Arc<UiCtx>, req: PermissionRequest) {
    let meta = ctx.deps.store.get_session(&req.session_id).await.ok().flatten();
    let known = {
        let runs = lk(&ctx.runs);
        runs.get(&req.run_id).map(|r| (r.session_key.clone(), r.agent_id.clone(), r.oc_run_id.clone()))
    };
    let (key, agent, oc_run) = match known {
        Some(k) => k,
        None => {
            let key = ctx.key_for_id(&req.session_id).await;
            let agent = parse_key(&key).agent.unwrap_or_else(|| MAIN_AGENT.into());
            (key, agent, req.run_id.clone())
        }
    };
    let created = now();
    let expires = created + ctx.deps.gate.ttl_ms();
    let command = if req.summary.trim().is_empty() { format!("{} {}", req.tool, req.input) } else { req.summary.clone() };
    let allowed = json!(["allow-once", "allow-always", "deny"]);
    let (kind, request) = match &req.diff {
        Some(diff) if !diff.trim().is_empty() => (
            ApprovalKind::Plugin,
            json!({
                "title": command,
                "description": req.tool,
                "detail": clip_detail(diff),
                "severity": if req.risk == RiskLevel::Dangerous { "critical" } else { "warning" },
                "sessionKey": key, "agentId": agent, "runId": oc_run,
                "allowedDecisions": allowed, "hasReviewEvidence": true, "pluginId": "polymind", "toolName": req.tool,
            }),
        ),
        _ => {
            let mut r = json!({
                "command": command, "sessionKey": key, "agentId": agent, "runId": oc_run,
                "host": "gateway", "allowedDecisions": allowed, "acceptsNote": true, "toolName": req.tool,
                "risk": serde_json::to_value(req.risk).unwrap_or(Value::Null),
            });
            if let Some(c) = meta.as_ref().and_then(|m| m.cwd.as_ref()) {
                r["cwd"] = json!(c.display().to_string());
            }
            if req.risk == RiskLevel::Dangerous {
                r["warningText"] = json!("This action is classified as dangerous.");
            }
            (ApprovalKind::Exec, r)
        }
    };
    let payload = json!({ "id": req.id, "createdAtMs": created, "expiresAtMs": expires, "canDecide": true, "request": request });
    lk(&ctx.approvals).insert(
        req.id.clone(),
        ApprovalInfo {
            id: req.id.clone(),
            kind,
            payload: payload.clone(),
            engine_run_id: req.run_id.clone(),
            session_key: key.clone(),
            created_at: created,
            expires_at: expires,
            full_diff: req.diff.clone(),
        },
    );
    let wait = {
        let mut runs = lk(&ctx.runs);
        runs.get_mut(&req.run_id).map(|r| r.lifecycle("waiting-approval", json!({ "approvalId": req.id })))
    };
    if let Some(f) = wait {
        ctx.emit(f);
    }
    ctx.emit(OutFrame::new(&format!("{}.approval.requested", kind.prefix()), payload));
}

async fn on_message_completed(ctx: &Arc<UiCtx>, session_id: String, message: Message) {
    if message.role == Role::System {
        return;
    }
    let seq = seq_for(ctx, &session_id, &message).await;
    // owning run: latest active run of this session; user echoes belong to the pending send.
    let run_engine = run_id_for_session(ctx, &session_id);
    let pending_idem = lk(&ctx.pending).get(&session_id).and_then(|q| q.front().cloned());
    let known = {
        let runs = lk(&ctx.runs);
        run_engine.as_ref().and_then(|r| runs.get(r)).map(|r| (r.session_key.clone(), r.agent_id.clone(), r.oc_run_id.clone()))
    };
    let (key, agent, run_oc) = match known {
        Some((k, a, o)) => (k, a, Some(o)),
        None => {
            let key = ctx.key_for_id(&session_id).await;
            let agent = parse_key(&key).agent.unwrap_or_else(|| MAIN_AGENT.into());
            (key, agent, None)
        }
    };
    let oc_run = if message.role == Role::User { pending_idem.clone() } else { run_oc };
    if message.role == Role::User {
        if let Some(k) = &pending_idem {
            let mut m = lk(&ctx.user_idem);
            if m.len() > 5000 {
                m.clear();
            }
            m.insert(message.id.clone(), k.clone());
        }
    }
    let converted = convert_message(
        &message,
        &ConvertOpts {
            seq_start: seq,
            run_id: oc_run.clone(),
            idempotency_key: if message.role == Role::User { pending_idem.clone() } else { None },
            tool_result_max_chars: None,
        },
    );
    let mut frames = Vec::new();
    if message.role == Role::Assistant {
        if let Some(r) = run_engine.as_ref() {
            if let Some(st) = lk(&ctx.runs).get_mut(r) {
                frames.extend(st.flush_text());
            }
        }
    }
    let snapshot = ctx.row_snapshot(&session_id, &key, &agent);
    for (i, m) in converted.iter().enumerate() {
        let mut f = OutFrame::new(
            "session.message",
            json!({
                "sessionKey": key,
                "agentId": agent,
                "message": m,
                "messageId": m["__openclaw"]["id"],
                "messageSeq": seq + i as u64,
                "runId": oc_run,
                "session": snapshot,
            }),
        );
        f.run_key = oc_run.clone();
        frames.push(f);
    }
    if message.role == Role::Assistant {
        if let Some(r) = run_engine.as_ref() {
            if let Some(st) = lk(&ctx.runs).get_mut(r) {
                // The text of this assistant message is now committed to the transcript.
                st.committed_len = st.text.len();
                st.text.clear();
                st.pending_text.clear();
                if let Some(m) = converted.first() {
                    st.last_assistant = Some(m.clone());
                }
            }
        }
    }
    for f in frames {
        ctx.emit(f);
    }
}

async fn on_run_finished(ctx: &Arc<UiCtx>, run_id: String, session_id: String, stop: StopReason, error: Option<String>, usage: Option<Usage>) {
    ensure_run(ctx, &run_id, &session_id, None).await;
    let mut frames = Vec::new();
    let oc_run;
    let parent;
    let status: &'static str;
    {
        let mut runs = lk(&ctx.runs);
        let Some(mut r) = runs.remove(&run_id) else { return };
        oc_run = r.oc_run_id.clone();
        parent = r.parent.clone();
        frames.extend(r.flush_text());
        let usage = usage.filter(|u| u.input_tokens + u.output_tokens > 0).unwrap_or(r.usage);
        // pending tool cards are closed explicitly
        if stop == StopReason::Cancelled || error.is_some() {
            for c in std::mem::take(&mut r.open_tools) {
                let name = r.tools.get(&c).cloned().unwrap_or_default();
                let why = if stop == StopReason::Cancelled { "aborted" } else { "run failed" };
                frames.push(r.agent("tool", json!({ "phase": "result", "toolCallId": c, "name": name, "isError": true, "result": { "content": [{ "type": "text", "text": why }] } })));
            }
        }
        if let Some(e) = &error {
            status = "failed";
            frames.push(r.lifecycle("error", json!({ "message": e, "error": e })));
            let mut extra = json!({ "errorMessage": e, "errorKind": error_kind(e), "stopReason": "error" });
            if !r.text.is_empty() {
                extra["message"] = live_assistant(&r.text, now());
            }
            frames.push(r.chat("error", extra));
        } else if stop == StopReason::Cancelled {
            status = "killed";
            frames.push(r.lifecycle("end", json!({ "aborted": true })));
            let mut extra = json!({ "stopReason": "aborted" });
            if !r.text.is_empty() {
                let mut m = live_assistant(&r.text, now());
                m["stopReason"] = json!("aborted");
                extra["message"] = m;
            }
            frames.push(r.chat("aborted", extra));
        } else {
            status = "done";
            frames.push(r.lifecycle("end", json!({})));
            let mut extra = json!({ "usage": usage_json(&usage), "stopReason": stop_reason_wire(stop) });
            let mut msg = if !r.text.is_empty() {
                let mut m = live_assistant(&r.text, now());
                m["stopReason"] = json!("stop");
                Some(m)
            } else {
                r.last_assistant.as_ref().and_then(only_text_blocks)
            };
            if let (Some(m), Some(mo)) = (msg.as_mut(), r.model.as_ref()) {
                m["provider"] = json!(mo.provider);
                m["model"] = json!(mo.model);
                m["usage"] = usage_json(&usage);
            }
            if let Some(m) = msg {
                extra["message"] = m;
            }
            frames.push(r.chat("final", extra));
        }
        r.terminal_sent = true;
    }
    lk(&ctx.status).insert(session_id.clone(), SessionStatus { status, run_id: oc_run.clone(), error: error.clone() });
    ctx.remember_done(&oc_run);
    lk(&ctx.seq).remove(&session_id);
    for f in frames {
        ctx.emit(f);
    }
    if let Ok(Some(meta)) = ctx.deps.store.get_session(&session_id).await {
        ctx.emit_session_changed(&meta, "run-end").await;
    }
    if parent.is_none() {
        crate::send::drain_queue(ctx, &session_id).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_are_cumulative_and_seq_increases() {
        let mut r = RunState::new("R".into(), "s".into(), "agent:main:main".into(), "main".into(), None);
        r.text.push_str("Hel");
        r.pending_text.push_str("Hel");
        let f1 = r.flush_text().unwrap();
        r.text.push_str("lo");
        r.pending_text.push_str("lo");
        let f2 = r.flush_text().unwrap();
        assert_eq!(f1.payload["seq"], 0);
        assert_eq!(f2.payload["seq"], 1);
        assert_eq!(f2.payload["deltaText"], "lo");
        assert_eq!(f2.payload["message"]["content"][0]["text"], "Hello");
        assert_eq!(f2.payload["runId"], "R");
        assert_eq!(f2.payload["sessionKey"], "agent:main:main");
        assert!(r.flush_text().is_none());
    }

    #[test]
    fn agent_and_chat_seq_are_independent() {
        let mut r = RunState::new("R".into(), "s".into(), "k".into(), "main".into(), None);
        let a0 = r.lifecycle("start", json!({}));
        let c0 = r.chat("status", json!({"phase":"starting_model"}));
        let a1 = r.agent("tool", json!({"phase":"start"}));
        assert_eq!(a0.payload["seq"], 0);
        assert_eq!(a1.payload["seq"], 1);
        assert_eq!(c0.payload["seq"], 0);
        assert_eq!(a0.payload["data"]["phase"], "start");
    }

    #[test]
    fn final_message_keeps_only_text() {
        let m = json!({"role":"assistant","content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"ok"}]});
        let t = only_text_blocks(&m).unwrap();
        assert_eq!(t["content"].as_array().unwrap().len(), 1);
        assert!(only_text_blocks(&json!({"content":[{"type":"text","text":""}]})).is_none());
    }

    #[test]
    fn diff_detail_is_clipped_on_char_boundary() {
        let s = "é".repeat(MAX_DIFF_DETAIL);
        let c = clip_detail(&s);
        assert!(c.len() < s.len());
        assert!(c.ends_with("[diff truncated]"));
    }
}
