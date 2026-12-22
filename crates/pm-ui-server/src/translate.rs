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

// ---- notices of slash commands and friendly errors (POLYMIND)

use std::collections::HashSet;
use std::sync::Mutex;

/// Engine run ids of runs that only carry a slash command's answer (no model call of their own).
fn slash_runs() -> &'static Mutex<HashSet<String>> {
    static S: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Answer text of slash command runs (by UI run id), sent as a stored-style chat message when the run ends.
fn slash_notes() -> &'static Mutex<std::collections::HashMap<String, String>> {
    static S: std::sync::OnceLock<Mutex<std::collections::HashMap<String, String>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Notices the engine raised before its run existed (`/team` usage, `/model` hints, the file-restore warning of an
/// edited message ...), with their time and level.
fn pending_notices() -> &'static Mutex<Vec<(i64, NoticeLevel, String)>> {
    static S: std::sync::OnceLock<Mutex<Vec<(i64, NoticeLevel, String)>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

/// How old a stashed notice may be when a slash command's run picks it up.
const SLASH_NOTICE_WINDOW_MS: i64 = 5_000;
/// How old a stashed warning may be when an ordinary run picks it up (`edit_and_resend` warns, then starts its run).
const RUN_NOTICE_WINDOW_MS: i64 = 2_000;

/// Take the stashed notices a run that starts now should show. A slash command's run takes every fresh notice (they
/// are its answer); an ordinary top-level run takes only fresh warnings and errors, so a restore warning raised just
/// before it is not lost; a sub-agent's run takes nothing. Expired notices are dropped either way.
fn take_pending_notices(slash: bool, top_level: bool, now_ms: i64) -> Vec<(NoticeLevel, String)> {
    let within = |t: i64, window: i64| (0..window).contains(&(now_ms - t));
    let mut p = lk(pending_notices());
    if slash {
        return std::mem::take(&mut *p).into_iter().filter(|(t, _, _)| within(*t, SLASH_NOTICE_WINDOW_MS)).map(|(_, l, m)| (l, m)).collect();
    }
    p.retain(|(t, _, _)| within(*t, SLASH_NOTICE_WINDOW_MS));
    if !top_level {
        return Vec::new();
    }
    let (take, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut *p).into_iter().partition(|(t, l, _)| within(*t, RUN_NOTICE_WINDOW_MS) && *l != NoticeLevel::Info);
    *p = keep;
    take.into_iter().map(|(_, l, m)| (l, m)).collect()
}

/// Added to "Model switched to <ref>" when the provider of that model has no key yet.
const NO_KEY_SUFFIX: &str = ". No key is added for this model yet";

/// True when the most recently connected screen runs in Turkish.
pub(crate) fn prefers_turkish(ctx: &UiCtx) -> bool {
    crate::clients::list(&ctx.boot_id).iter().rev().find_map(|c| c.locale.as_deref()).is_some_and(|l| l.to_ascii_lowercase().starts_with("tr"))
}

/// A slash command's English notice, in the user's language.
pub(crate) fn slash_notice_text(msg: &str, tr: bool) -> String {
    if !tr {
        return msg.to_string();
    }
    let exact = [
        ("Nothing to compact yet.", "Henüz özetlenecek bir şey yok."),
        ("Conversation compacted: older turns were summarized.", "Sohbet özetlendi: eski konuşmalar kısaltıldı, bağlamda yer açıldı."),
        ("Nothing to carry over yet.", "Taşınacak bir şey yok. Önce biraz konuşun, sonra /newtask ile devam edin."),
        ("Usage: /council <question>", "Kullanım: /council <soru>"),
        ("Start a new chat to clear the context (this chat keeps its history).", "Bağlamı temizlemek için yeni bir sohbet başlatın (bu sohbet geçmişini korur)."),
        ("Usage: /deep-planning <what you want to build or change>", "Kullanım: /deep-planning <yapmak veya değiştirmek istediğiniz şey>"),
        (
            "Usage: /team [parallel|council|pipeline|coordinator] @agent1 @agent2 ... : task",
            "Kullanım: /team [parallel|council|pipeline|coordinator] @ajan1 @ajan2 ... : görev\nÖrnek: /team @claude @gemini : bu hatayı birlikte incele\nEn az bir ajan veya model (@ ile) ve bir görev yazmalısınız.",
        ),
    ];
    for (en, trm) in exact {
        if msg == en {
            return trm.to_string();
        }
    }
    if let Some(rest) = msg.strip_prefix("Compaction failed: ") {
        return format!("Özetleme başarısız oldu: {rest}");
    }
    if let Some(rest) = msg.strip_prefix("Model switched to ") {
        return match rest.split_once(NO_KEY_SUFFIX) {
            Some((model, _)) => format!("Model değiştirildi: {model}. Bu model için henüz anahtar eklenmedi: Hesaplar ve modeller altından ekleyin ya da başka bir model seçin."),
            None => format!("Model değiştirildi: {rest}"),
        };
    }
    if let Some(rest) = msg.strip_prefix(pm_engine::slash_text::NO_PROJECT) {
        return format!("Bu sohbetin proje klasörü yok. {} komutunu kullanmak için bir proje klasöründe sohbet başlatın.", rest.trim());
    }
    if let Some(rest) = msg.strip_prefix(pm_engine::slash_text::UNKNOWN_MODEL) {
        // "Unknown model 'x'. Did you mean: a, b?" / "... Use /model with ..."
        let (name, tail) = rest.split_once(". ").unwrap_or((rest, ""));
        let hint = if let Some(list) = tail.strip_prefix("Did you mean: ") {
            format!("Bunlardan biri mi: {}", list)
        } else {
            "/model ile bir @takma ad, auto ya da Ayarlar > Hesaplar ve modeller'deki bir sağlayıcı/model yazın.".to_string()
        };
        return format!("Bilinmeyen model{}. {hint}", name.trim_end_matches('.'));
    }
    if let Some(rest) = msg.strip_prefix("Usage: /model <alias or provider/model>. Aliases: ") {
        return format!("Kullanım: /model <takma ad veya sağlayıcı/model>. Takma adlar: {rest}");
    }
    if let Some(rest) = msg.strip_prefix("Commands:\n") {
        return format!("Komutlar:\n{rest}");
    }
    if let Some(rest) = msg.strip_prefix("Switched to ") {
        if let Some(mode) = rest.strip_suffix(" mode") {
            return format!("{mode} moduna geçildi");
        }
    }
    if msg.starts_with("New task created: ") {
        if let Some(title) = msg.split('"').nth(1) {
            return format!("Yeni görev oluşturuldu: \"{title}\". Kenar çubuğundan açıp bir mesaj göndererek devam edebilirsiniz.");
        }
    }
    engine_notice_text(msg).unwrap_or_else(|| msg.to_string())
}

/// Turkish for the notices the engine and the scheduler raise outside slash commands (edit, restore, compaction,
/// turn limit, model errors, automations). `None` = no translation known.
fn engine_notice_text(msg: &str) -> Option<String> {
    let exact = [
        (
            "Files changed after this message were not restored: no checkpoint from before them exists.",
            "Bu mesajdan sonra değişen dosyalar geri yüklenmedi: öncesine ait bir kontrol noktası yok.",
        ),
        ("Checkpoint restored", "Kontrol noktası geri yüklendi"),
        ("Conversation compacted to fit the context window", "Sohbet, bağlam penceresine sığması için özetlendi"),
    ];
    if let Some((_, t)) = exact.iter().find(|(en, _)| *en == msg) {
        return Some(t.to_string());
    }
    if let Some(rest) = msg.strip_prefix("Could not restore files before edit: ") {
        return Some(format!("Düzenlemeden önce dosyalar geri yüklenemedi: {rest}"));
    }
    if let Some(n) = turn_limit_of(msg) {
        return Some(format!("{n} turdan sonra durduruldu (sınıra ulaşıldı). Devam etmek için yeni bir mesaj gönderin."));
    }
    if let Some(rest) = msg.strip_prefix("Model error: ") {
        return Some(format!("Model hatası: {}", friendly_error(rest, true)));
    }
    if let Some(rest) = msg.strip_prefix("Automation '") {
        // "Automation '<name>' failed: <e>" / "Automation '<name>' delivery failed: <e>" (the error may contain quotes)
        if let Some((name, e)) = rest.split_once("' delivery failed: ") {
            return Some(format!("'{name}' otomasyonunun sonucu iletilemedi: {e}"));
        }
        if let Some((name, e)) = rest.split_once("' failed: ") {
            return Some(format!("'{name}' otomasyonu başarısız oldu: {e}"));
        }
    }
    None
}

/// `N` of the engine's "Stopped after N turns (limit reached). ..." message.
fn turn_limit_of(msg: &str) -> Option<u64> {
    let rest = msg.strip_prefix("Stopped after ")?;
    let (n, tail) = rest.split_once(' ')?;
    tail.starts_with("turns (limit reached)").then(|| n.parse().ok()).flatten()
}

/// The warning shown when the router moved a run to another model.
fn fallback_notice(from: &str, to: &str, reason: &str, tr: bool) -> String {
    if tr {
        format!("{from} yerine {to} modeline geçildi: {}", friendly_error(reason, true))
    } else {
        format!("Switched {from} -> {to}: {reason}")
    }
}

fn tags_of(msg: &str) -> Vec<String> {
    let Some(start) = msg.find('[') else { return vec![] };
    let Some(end) = msg[start..].find(']') else { return vec![] };
    msg[start + 1..start + end].split(',').map(|t| t.trim().trim_matches('"').to_string()).filter(|t| !t.is_empty()).collect()
}

/// Engine / router error text without internal jargon, with a hint on what to do.
pub(crate) fn friendly_error(msg: &str, tr: bool) -> String {
    if tr {
        if let Some(n) = turn_limit_of(msg) {
            return format!("{n} turdan sonra durduruldu (sınıra ulaşıldı). Devam etmek için yeni bir mesaj gönderin.");
        }
    }
    let l = msg.to_lowercase();
    if l.contains("passed the routing filters") {
        return if tr {
            "Seçtiğiniz model bu sohbeti işleyemiyor: görselleri okuyamıyor, araç desteği yok ya da şu an kullanılamıyor. Görselli bir sohbette görsel destekli bir model seçin ya da modeli Otomatik'e alın.".into()
        } else {
            "The model you picked cannot handle this chat: it may not read images, may lack tool support, or is unavailable right now. In a chat with images pick a model that supports them, or switch back to Auto.".into()
        };
    }
    if l.contains("no usable model matches") {
        let tags = tags_of(msg);
        let tools = l.contains("tool support");
        let vision = l.contains("vision");
        let local = tags.iter().any(|t| t == "local");
        let mut extra_tr = String::new();
        let mut extra_en = String::new();
        if tools {
            extra_tr.push_str(" Araç desteği olan bir model gerekiyor.");
            extra_en.push_str(" A model with tool support is required.");
        }
        if vision {
            extra_tr.push_str(" Görselleri okuyabilen bir model gerekiyor.");
            extra_en.push_str(" A model that can read images is required.");
        }
        return match (local, tr) {
            (true, true) => format!("Yerel model bulunamadı. Ayarlar'dan bir yerel çalışma zamanı başlatın ve bir model indirin, sonra tekrar deneyin.{extra_tr}"),
            (true, false) => format!("No local model is available. Start a local runtime in Settings and download a model, then try again.{extra_en}"),
            (false, true) => {
                let what = if tags.is_empty() { String::new() } else { format!(" ({})", tags.join(", ")) };
                format!("İsteğinize uyan kullanılabilir bir model yok{what}. Ayarlar'dan bir sağlayıcıyı etkinleştirip anahtar ekleyin ya da yerel bir çalışma zamanı başlatın.{extra_tr}")
            }
            (false, false) => {
                let what = if tags.is_empty() { String::new() } else { format!(" ({})", tags.join(", ")) };
                format!("No usable model matches your request{what}. Enable a provider and add a key in Settings, or start a local runtime.{extra_en}")
            }
        };
    }
    msg.to_string()
}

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
    /// Risk is Dangerous (event severity `critical`): a phone without `approveDangerous` needs the desktop to confirm.
    pub dangerous: bool,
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

/// Consume events until the hub is dropped. Spawned by `UiServer::start` (which cancels it on stop and keeps `rx`).
pub(crate) async fn run_loop(ctx: Arc<UiCtx>, rx: &mut UnboundedReceiver<AgentEvent>) {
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
            // A run without a model is a slash command: its notices become the answer text of the run.
            let slash = model.is_none() && parent_run_id.is_none();
            let tr = prefers_turkish(ctx);
            if slash {
                lk(slash_runs()).insert(run_id.clone());
            }
            let early = take_pending_notices(slash, parent_run_id.is_none(), now());
            let mut frames = Vec::new();
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    if slash {
                        for (_, m) in &early {
                            append_note(r, &slash_notice_text(m, tr));
                        }
                    }
                    r.model = model.clone();
                    frames.push(r.lifecycle("start", json!({})));
                    if let Some(m) = &model {
                        frames.push(r.lifecycle("model", json!({ "provider": m.provider, "model": m.model })));
                    }
                    frames.push(r.chat("status", json!({ "phase": "starting_model" })));
                    if !slash {
                        for (_, m) in &early {
                            frames.push(r.agent("notice", json!({ "phase": "warning", "message": slash_notice_text(m, tr) })));
                        }
                    }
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
            // answered some other way (desktop window, run cancelled, expiry): a waiting phone confirmation is moot
            crate::methods::close_confirmation(ctx, &request_id, crate::remote::ConfirmEnd::Closed);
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
            let tr = prefers_turkish(ctx);
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    frames.push(r.lifecycle("fallback", json!({ "from": from.to_string(), "to": to.to_string(), "reason": reason })));
                    frames.push(r.agent("notice", json!({ "phase": "warning", "message": fallback_notice(&from.to_string(), &to.to_string(), &reason, tr) })));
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
            // `/model provider/x` to a provider without a key: say so now, not when the next message fails
            let message = match message.strip_prefix("Model switched to ").and_then(|r| r.split_once('/')) {
                Some((provider, _)) => {
                    let no_key = ctx
                        .deps
                        .router
                        .list_providers()
                        .await
                        .iter()
                        .any(|s| s.config.id == provider && s.health == ProviderHealth::NoKey);
                    if no_key {
                        format!("{message}{NO_KEY_SUFFIX}: add one under Accounts & models, or pick another model.")
                    } else {
                        message
                    }
                }
                None => message,
            };
            let lower = message.to_lowercase();
            let tr = prefers_turkish(ctx);
            let mut out = None;
            let mut stash = false;
            {
                let mut runs = lk(&ctx.runs);
                let slash = lk(slash_runs()).clone();
                let target = runs.iter_mut().filter(|(_, r)| !r.terminal_sent).max_by_key(|(_, r)| r.started_at);
                match target {
                    Some((k, r)) if slash.contains(k) => append_note(r, &slash_notice_text(&message, tr)),
                    Some((_, r)) => {
                        let shown = slash_notice_text(&message, tr);
                        out = Some(if lower.contains("compact") {
                            r.agent("compaction", json!({ "phase": "end", "message": shown }))
                        } else if level == NoticeLevel::Info {
                            r.agent("notice", json!({ "phase": "info", "message": shown }))
                        } else {
                            r.agent("notice", json!({ "phase": "warning", "message": shown }))
                        });
                    }
                    None => stash = true,
                }
            }
            if stash {
                let mut p = lk(pending_notices());
                p.push((now(), level, message));
                if p.len() > 8 {
                    p.remove(0);
                }
            }
            if let Some(f) = out {
                ctx.emit(f);
            }
        }
    }
}

/// Add a slash command's notice to the answer of its run. It is not streamed: when the run ends it is sent as one
/// message marked `__polymindNote`, which the chat keeps on screen although it is not part of the transcript.
fn append_note(r: &mut RunState, note: &str) {
    let mut notes = lk(slash_notes());
    let text = notes.entry(r.oc_run_id.clone()).or_default();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(note);
}

/// What an edit will change, as a small diff, built from the tool input when the engine could not preview the file.
fn input_preview(tool: &str, input: &Value) -> Option<String> {
    fn lines(prefix: char, text: &str, out: &mut String) {
        for l in text.lines().take(40) {
            out.push(prefix);
            out.push_str(l);
            out.push('\n');
        }
        if text.lines().count() > 40 {
            out.push_str(&format!("{prefix}... ({} more lines)\n", text.lines().count() - 40));
        }
    }
    let path = input.get("path").and_then(Value::as_str)?;
    let mut out = String::new();
    let mut body = String::new();
    let (mut removed, mut added) = (0usize, 0usize);
    match tool {
        "write_file" => {
            let content = input.get("content").and_then(Value::as_str)?;
            added = content.lines().count().min(41);
            lines('+', content, &mut body);
        }
        "edit_file" => {
            let mut ops: Vec<(String, String)> = Vec::new();
            if let Some(old) = input.get("old_string").and_then(Value::as_str) {
                ops.push((old.to_string(), input.get("new_string").and_then(Value::as_str).unwrap_or_default().to_string()));
            }
            for e in input.get("edits").and_then(Value::as_array).into_iter().flatten() {
                if let Some(old) = e.get("old_string").and_then(Value::as_str) {
                    ops.push((old.to_string(), e.get("new_string").and_then(Value::as_str).unwrap_or_default().to_string()));
                }
            }
            if ops.is_empty() {
                return None;
            }
            for (old, new) in ops {
                removed += old.lines().count().min(41);
                added += new.lines().count().min(41);
                lines('-', &old, &mut body);
                lines('+', &new, &mut body);
            }
        }
        _ => return None,
    }
    out.push_str(&format!("--- {path}\n+++ {path}\n@@ -1,{removed} +1,{added} @@\n"));
    out.push_str(&body);
    Some(out)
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
            if let Some(d) = input_preview(&req.tool, &req.input) {
                r["detail"] = json!(clip_detail(&d));
            }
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
            dangerous: req.risk == RiskLevel::Dangerous,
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
    // push hint for paired phones (no content, see docs/REMOTE_ACCESS.md section 6)
    ctx.remote().notify("approval");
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
    lk(slash_runs()).remove(&run_id);
    let tr = prefers_turkish(ctx);
    let error = error.map(|e| friendly_error(&e, tr));
    let mut frames = Vec::new();
    let oc_run;
    let parent;
    let status: &'static str;
    {
        let mut runs = lk(&ctx.runs);
        let Some(mut r) = runs.remove(&run_id) else { return };
        oc_run = r.oc_run_id.clone();
        parent = r.parent.clone();
        if let Some(note) = lk(slash_notes()).remove(&oc_run) {
            if error.is_none() && stop != StopReason::Cancelled {
                // like a `chat.inject` message: kept by the chat across history reloads (see __polymindNote)
                let id = uuid::Uuid::new_v4().simple().to_string();
                let mut m = live_assistant(&note, now());
                m["__polymindNote"] = json!(true);
                m["__openclaw"] = json!({ "id": id });
                frames.push(OutFrame::new(
                    "chat",
                    json!({ "runId": format!("inject-{id}"), "sessionKey": r.session_key, "agentId": r.agent_id, "seq": 0, "state": "final", "message": m }),
                ));
            } else {
                if !r.text.is_empty() {
                    r.text.push_str("\n\n");
                    r.pending_text.push_str("\n\n");
                }
                r.text.push_str(&note);
                r.pending_text.push_str(&note);
            }
        }
        frames.extend(r.flush_text());
        let usage = usage.filter(|u| u.input_tokens > 0 || u.output_tokens > 0).unwrap_or(r.usage);
        // pending tool cards are closed explicitly
        if stop == StopReason::Cancelled || error.is_some() {
            for c in std::mem::take(&mut r.open_tools) {
                let name = r.tools.get(&c).cloned().unwrap_or_default();
                let why = match (stop == StopReason::Cancelled, tr) {
                    (true, false) => "aborted",
                    (true, true) => "durduruldu",
                    (false, false) => "run failed",
                    (false, true) => "çalışma başarısız oldu",
                };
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
    fn slash_notices_follow_the_language() {
        assert_eq!(slash_notice_text("Nothing to compact yet.", false), "Nothing to compact yet.");
        assert_eq!(slash_notice_text("Nothing to compact yet.", true), "Henüz özetlenecek bir şey yok.");
        assert!(slash_notice_text("Usage: /team [parallel|council|pipeline|coordinator] @agent1 @agent2 ... : task", true).contains("Örnek: /team"));
        assert_eq!(slash_notice_text("Switched to PLAN mode", true), "PLAN moduna geçildi");
        assert_eq!(slash_notice_text("something else", true), "something else");
    }

    #[test]
    fn engine_notices_follow_the_language() {
        let none = "Files changed after this message were not restored: no checkpoint from before them exists.";
        assert_eq!(slash_notice_text(none, false), none);
        assert!(slash_notice_text(none, true).starts_with("Bu mesajdan sonra değişen dosyalar geri yüklenmedi"));
        assert_eq!(slash_notice_text("Could not restore files before edit: disk full", true), "Düzenlemeden önce dosyalar geri yüklenemedi: disk full");
        let limit = "Stopped after 50 turns (limit reached). Send another message to continue.";
        assert!(slash_notice_text(limit, true).starts_with("50 turdan sonra durduruldu"));
        assert!(friendly_error(limit, true).starts_with("50 turdan sonra durduruldu"));
        assert_eq!(friendly_error(limit, false), limit);
        assert_eq!(turn_limit_of("Stopped after many turns (limit reached)."), None);
        assert_eq!(slash_notice_text("Automation 'Günlük özet' failed: timeout", true), "'Günlük özet' otomasyonu başarısız oldu: timeout");
        assert_eq!(
            slash_notice_text("Automation 'x' delivery failed: webhook 'y' failed: 500", true),
            "'x' otomasyonunun sonucu iletilemedi: webhook 'y' failed: 500"
        );
        assert_eq!(slash_notice_text("Model error: boom", true), "Model hatası: boom");
        assert_eq!(slash_notice_text("Conversation compacted to fit the context window", true), "Sohbet, bağlam penceresine sığması için özetlendi");
        assert_eq!(slash_notice_text("Model error: boom", false), "Model error: boom");
    }

    #[test]
    fn stashed_notices_reach_the_next_run() {
        // far from the real clock, so notices other tests stash meanwhile (stamped with `now()`) never match
        let t0 = 1_000_000;
        let stash = |at: i64, l: NoticeLevel, m: &str| lk(pending_notices()).push((at, l, m.to_string()));
        lk(pending_notices()).clear();
        // `edit_and_resend` warns, then starts an ordinary run right away: the warning must not be dropped
        stash(t0, NoticeLevel::Warn, "restore warning");
        stash(t0, NoticeLevel::Info, "Checkpoint restored");
        assert!(take_pending_notices(false, false, t0 + 10).is_empty(), "a sub-agent's run takes nothing");
        let got = take_pending_notices(false, true, t0 + 10);
        assert_eq!(got.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>(), ["restore warning"]);
        assert!(take_pending_notices(false, true, t0 + 20).is_empty(), "taken once");
        // the info notice stays for a slash command's run, which takes everything fresh
        assert_eq!(take_pending_notices(true, true, t0 + 30).len(), 1);
        // old notices are dropped
        stash(t0, NoticeLevel::Error, "old");
        assert!(take_pending_notices(false, true, t0 + RUN_NOTICE_WINDOW_MS + 1).is_empty());
        assert!(take_pending_notices(true, true, t0 + SLASH_NOTICE_WINDOW_MS + 1).is_empty());
    }

    #[test]
    fn fallback_notice_follows_the_language() {
        assert_eq!(fallback_notice("a/x", "b/y", "rate limited", false), "Switched a/x -> b/y: rate limited");
        let t = fallback_notice("a/x", "b/y", "rate limited", true);
        assert!(t.starts_with("a/x yerine b/y modeline geçildi") && !t.contains("Switched"), "{t}");
    }

    #[test]
    fn routing_errors_lose_their_jargon() {
        let raw = "Model error: model not found: none of the requested models passed the routing filters (only/ignore/free-only/capabilities)";
        for tr in [false, true] {
            let t = friendly_error(raw, tr);
            assert!(!t.contains("routing filters") && !t.contains("only/ignore"), "{t}");
        }
        assert!(friendly_error(raw, false).contains("images"));
        let local = "model not found: no usable model matches tags [\"local\"] + tool support. Enable a provider and add a key (or start a local runtime) in Settings.";
        let t = friendly_error(local, true);
        assert!(t.starts_with("Yerel model bulunamadı") && !t.contains("[\""), "{t}");
        assert!(friendly_error(local, false).starts_with("No local model"));
        assert_eq!(friendly_error("boom", true), "boom");
    }

    #[test]
    fn edit_input_becomes_a_small_diff() {
        let d = input_preview("edit_file", &json!({ "path": "src/a.rs", "old_string": "port: 8080", "new_string": "port: 3000" })).unwrap();
        assert!(d.starts_with("--- src/a.rs\n+++ src/a.rs\n@@ -1,1 +1,1 @@\n"));
        assert!(d.contains("-port: 8080\n+port: 3000\n"));
        let w = input_preview("write_file", &json!({ "path": "n.txt", "content": "a\nb" })).unwrap();
        assert!(w.contains("@@ -1,0 +1,2 @@") && w.ends_with("+a\n+b\n"));
        assert!(input_preview("bash", &json!({ "command": "ls" })).is_none());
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
