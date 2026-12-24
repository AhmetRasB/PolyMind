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

/// A server-made text in both UI languages.
#[derive(Debug, Clone, Default)]
struct BothTexts {
    en: String,
    tr: String,
}

impl BothTexts {
    fn get(&self, turkish: bool) -> &str {
        if turkish { &self.tr } else { &self.en }
    }
}

/// Answer text of slash command runs (by UI run id), sent as a stored-style chat message when the run ends.
fn slash_notes() -> &'static Mutex<std::collections::HashMap<String, BothTexts>> {
    static S: std::sync::OnceLock<Mutex<std::collections::HashMap<String, BothTexts>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Notices the engine raised for a run before that run started (the file-restore warning of an edited message), by
/// engine run id, with their time and level.
type PendingNotices = std::collections::HashMap<String, Vec<(i64, NoticeLevel, String)>>;
fn pending_notices() -> &'static Mutex<PendingNotices> {
    static S: std::sync::OnceLock<Mutex<PendingNotices>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// A notice kept for a run that has not started after this long is dropped: the run never came.
const RUN_NOTICE_WINDOW_MS: i64 = 60_000;

/// Take the notices kept for the run that starts now. Expired ones of other runs are dropped.
fn take_pending_notices(run_id: &str, now_ms: i64) -> Vec<(NoticeLevel, String)> {
    let mut p = lk(pending_notices());
    let mine = p.remove(run_id).unwrap_or_default();
    p.retain(|_, v| v.iter().any(|(t, _, _)| now_ms - t < RUN_NOTICE_WINDOW_MS));
    mine.into_iter().map(|(_, l, m)| (l, m)).collect()
}

/// Added to "Model switched to <ref>" when the provider of that model has no key yet.
const NO_KEY_SUFFIX: &str = ". No key is added for this model yet";

tokio::task_local! {
    /// The language of the connection whose request is being handled (set by `conn.rs` around each method call).
    static REQUEST_TURKISH: bool;
    /// The connection whose request is being handled (set by `conn.rs` around each method call).
    static REQUEST_CONNECTION: String;
}

/// Run `fut` (one RPC method call) as a request of the connection `conn_id`.
pub(crate) async fn with_request_connection<F: std::future::Future>(conn_id: String, fut: F) -> F::Output {
    REQUEST_CONNECTION.scope(conn_id, fut).await
}

/// The connection that sent the current request; `None` outside a request.
pub(crate) fn request_connection() -> Option<String> {
    REQUEST_CONNECTION.try_with(Clone::clone).ok()
}

/// Run `fut` (one RPC method call) in the language of the connection that sent it: errors and texts a method builds
/// follow that window, not the window that connected last.
pub(crate) async fn with_request_language<F: std::future::Future>(turkish: bool, fut: F) -> F::Output {
    REQUEST_TURKISH.scope(turkish, fut).await
}

/// True when the screen that sent the current request runs in Turkish; outside a request (events broadcast to every
/// window), when the most recently connected screen does.
pub(crate) fn prefers_turkish(ctx: &UiCtx) -> bool {
    if let Ok(tr) = REQUEST_TURKISH.try_with(|t| *t) {
        return tr;
    }
    crate::clients::list(&ctx.boot_id).iter().rev().find_map(|c| c.locale.as_deref()).is_some_and(|l| l.to_ascii_lowercase().starts_with("tr"))
}

/// A slash command's English notice, in the user's language.
pub(crate) fn slash_notice_text(msg: &str, tr: bool) -> String {
    notice_text(msg, tr, &LimitInfo::from_text(msg))
}

/// [`slash_notice_text`] with what is known about the rate limit the notice reports.
fn notice_text(msg: &str, tr: bool, limit: &LimitInfo) -> String {
    // S1-29: a failed model call reads as a plain sentence in every language, without the provider's own text
    if let Some(rest) = msg.strip_prefix("Model error: ") {
        if let Some(f) = provider_failure(rest) {
            return f.text(tr, limit);
        }
    }
    if let Some(f) = msg.strip_prefix("Compaction failed: ").and_then(provider_failure) {
        return format!("{}{}", if tr { "Özetleme başarısız oldu: " } else { "Compaction failed: " }, f.text(tr, limit));
    }
    // failures quote the provider: redact them whatever the language
    let scrubbed;
    let msg = if ["Model error: ", "Compaction failed: ", "Automation '", "Could not restore files"].iter().any(|p| msg.starts_with(p)) {
        scrubbed = pm_types::scrub_account_ids(msg);
        scrubbed.as_str()
    } else {
        msg
    };
    if !tr {
        // "Automation '<name>' failed: <e>": the error may be a provider's
        if let Some((head, e)) = msg.split_once("' failed: ").filter(|(h, _)| h.starts_with("Automation '") && !h.contains("' delivery")) {
            if let Some(f) = provider_failure(e) {
                return format!("{head}' failed: {}", f.text(false, limit));
            }
        }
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
        (pm_engine::slash_text::STOPPED, "Çalışan yanıt durduruldu."),
        (pm_engine::slash_text::NOTHING_TO_STOP, "Bu sohbette çalışan bir yanıt yok."),
    ];
    if let Some(name) = msg.strip_prefix(pm_engine::slash_text::UNKNOWN_COMMAND).and_then(|r| r.strip_suffix(". Type /help to see the commands.")) {
        return format!("Bilinmeyen komut: /{name}. Komutları görmek için /help yazın.");
    }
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
        let lines: Vec<String> = rest.lines().map(help_line_tr).collect();
        return format!("Komutlar:\n{}", lines.join("\n"));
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

/// Turkish descriptions of pm-engine's built-in commands (slash.rs BUILTINS), by name and English text. A workflow or
/// skill with the same name keeps its own description: only the exact built-in text is replaced.
const BUILTIN_HELP_TR: &[(&str, &str, &str)] = &[
    ("plan", "Switch to Plan mode (read-only exploration)", "Plan moduna geç (yalnızca okuyarak inceleme)"),
    ("act", "Switch to Act mode (execute)", "Uygulama moduna geç (çalıştır)"),
    ("compact", "Summarize older turns to free context (alias /smol)", "Bağlamda yer açmak için eski konuşmaları özetle (diğer adı /smol)"),
    ("smol", "Alias of /compact", "/compact komutunun diğer adı"),
    ("clear", "Start fresh: open a new chat", "Baştan başla: yeni bir sohbet aç"),
    ("deep-planning", "Explore the codebase thoroughly and write an implementation plan", "Kod tabanını ayrıntılı incele ve bir uygulama planı yaz"),
    ("newtask", "Summarize this chat into a new sub-chat", "Bu sohbeti özetleyip yeni bir alt sohbet başlat"),
    ("review", "Review the uncommitted git changes", "Commit edilmemiş git değişikliklerini incele"),
    ("init", "Create AGENTS.md from the codebase", "Kod tabanından AGENTS.md oluştur"),
    ("model", "Switch this chat's model: /model <alias or provider/model>", "Bu sohbetin modelini değiştir: /model <takma ad veya sağlayıcı/model>"),
    ("council", "Ask several models and compare: /council <question>", "Birkaç modele sorup karşılaştır: /council <soru>"),
    ("team", "Run an agent team: /team [parallel|council|pipeline|coordinator] @a @b : task", "Bir ajan ekibi çalıştır: /team [parallel|council|pipeline|coordinator] @a @b : görev"),
    ("stop", "Stop the reply that is running in this chat", "Bu sohbette çalışan yanıtı durdur"),
    ("help", "List available commands", "Kullanılabilir komutları listele"),
];

/// One `/name - description` line of the `/help` answer in Turkish (built-in commands only).
fn help_line_tr(line: &str) -> String {
    let tr = line.strip_prefix('/').and_then(|l| l.split_once(" - ")).and_then(|(name, desc)| {
        BUILTIN_HELP_TR.iter().find(|(n, en, _)| *n == name && *en == desc).map(|(_, _, t)| format!("/{name} - {t}"))
    });
    tr.unwrap_or_else(|| line.to_string())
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
    // team / sub-agent errors (orchestrate), as `PmError::Invalid` prints them
    let bare = msg.strip_prefix("invalid: ").unwrap_or(msg);
    if let Some(rest) = bare.strip_prefix("unknown team member '") {
        return Some(format!("Bilinmeyen ekip üyesi '{}'. @ ile bir takma ad, ajan ya da sağlayıcı/model yazın.", rest.trim_end_matches('\'')));
    }
    if bare == "a team needs at least one member" || bare == "empty team" {
        return Some("Ekipte en az bir üye (@ajan veya @model) olmalı.".into());
    }
    if let Some(rest) = bare.strip_prefix("maximum sub-agent depth (") {
        let n = rest.split(')').next().unwrap_or("");
        return Some(format!("Alt ajan derinlik sınırına ({n}) ulaşıldı: bir alt ajan daha fazla alt ajan başlatamaz."));
    }
    if let Some(rest) = bare.strip_prefix("skill '") {
        if let Some((name, list)) = rest.split_once("' not found. Available: ") {
            return Some(format!("'{name}' becerisi bulunamadı. Kullanılabilenler: {list}"));
        }
    }
    if let Some(rest) = msg.strip_prefix("Automation '") {
        // "Automation '<name>' failed: <e>" / "Automation '<name>' delivery failed: <e>" (the error may contain quotes)
        if let Some((name, e)) = rest.split_once("' delivery failed: ") {
            return Some(format!("'{name}' otomasyonunun sonucu iletilemedi: {e}"));
        }
        if let Some((name, e)) = rest.split_once("' failed: ") {
            let e = pm_gateway::Gateway::run_refusal(e, true).map_or_else(|| friendly_error(e, true), |(_, text)| text);
            return Some(format!("'{name}' otomasyonu başarısız oldu: {e}"));
        }
    }
    None
}

/// Stable code of a known slash or team notice, so a client can react without matching English text. `None` =
/// a free-form notice.
pub(crate) fn notice_code(msg: &str) -> Option<&'static str> {
    let bare = msg.strip_prefix("invalid: ").unwrap_or(msg);
    let codes: [(&str, &str); 16] = [
        ("Usage: /", "slash_usage"),
        (pm_engine::slash_text::STOPPED, "stopped"),
        (pm_engine::slash_text::NOTHING_TO_STOP, "nothing_to_stop"),
        ("Nothing to compact yet.", "nothing_to_compact"),
        ("Conversation compacted", "compacted"),
        ("Compaction failed: ", "compaction_failed"),
        ("Nothing to carry over yet.", "nothing_to_carry_over"),
        ("Model switched to ", "model_switched"),
        ("Switched to ", "mode_switched"),
        ("New task created: ", "new_task_created"),
        ("Start a new chat to clear the context", "clear_needs_new_chat"),
        ("unknown team member '", "unknown_team_member"),
        ("a team needs at least one member", "team_empty"),
        ("empty team", "team_empty"),
        ("maximum sub-agent depth (", "agent_depth_limit"),
        ("skill '", "skill_not_found"),
    ];
    if bare.starts_with(pm_engine::slash_text::NO_PROJECT) {
        return Some("no_project_folder");
    }
    if bare.starts_with(pm_engine::slash_text::UNKNOWN_COMMAND) {
        return Some("unknown_command");
    }
    if bare.starts_with(pm_engine::slash_text::UNKNOWN_MODEL) {
        return Some("unknown_model");
    }
    if turn_limit_of(bare).is_some() {
        return Some("turn_limit");
    }
    if bare.starts_with("skill '") && !bare.contains("' not found") {
        return None;
    }
    codes.iter().find(|(p, _)| bare.starts_with(p)).map(|(_, c)| *c)
}

/// `N` of the engine's "Stopped after N turns (limit reached). ..." message.
fn turn_limit_of(msg: &str) -> Option<u64> {
    let rest = msg.strip_prefix("Stopped after ")?;
    let (n, tail) = rest.split_once(' ')?;
    tail.starts_with("turns (limit reached)").then(|| n.parse().ok()).flatten()
}

/// A fallback the router reported without a run id (it does not know the run).
#[derive(Debug, Clone)]
struct RouterFallback {
    at: Instant,
    from: ModelRef,
    to: ModelRef,
    code: &'static str,
    /// Some run already took it (several runs at once: it waits for the run whose answer comes from `to`).
    claimed: bool,
}

/// Recent run-less router fallbacks. The engine's own event for the same switch (with the run id, but only a generic
/// reason) picks the code up from here, and an Auto run (the engine cannot tell it switched) claims the switch when
/// its answer arrives from the model the router switched to.
fn router_fallbacks() -> &'static Mutex<Vec<RouterFallback>> {
    static S: std::sync::OnceLock<Mutex<Vec<RouterFallback>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

/// Unclaimed router fallbacks that end at `answered`, oldest first (a -> b, b -> c for `c`), marked as claimed.
fn claim_router_chain(answered: &ModelRef) -> Vec<(ModelRef, ModelRef, &'static str)> {
    let mut stash = lk(router_fallbacks());
    stash.retain(|f| f.at.elapsed() < ROUTER_FALLBACK_WINDOW);
    let mut chain = Vec::new();
    let mut want = answered.clone();
    while let Some(f) = stash.iter_mut().rev().find(|f| !f.claimed && f.to == want) {
        f.claimed = true;
        chain.push((f.from.clone(), f.to.clone(), f.code));
        want = f.from.clone();
        if chain.len() > 8 {
            break;
        }
    }
    chain.reverse();
    chain
}

/// How long a run-less router fallback may wait for the engine's event of the same switch.
const ROUTER_FALLBACK_WINDOW: Duration = Duration::from_secs(120);

/// The warning line of an approval card, by `warningCode`, in the reader's language.
pub(crate) fn approval_warning_text(code: &str, turkish: bool) -> &'static str {
    match (code, turkish) {
        ("dangerous", true) => "Bu işlem tehlikeli olarak sınıflandırıldı.",
        _ => "This action is classified as dangerous.",
    }
}

/// An approval request as one reader sees it: the warning follows that reader's language (a phone in Turkish gets
/// Turkish while the computer shows English).
pub(crate) fn localize_approval_payload(payload: &Value, turkish: bool) -> Value {
    let mut p = payload.clone();
    if let Some(code) = p["request"]["warningCode"].as_str().map(str::to_string) {
        p["request"]["warningText"] = json!(approval_warning_text(&code, turkish));
    }
    p
}

/// `f` with its payload also in the other language: `edit` turns a copy of the payload (in Turkish when `tr`) into
/// the other language. Each connection then gets the one in its own language (S2-77).
pub(crate) fn in_both(f: OutFrame, tr: bool, edit: impl FnOnce(&mut Value)) -> OutFrame {
    let mut other = f.payload.clone();
    edit(&mut other);
    if other == f.payload {
        f
    } else {
        f.with_other_language(tr, other)
    }
}

/// The model switch of a run: asked-for model, the one answering now, why.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RouteNote {
    pub from: ModelRef,
    pub to: ModelRef,
    pub code: &'static str,
    /// Not yet written to the next assistant message of the run.
    pub unsaved: bool,
    /// Every switch of the run in order (a -> b, b -> c), each with its own reason.
    pub hops: Vec<(ModelRef, ModelRef, &'static str)>,
}

impl RouteNote {
    fn new(from: &ModelRef, to: &ModelRef, code: &'static str) -> Self {
        Self { from: from.clone(), to: to.clone(), code, unsaved: true, hops: vec![(from.clone(), to.clone(), code)] }
    }

    fn stored(&self) -> Value {
        let hops: Vec<Value> = self.hops.iter().map(|(f, t, c)| json!({ "from": f.to_string(), "to": t.to_string(), "reasonCode": c })).collect();
        json!({ "from": self.from.to_string(), "to": self.to.to_string(), "reasonCode": self.code, "hops": hops })
    }
}

/// Fold one fallback event into the run's note. Returns whether the user should be told (a new or longer switch;
/// the engine's repeat of a switch the router already reported is not news).
fn merge_route(note: &mut Option<RouteNote>, from: &ModelRef, to: &ModelRef, code: &'static str) -> bool {
    match note {
        Some(n) if &n.from == from && &n.to == to => {
            if n.code == "unavailable" && code != "unavailable" {
                n.code = code;
                n.unsaved = true;
            }
            // the same switch reported twice (router, then engine): the hop learns the real reason
            if let Some(h) = n.hops.iter_mut().find(|h| &h.0 == from && &h.1 == to).filter(|h| h.2 == "unavailable" && code != "unavailable") {
                h.2 = code;
                n.unsaved = true;
            }
            false
        }
        // the engine repeats one hop of a longer chain the router already reported
        Some(n) if n.hops.iter().any(|h| &h.0 == from && &h.1 == to) => {
            if let Some(h) = n.hops.iter_mut().find(|h| &h.0 == from && &h.1 == to).filter(|h| h.2 == "unavailable" && code != "unavailable") {
                h.2 = code;
                n.unsaved = true;
            }
            false
        }
        // the router went on: a -> b, then b -> c
        Some(n) if &n.to == from => {
            n.to = to.clone();
            n.hops.push((from.clone(), to.clone(), code));
            n.unsaved = true;
            true
        }
        _ => {
            *note = Some(RouteNote::new(from, to, code));
            true
        }
    }
}

fn tags_of(msg: &str) -> Vec<String> {
    let Some(start) = msg.find('[') else { return vec![] };
    let Some(end) = msg[start..].find(']') else { return vec![] };
    msg[start + 1..start + end].split(',').map(|t| t.trim().trim_matches('"').to_string()).filter(|t| !t.is_empty()).collect()
}

/// Change events a router / MCP status topic is announced with. `router.models`: the router finished a model listing
/// on its own (a new key, a background refresh), so the chat picker and the Accounts page re-read their lists.
fn status_change_events(topic: &str) -> Vec<(&'static str, Value)> {
    if topic.starts_with("mcp") {
        vec![("config.changed", json!({ "path": "", "changedPaths": ["mcp"], "hash": Value::Null, "ts": now() }))]
    } else if topic == "router.models" {
        vec![
            ("chat.metadata.changed", json!({ "agentId": MAIN_AGENT })),
            ("polymind.accounts.changed", json!({ "scope": "models", "ts": now() })),
        ]
    } else if topic == "catalog" || topic.starts_with("model") || topic.starts_with("provider") {
        vec![("chat.metadata.changed", json!({ "agentId": MAIN_AGENT }))]
    } else {
        Vec::new()
    }
}

/// The marker pm-router puts after a routing dead end: `" Blocking routing filter: only, free-only."`.
const BLOCKING_FILTER: &str = "Blocking routing filter: ";

/// `" Turn off this routing filter: free models only."` in the reader's language for the filters pm-router named in
/// `msg`, or empty. Unknown names are left out.
fn blocking_filter_text(msg: &str, tr: bool) -> String {
    let Some(start) = msg.find(BLOCKING_FILTER) else { return String::new() };
    let rest = &msg[start + BLOCKING_FILTER.len()..];
    let list = rest.split_once('.').map_or(rest, |(names, _)| names);
    let names: Vec<&str> = list
        .split(',')
        .filter_map(|n| match (n.trim(), tr) {
            ("only", false) => Some("only these providers"),
            ("only", true) => Some("yalnızca bu sağlayıcılar"),
            ("ignore", false) => Some("ignored providers"),
            ("ignore", true) => Some("yok sayılan sağlayıcılar"),
            ("free-only", false) => Some("free models only"),
            ("free-only", true) => Some("yalnızca ücretsiz modeller"),
            ("capabilities", false) => Some("required capabilities"),
            ("capabilities", true) => Some("gerekli yetenekler"),
            _ => None,
        })
        .collect();
    match (names.is_empty(), tr) {
        (true, _) => String::new(),
        (false, true) => format!(" Şu yönlendirme filtresini kapatın: {}.", names.join(", ")),
        (false, false) => format!(" Turn off this routing filter: {}.", names.join(", ")),
    }
}

/// Engine / router error text without internal jargon, with a hint on what to do. Provider text that did not pass
/// through the router (a CLI agent, a local runtime, a compaction call) is redacted here too: no account ids, e-mails,
/// key fragments or billing links reach a screen or the history.
/// The time a limit ends is not told here: this text is also shown long after the failure (automations). The chat's
/// live events use [`friendly_error_with`].
pub(crate) fn friendly_error(msg: &str, tr: bool) -> String {
    friendly_error_with(msg, tr, &LimitInfo::default())
}

/// What is known about a rate limit: whose it is, and how long until one of the tried providers is usable again.
#[derive(Debug, Clone, Default, PartialEq)]
struct LimitInfo {
    provider: Option<String>,
    wait_ms: Option<u64>,
}

impl LimitInfo {
    /// Only what the error text says ("usable again in about 45 seconds", "try again in 10.86s").
    fn from_text(msg: &str) -> Self {
        let wait_ms = match provider_failure(msg.strip_prefix("Model error: ").unwrap_or(msg)) {
            Some(Failure::Limit) => router_wait(msg).or_else(|| pm_providers::http::retry_after_from_text(msg)),
            _ => None,
        };
        Self { provider: None, wait_ms: wait_ms.filter(|w| *w > 0) }
    }

    /// The text's facts plus the state of the providers it names: the router parks a rate-limited key, also when the
    /// provider named no delay. `answering` is the provider of the run, for an error that names none.
    fn new(msg: &str, answering: Option<&str>, providers: &[ProviderStatus], now: i64) -> Self {
        let mut info = Self::from_text(msg);
        if !matches!(provider_failure(msg.strip_prefix("Model error: ").unwrap_or(msg)), Some(Failure::Limit)) {
            return info;
        }
        let attempts = msg.split_once(ATTEMPTS_FAILED).map(|(_, r)| r);
        let named: Vec<&ProviderStatus> = match attempts {
            Some(r) => {
                let list = r.strip_prefix(": ").unwrap_or("");
                providers.iter().filter(|p| list.split("; ").any(|a| a.strip_prefix(p.config.id.as_str()).is_some_and(|x| x.starts_with('/')))).collect()
            }
            None => providers.iter().filter(|p| answering == Some(p.config.id.as_str())).collect(),
        };
        // the router names the first three failures only ("; +2 more"): then more providers may be busy
        if let ([one], false) = (named.as_slice(), attempts.is_some_and(|r| r.contains("; +"))) {
            info.provider = Some(one.config.display_name.clone()).filter(|n| !n.trim().is_empty());
        }
        let parked = named.iter().filter_map(|p| {
            // a key that is not parked: the limit is not the key's, so its end is not known here
            let ends: Option<Vec<i64>> = p.keys.iter().filter(|k| k.enabled).map(|k| k.cooldown_until.filter(|t| *t > now)).collect();
            ends.and_then(|e| e.into_iter().min())
        });
        if let Some(t) = parked.min() {
            info.wait_ms = Some((t - now) as u64);
        }
        info
    }
}

/// [`LimitInfo`] of an error of a live run.
async fn limit_info(ctx: &UiCtx, run_id: &str, msg: &str) -> LimitInfo {
    if !matches!(provider_failure(msg.strip_prefix("Model error: ").unwrap_or(msg)), Some(Failure::Limit)) {
        return LimitInfo::default();
    }
    let answering = lk(&ctx.runs).get(run_id).and_then(|r| r.model.as_ref().map(|m| m.provider.clone()));
    LimitInfo::new(msg, answering.as_deref(), &ctx.deps.router.list_providers().await, now())
}

/// pm-router's "all 2 attempt(s) failed: groq/x: ...; cerebras/y: ..." (routing.rs summarize_attempts).
const ATTEMPTS_FAILED: &str = " attempt(s) failed";

/// The wait in pm-router's "usable again in about 45 seconds" (routing.rs human_wait).
fn router_wait(msg: &str) -> Option<u64> {
    let (_, rest) = msg.split_once("usable again in about ")?;
    let mut words = rest.split_whitespace();
    let n: u64 = words.next()?.parse().ok()?;
    let unit = match words.next()?.trim_end_matches(['.', ',']) {
        "seconds" => 1_000,
        "minutes" => 60_000,
        "hours" => 3_600_000,
        _ => return None,
    };
    n.checked_mul(unit)
}

/// "11 s", "12 min", "3 h", rounded up like pm-router's own text.
fn wait_text(ms: u64, tr: bool) -> String {
    let secs = ms.div_ceil(1000);
    let (n, en, trk) = if secs < 90 {
        (secs, "s", "sn")
    } else if secs < 90 * 60 {
        (secs.div_ceil(60), "min", "dk")
    } else {
        (secs.div_ceil(3600), "h", "sa")
    };
    format!("{n} {}", if tr { trk } else { en })
}

/// What went wrong with a model call, without the provider's own words (S1-16, S1-29).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    NotFree,
    Limit,
    NoKey,
    Auth,
    Context,
    BadRequest,
    NoModel,
    Network,
    Server,
    AppMissing,
    Unsupported,
    Other,
}

/// The failure an error text reports, when it is a `ProviderError` as text (pm-types error.rs writes the prefixes) or
/// a bare HTTP error. `None`: some other error, or one that cannot be told apart from it.
fn provider_failure(msg: &str) -> Option<Failure> {
    let l = msg.trim_start().to_lowercase();
    let is = |p: &str| l.starts_with(p);
    let f = if is("rate limited: ") {
        Failure::Limit
    } else if is("quota exhausted: ") {
        if needs_payment(&l) { Failure::NotFree } else { Failure::Limit }
    } else if is("authentication failed: ") {
        let none = l.contains("add an api key for one of these providers") || l.contains("no provider had usable credentials") || l == "authentication failed: no key";
        if none { Failure::NoKey } else { Failure::Auth }
    } else if is("context too long: ") {
        Failure::Context
    } else if is("bad request: ") {
        Failure::BadRequest
    } else if is("model not found: ") {
        Failure::NoModel
    } else if is("network error: ") {
        Failure::Network
    } else if is("server error (") {
        if l.contains("http 413") { Failure::Context } else { Failure::Server }
    } else if is("unsupported: ") {
        let app = ["cli not found in path", "cli is not installed", "unsupported: cannot start ", "enoent"].iter().any(|n| l.contains(n));
        if app { Failure::AppMissing } else { Failure::Unsupported }
    } else if let Some(status) = l.strip_prefix("http ").and_then(|r| r.get(..3)).and_then(|c| c.parse::<u16>().ok()) {
        match status {
            401 | 403 => Failure::Auth,
            402 => Failure::NotFree,
            404 | 410 => Failure::NoModel,
            408 | 504 => Failure::Network,
            413 => Failure::Context,
            429 => Failure::Limit,
            500..=599 => Failure::Server,
            _ => Failure::Other,
        }
    } else if l.starts_with("all ") && l.contains(ATTEMPTS_FAILED) {
        Failure::Other
    } else if l.contains("{\"") || l.contains("<html") || l.contains("<!doctype") {
        // a response body, whoever sent it
        Failure::Other
    } else {
        return None;
    };
    Some(f)
}

impl Failure {
    fn text(self, tr: bool, limit: &LimitInfo) -> String {
        let (en, trk) = match self {
            Failure::Limit => return limit_text(tr, limit),
            Failure::NotFree => (
                "This model is not free on your account. Pick another model, or switch back to Auto (free first).",
                "Bu model hesabınızda ücretsiz değil. Başka bir model seçin ya da Otomatik'e (önce ücretsiz) dönün.",
            ),
            Failure::NoKey => (
                "No key is added for this model yet. Add one under Accounts & models.",
                "Bu model için henüz anahtar eklenmemiş. Hesaplar ve modeller'den ekleyin.",
            ),
            Failure::Auth => (
                "The provider did not accept the key or the sign-in. Check it under Accounts & models.",
                "Sağlayıcı anahtarı ya da oturumu kabul etmedi. Hesaplar ve modeller'den kontrol edin.",
            ),
            Failure::Context => (
                "This chat is too long for the model. Shorten it with /compact, or pick a model with a larger limit.",
                "Bu sohbet model için fazla uzun. /compact ile kısaltın ya da sınırı daha büyük bir model seçin.",
            ),
            Failure::BadRequest => (
                "The model did not accept this request. Try again, or pick another model.",
                "Model bu isteği kabul etmedi. Yeniden deneyin ya da başka bir model seçin.",
            ),
            Failure::NoModel => (
                "The provider does not offer this model right now. Pick another model.",
                "Sağlayıcı bu modeli şu an sunmuyor. Başka bir model seçin.",
            ),
            Failure::Network => (
                "The provider could not be reached in time. Check your connection and try again, or pick another model.",
                "Sağlayıcıya zamanında ulaşılamadı. Bağlantınızı kontrol edip yeniden deneyin ya da başka bir model seçin.",
            ),
            Failure::Server => (
                "The provider had a server error. Try again in a moment, or pick another model.",
                "Sağlayıcıda bir sunucu hatası oluştu. Biraz sonra yeniden deneyin ya da başka bir model seçin.",
            ),
            Failure::AppMissing => (
                "The app of this model could not be started, or it is not installed on this computer. Check it under Accounts & models, or pick another model.",
                "Bu modelin uygulaması başlatılamadı ya da bu bilgisayarda kurulu değil. Hesaplar ve modeller'den kontrol edin ya da başka bir model seçin.",
            ),
            Failure::Unsupported => (
                "This model cannot handle this request. Pick another model.",
                "Bu model bu isteği işleyemiyor. Başka bir model seçin.",
            ),
            Failure::Other => (
                "The provider returned an error. Try again, or pick another model.",
                "Sağlayıcı bir hata döndürdü. Yeniden deneyin ya da başka bir model seçin.",
            ),
        };
        if tr { trk } else { en }.to_string()
    }
}

/// "Busy: Groq limit reached. Usable again in about 11 s, or pick another model." Nothing retries a failed run, so the
/// text does not say so. The chat keeps a text that starts with "Busy: " / "Meşgul: " as it is (polymind/chat/run-errors.ts).
fn limit_text(tr: bool, limit: &LimitInfo) -> String {
    let wait = limit.wait_ms.map(|w| wait_text(w, tr));
    if tr {
        let who = limit.provider.as_deref().map_or_else(|| "sağlayıcının sınırına ulaşıldı".to_string(), |p| format!("{p} sınırına ulaşıldı"));
        match wait {
            Some(w) => format!("Meşgul: {who}. Yaklaşık {w} sonra yeniden kullanılabilir ya da başka bir model seçin."),
            None => format!("Meşgul: {who}. Biraz sonra yeniden deneyin ya da başka bir model seçin."),
        }
    } else {
        let who = limit.provider.as_deref().map_or_else(|| "the provider's limit is reached".to_string(), |p| format!("{p} limit reached"));
        match wait {
            Some(w) => format!("Busy: {who}. Usable again in about {w}, or pick another model."),
            None => format!("Busy: {who}. Try again in a moment, or pick another model."),
        }
    }
}

fn friendly_error_with(msg: &str, tr: bool, limit: &LimitInfo) -> String {
    let scrubbed = pm_types::scrub_account_ids(msg);
    let msg = scrubbed.as_str();
    if tr {
        if let Some(n) = turn_limit_of(msg) {
            return format!("{n} turdan sonra durduruldu (sınıra ulaşıldı). Devam etmek için yeni bir mesaj gönderin.");
        }
    }
    let l = msg.to_lowercase();
    // a preset that was deleted while a chat, an alias or the default still named it (pm-router)
    if let Some(slug) = msg.split_once("preset '").and_then(|(_, r)| r.split_once("' not found")).map(|(s, _)| s) {
        return if tr {
            format!("'{slug}' adlı model ön ayarı artık yok. Bu sohbet için başka bir model ya da Otomatik'i seçin.")
        } else {
            format!("The model preset '{slug}' no longer exists. Pick another model or Auto for this chat.")
        };
    }
    // the model names a provider that was deleted or never added (pm-router)
    if l.contains("that provider is not set up in polymind") {
        return if tr {
            "Bu modelin sağlayıcısı Polymind'de kurulu değil. Başka bir model seçin.".into()
        } else {
            "The provider of this model is not set up in Polymind. Pick another model.".into()
        };
    }
    if l.contains("that provider is switched off or its app is not installed") {
        return if tr {
            "Bu modelin sağlayıcısı kapalı ya da uygulaması bu bilgisayarda kurulu değil. Hesaplar ve modeller'den açın ya da başka bir model seçin.".into()
        } else {
            "The provider of this model is switched off, or its app is not installed on this computer. Turn it on under Accounts & models or pick another model.".into()
        };
    }
    // S1-30: a key is saved but the keychain did not give it back (pm-router routing.rs); never "add a key"
    if l.contains("could not be read from the system keychain") {
        return if tr {
            "Anahtar okunamadı. Anahtar zincirinin kilidini açın ya da anahtarı yeniden ekleyin.".into()
        } else {
            "Key could not be read. Unlock the keychain or add the key again.".into()
        };
    }
    // S2-94: the routing filters that removed every candidate, named by pm-router (routing.rs blocking_filter_note)
    let blocking = blocking_filter_text(msg, tr);
    if l.contains("passed the routing filters") {
        if !blocking.is_empty() {
            return if tr {
                format!("Seçtiğiniz model yönlendirme filtrelerinize takılıyor.{blocking}")
            } else {
                format!("Your routing filters leave out the model you picked.{blocking}")
            };
        }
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
        // the router's hint about the kinds Auto leaves out unless allowed (routing.rs auto_left_out_hint, S1-61)
        if l.contains("signed-in subscription apps are used by auto") {
            extra_tr.push_str(" Oturum açılmış abonelik uygulamalarını Otomatik yalnızca Yönlendirme bölümünde izin verirseniz kullanır; ya da modellerinden birini seçin.");
            extra_en.push_str(" Signed-in subscription apps are used by Auto only when you allow them under Routing, or pick one of their models.");
        } else if l.contains("trial providers are used by auto") {
            extra_tr.push_str(" Deneme sağlayıcılarını Otomatik yalnızca Yönlendirme bölümünde izin verirseniz kullanır; ya da modellerinden birini seçin.");
            extra_en.push_str(" Trial providers are used by Auto only when you allow them under Routing, or pick one of their models.");
        }
        if tr {
            extra_tr.push_str(&blocking);
        } else {
            extra_en.push_str(&blocking);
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
    provider_failure(msg).map_or_else(|| msg.to_string(), |f| f.text(tr, limit))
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
    /// `payload` is in Turkish.
    pub turkish: bool,
    /// The same payload in the other language (warning line, install title, the note on an edit that will fail).
    pub payload_other: Value,
}

impl ApprovalInfo {
    /// The requested-event payload as a reader in `turkish` (or English) sees it.
    pub(crate) fn payload_in(&self, turkish: bool) -> Value {
        if turkish == self.turkish { self.payload.clone() } else { self.payload_other.clone() }
    }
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
    /// The model switch of this run, if the router moved it (see [`on_model_fallback`]).
    pub route: Option<RouteNote>,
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
            route: None,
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
    // the id the client gave this very run: two runs of one chat may start in another order than they were sent
    let oc = lk(&ctx.pending).get_mut(session_id).and_then(|q| q.iter().position(|(e, _)| e == run_id).and_then(|i| q.remove(i))).map(|(_, oc)| oc);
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
            let early = take_pending_notices(&run_id, now());
            let mut frames = Vec::new();
            {
                let mut runs = lk(&ctx.runs);
                if let Some(r) = runs.get_mut(&run_id) {
                    if slash {
                        for (_, m) in &early {
                            append_note(r, m);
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
                            let f = r.agent("notice", json!({ "phase": "warning", "message": slash_notice_text(m, tr), "code": notice_code(m) }));
                            frames.push(in_both(f, tr, |p| p["data"]["message"] = json!(slash_notice_text(m, !tr))));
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
                    let outcome = tool_outcome(&output, is_error);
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
                // denied by nobody: the time ran out or the run stopped. The history still shows it, and the event
                // says so (`reason`), so a card closed by Stop or Esc does not read as the user's "Denied".
                let unanswered = if allowed { None } else { crate::methods::record_unanswered(ctx, &request_id, &info) };
                let mut ev = json!({ "id": request_id, "decision": if allowed { "allow-once" } else { "deny" }, "ts": now() });
                if let Some(reason) = unanswered {
                    ev["reason"] = json!(reason);
                    ev["resolvedBy"] = json!("system");
                }
                ctx.emit_event(&format!("{}.approval.resolved", info.kind.prefix()), ev);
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
        AgentEvent::ModelFallback { run_id, session_id, from, to, reason } => on_model_fallback(ctx, run_id, session_id, from, to, reason).await,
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
            // as stored now: the event may be older than another window's change, or than the delete of the chat
            if let Ok(Some(session)) = ctx.deps.store.get_session(&session.id).await {
                ctx.emit_session_changed(&session, "patch").await;
            }
        }
        AgentEvent::Status { topic, payload } => {
            // POLYMIND: studio (live MCP server status / media job progress for the Studio page)
            if topic.starts_with("mcp") {
                // never forward the config (env values / headers are secrets): the UI re-reads `polymind.mcp.list`
                // a list that changed while its server runs may give an approved tool another name
                if payload["state"] == "running" {
                    let ctx = ctx.clone();
                    tokio::spawn(async move { crate::methods::polymind_studio::refresh_after_start(&ctx).await });
                }
                ctx.emit_event("polymind.mcp.status", json!({ "name": payload["config"]["name"], "state": payload["state"], "ts": now() }));
            } else if topic == "media_job" {
                ctx.emit_event("polymind.media.job", payload.clone());
            } else if topic == pm_gateway::AUTOMATION_NOTICE {
                ctx.emit(crate::methods::feat_automation::notice_frame(&payload));
            }
            for (event, payload) in status_change_events(&topic) {
                ctx.emit_event(event, payload);
            }
        }
        AgentEvent::Notice { level, message } => {
            // asked for with the text as it was sent
            let origin = ctx.deps.engine.take_notice_origin(&message);
            // a warning or error may quote a provider ("Model error: ...", "Compaction failed: ...")
            let message = if level == NoticeLevel::Info { message } else { pm_types::scrub_account_ids(&message) };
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
            // A notice nobody can place (a failed automation, which its `cron` and
            // `polymind.automation.notice` events report; the MCP manager) belongs to no chat: showing it in
            // whichever chat is answering would put it among somebody else's messages.
            let Some(origin) = origin else {
                tracing::info!("notice outside a chat: {message}");
                return;
            };
            let run = match origin.run_id {
                Some(r) => r,
                // about the chat, not one run (a restored checkpoint): shown while something runs there
                None => match run_id_for_session(ctx, &origin.session_id) {
                    Some(r) => r,
                    None => return,
                },
            };
            let tr = prefers_turkish(ctx);
            let limit = limit_info(ctx, &run, &message).await;
            let mut out = None;
            {
                let mut runs = lk(&ctx.runs);
                match runs.get_mut(&run) {
                    Some(r) if lk(slash_runs()).contains(&run) => append_note(r, &message),
                    Some(r) => {
                        let shown = notice_text(&message, tr, &limit);
                        let code = notice_code(&message);
                        let (stream, phase) = notice_stream(level, code);
                        let f = r.agent(stream, json!({ "phase": phase, "message": shown, "code": code }));
                        out = Some(in_both(f, tr, |p| p["data"]["message"] = json!(notice_text(&message, !tr, &limit))));
                    }
                    // raised before its run started
                    None => lk(pending_notices()).entry(run).or_default().push((now(), level, message)),
                }
            }
            if let Some(f) = out {
                ctx.emit(f);
            }
        }
    }
}

/// The `agent` stream and phase a notice goes out with. Only a compaction that was done is a `compaction` event; one that
/// failed is a warning like any other, which the phone shows too.
fn notice_stream(level: NoticeLevel, code: Option<&str>) -> (&'static str, &'static str) {
    match (code, level) {
        (Some("compacted"), _) => ("compaction", "end"),
        (Some("compaction_failed"), _) => ("notice", "warning"),
        (_, NoticeLevel::Info) => ("notice", "info"),
        _ => ("notice", "warning"),
    }
}

/// Add a slash command's notice to the answer of its run. It is not streamed: when the run ends it is sent as one
/// message marked `__polymindNote`, which the chat keeps on screen although it is not part of the transcript.
/// `note` is the English notice; each window later gets the answer in its own language.
fn append_note(r: &mut RunState, note: &str) {
    let mut notes = lk(slash_notes());
    let texts = notes.entry(r.oc_run_id.clone()).or_default();
    for (text, tr) in [(&mut texts.en, false), (&mut texts.tr, true)] {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&slash_notice_text(note, tr));
    }
}

/// What an edit asks for when the engine could not preview it: the file could not be read, or the text to replace
/// is not in it. Plain text, never a diff: a diff "at line 1" would claim a change that will not happen.
fn failed_edit_preview(input: &Value, tr: bool) -> Option<String> {
    fn clip_lines(text: &str) -> String {
        let mut out: String = text.lines().take(40).collect::<Vec<_>>().join("\n");
        if text.lines().count() > 40 {
            out.push_str(&format!("\n… (+{})", text.lines().count() - 40));
        }
        out
    }
    let path = input.get("path").and_then(Value::as_str)?;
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
    let (head, replace, with) = if tr {
        (format!("{path} okunamadı ya da değiştirilecek metin dosyada yok: bu düzenleme büyük olasılıkla başarısız olacak."), "Değiştirilecek metin:", "Yeni metin:")
    } else {
        (format!("{path} could not be read, or the text to replace is not in it: this edit will most likely fail."), "Text to replace:", "New text:")
    };
    let mut out = head;
    for (old, new) in ops.iter().take(10) {
        out.push_str(&format!("\n\n{replace}\n{}\n\n{with}\n{}", clip_lines(old), clip_lines(new)));
    }
    Some(out)
}

/// The input of a tool that is not a shell command, as `key=value` pairs, so an approval says what it will act on
/// (a dangerous `cleanup` must show which folder). Values the summary already shows are left out.
/// A council step says everything in its summary and an install card shows exactly the command that will run: neither
/// gets anything added.
fn args_suffix(tool: &str, summary: &str, input: &Value) -> String {
    if tool == LOCAL_INSTALL_TOOL || is_council(input) {
        return String::new();
    }
    let Some(obj) = input.as_object() else { return String::new() };
    let mut parts = Vec::new();
    for (k, v) in obj.iter().take(8) {
        let shown = match v {
            Value::String(s) => s.clone(),
            Value::Null => continue,
            other => other.to_string(),
        };
        if shown.is_empty() || summary.contains(&shown) {
            continue;
        }
        let shown: String = shown.replace(['\n', '\r'], " ");
        let shown = match shown.char_indices().nth(200) {
            Some((cut, _)) => format!("{}…", &shown[..cut]),
            None => shown,
        };
        parts.push(format!("{k}={shown}"));
    }
    if parts.is_empty() { String::new() } else { format!(" {}", parts.join(" ")) }
}

/// Tool name of the install approval the Local models page raises.
const LOCAL_INSTALL_TOOL: &str = "local_install";

/// "Install Ollama" / "Ollama kurulumu" for a local runtime install approval.
fn local_install_title(input: &Value, tr: bool) -> String {
    let id = input.get("runtime").and_then(Value::as_str).unwrap_or_default();
    let name = match id.to_ascii_lowercase().as_str() {
        "ollama" => "Ollama".to_string(),
        "lmstudio" | "lm-studio" | "lm_studio" => "LM Studio".to_string(),
        "" => if tr { "yerel çalışma zamanı".to_string() } else { "a local runtime".to_string() },
        other => other.to_string(),
    };
    if tr { format!("{name} kurulumu") } else { format!("Install {name}") }
}

/// Tools whose summary already is the full command line.
fn is_shell_tool(tool: &str) -> bool {
    matches!(tool, "bash" | "bash_output" | "kill_job" | "shell" | "exec")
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

/// Why a provider could not serve its model right now, from its status (the router skips such models without an
/// attempt, so it reports no error of its own).
async fn provider_reason(ctx: &UiCtx, provider: &str) -> Option<&'static str> {
    let list = ctx.deps.router.list_providers().await;
    let st = list.iter().find(|s| s.config.id == provider)?;
    let t = now();
    if !st.keys.is_empty() && st.keys.iter().filter(|k| k.enabled).all(|k| k.cooldown_until.is_some_and(|c| c > t)) && st.keys.iter().any(|k| k.enabled) {
        return Some("cooling_down");
    }
    match st.health {
        ProviderHealth::NoKey => Some("no_key"),
        ProviderHealth::AuthError => Some("auth"),
        ProviderHealth::RateLimited => Some("rate_limit"),
        ProviderHealth::Down => Some("network"),
        _ => None,
    }
}

/// The router moved a request to another model. The run reports which model answers and why the first choice was
/// skipped: a live notice, a `fallback` lifecycle event the chat already understands, `polymindRoute` on the final
/// message, and a stored fact on the answer so the chat history still says it after a reload.
async fn on_model_fallback(ctx: &Arc<UiCtx>, run_id: String, session_id: String, from: ModelRef, to: ModelRef, reason: String) {
    let mut code = fallback_reason_code(&reason);
    let router_origin = run_id.is_empty();
    {
        let mut stash = lk(router_fallbacks());
        stash.retain(|f| f.at.elapsed() < ROUTER_FALLBACK_WINDOW);
        if router_origin {
            stash.push(RouterFallback { at: Instant::now(), from: from.clone(), to: to.clone(), code, claimed: false });
            if stash.len() > 32 {
                stash.remove(0);
            }
        } else if let Some(f) = stash.iter_mut().rev().find(|f| f.from == from) {
            // the engine's repeat of a switch the router reported: same switch, the router's reason is the real one
            f.claimed = true;
            if code == "unavailable" {
                code = f.code;
            }
        }
    }
    if code == "unavailable" {
        if let Some(c) = provider_reason(ctx, &from.provider).await {
            code = c;
        }
    }
    let mut frames = Vec::new();
    {
        let mut runs = lk(&ctx.runs);
        let target = if router_origin {
            // the router does not know the run: the only active run (of the session, when it says), else the one
            // whose current model is the one that failed
            let active: Vec<&String> = runs
                .iter()
                .filter(|(_, r)| !r.terminal_sent && (session_id.is_empty() || r.session_id == session_id))
                .map(|(k, _)| k)
                .collect();
            if active.len() == 1 {
                Some(active[0].clone())
            } else {
                let same: Vec<&String> = runs.iter().filter(|(_, r)| !r.terminal_sent && r.model.as_ref() == Some(&from)).map(|(k, _)| k).collect();
                (same.len() == 1).then(|| same[0].clone())
            }
        } else {
            Some(run_id.clone())
        };
        if let Some(r) = target.and_then(|k| runs.get_mut(&k)) {
            if router_origin {
                if let Some(f) = lk(router_fallbacks()).iter_mut().rev().find(|f| f.from == from && f.to == to) {
                    f.claimed = true;
                }
            }
            apply_route(r, &from, &to, code, prefers_turkish(ctx), &mut frames);
        }
    }
    for f in frames {
        ctx.emit(f);
    }
}

/// Fold one switch into the run and, when it is news, queue the `fallback` lifecycle event (with the run's own id,
/// both models and a stable `reasonCode`) plus a notice in the user's language.
fn apply_route(r: &mut RunState, from: &ModelRef, to: &ModelRef, code: &'static str, tr: bool, frames: &mut Vec<OutFrame>) {
    if merge_route(&mut r.route, from, to, code) {
        let n = r.route.clone().unwrap_or_else(|| RouteNote::new(from, to, code));
        let (f, t) = (n.from.to_string(), n.to.to_string());
        let wire = route_wire(&n.stored(), tr);
        let other_wire = route_wire(&n.stored(), !tr);
        let hops = wire.as_ref().map(|w| w["hops"].clone()).unwrap_or(Value::Null);
        let life = r.lifecycle(
            "fallback",
            json!({
                "from": f, "to": t,
                "fromProvider": n.from.provider, "fromModel": n.from.model,
                "toProvider": n.to.provider, "toModel": n.to.model,
                "reasonCode": n.code, "reason": fallback_reason_text(n.code, tr),
                "fallbacks": n.hops.len().max(1), "hops": hops,
            }),
        );
        frames.push(in_both(life, tr, |p| {
            p["data"]["reason"] = json!(fallback_reason_text(n.code, !tr));
            p["data"]["hops"] = other_wire.as_ref().map(|w| w["hops"].clone()).unwrap_or(Value::Null);
        }));
        let message = wire.and_then(|w| w["message"].as_str().map(str::to_string)).unwrap_or_else(|| fallback_notice(&f, &t, n.code, tr));
        let other = other_wire.and_then(|w| w["message"].as_str().map(str::to_string)).unwrap_or_else(|| fallback_notice(&f, &t, n.code, !tr));
        let notice = r.agent("notice", json!({ "phase": "warning", "message": message }));
        frames.push(in_both(notice, tr, |p| p["data"]["message"] = json!(other)));
    }
    r.model = Some(to.clone());
}

/// The decisions an approval card offers, and whether it stands apart from any chat (no session key, so no "New
/// session" label). "Always allow" is never remembered for a dangerous action (the engine asks again every time), an
/// install of a local runtime (each install is its own decision) or a council step (a council run has no chat to
/// remember it for): not offered (S2-142).
fn approval_scope(req: &PermissionRequest) -> (Value, bool) {
    let council = is_council(&req.input);
    let once_only = council || req.risk == RiskLevel::Dangerous || req.tool == LOCAL_INSTALL_TOOL;
    let allowed = if once_only { json!(["allow-once", "deny"]) } else { json!(["allow-once", "allow-always", "deny"]) };
    (allowed, council || req.tool == LOCAL_INSTALL_TOOL)
}

/// A step of a council run (`UiGate` in methods/polymind_council.rs marks its requests).
fn is_council(input: &Value) -> bool {
    input.get("council").and_then(Value::as_bool) == Some(true)
}

/// What a council step asks for, in the reader's language: the card's title and, for write access, the sentence that
/// names the agent and the folder. `command` stays as the council wrote it: the Council page reads it.
fn council_card_text(request: &mut Value, req: &PermissionRequest, tr: bool) {
    let title = match (req.tool.as_str(), tr) {
        ("run_tests", false) => "Council: run the tests",
        ("run_tests", true) => "Konsey: testleri çalıştır",
        ("ui_build", false) => "Council: build the interface",
        ("ui_build", true) => "Konsey: arayüzü derle",
        ("deploy", false) => "Council: deploy the project",
        ("deploy", true) => "Konsey: projeyi yayınla",
        ("agent_write", false) => "Council: let an agent edit files",
        ("agent_write", true) => "Konsey: bir ajanın dosya düzenlemesine izin ver",
        _ => return,
    };
    request["title"] = json!(title);
    // an English reader has the sentence in `command` already
    if let Some(sentence) = req.input["detailTr"].as_str().filter(|_| tr) {
        request["detail"] = json!(clip_detail(sentence));
    } else if let Some(r) = request.as_object_mut() {
        r.remove("detail");
    }
}

/// How long a card stays open: the gate's limit, or the shorter one the asking side set (`timeoutMs` of a council
/// step). A card that says "6 hours" and closes after 15 minutes is misread, and its end is recorded as a stop.
fn approval_ttl_ms(gate_ttl: i64, input: &Value) -> i64 {
    let own = if is_council(input) { input.get("timeoutMs").and_then(Value::as_i64) } else { None };
    own.filter(|t| *t > 0).map_or(gate_ttl, |t| t.min(gate_ttl))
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
    let expires = created + approval_ttl_ms(ctx.deps.gate.ttl_ms(), &req.input);
    let tr = prefers_turkish(ctx);
    let has_diff = req.diff.as_ref().is_some_and(|d| !d.trim().is_empty());
    let command = if req.summary.trim().is_empty() {
        format!("{} {}", req.tool, req.input)
    } else if !has_diff && !is_shell_tool(&req.tool) && !matches!(req.tool.as_str(), "edit_file" | "write_file") {
        format!("{}{}", req.summary, args_suffix(&req.tool, &req.summary, &req.input))
    } else {
        req.summary.clone()
    };
    let (allowed, detached) = approval_scope(&req);
    let (kind, request) = match &req.diff {
        // an install from the Local models page: an exec card showing the exact install command, named after what it
        // installs and not tied to a chat it does not belong to (no "New session" label)
        _ if req.tool == LOCAL_INSTALL_TOOL => (
            ApprovalKind::Exec,
            json!({
                "command": command, "sessionKey": Value::Null, "agentId": agent, "runId": oc_run,
                "host": "gateway", "allowedDecisions": allowed, "acceptsNote": false, "toolName": req.tool,
                "risk": serde_json::to_value(req.risk).unwrap_or(Value::Null),
                "title": local_install_title(&req.input, tr),
                "detail": local_install_title(&req.input, tr),
            }),
        ),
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
                "command": command, "sessionKey": if detached { Value::Null } else { json!(key) }, "agentId": agent, "runId": oc_run,
                "host": "gateway", "allowedDecisions": allowed, "acceptsNote": true, "toolName": req.tool,
                "risk": serde_json::to_value(req.risk).unwrap_or(Value::Null),
            });
            let preview = if req.tool == "edit_file" { failed_edit_preview(&req.input, tr) } else { input_preview(&req.tool, &req.input) };
            if let Some(d) = preview {
                r["detail"] = json!(clip_detail(&d));
            }
            if let Some(c) = meta.as_ref().and_then(|m| m.cwd.as_ref()) {
                r["cwd"] = json!(c.display().to_string());
            }
            if is_council(&req.input) {
                council_card_text(&mut r, &req, tr);
            }
            if req.risk == RiskLevel::Dangerous {
                r["warningCode"] = json!("dangerous");
                r["warningText"] = json!(approval_warning_text("dangerous", tr));
            }
            (ApprovalKind::Exec, r)
        }
    };
    let payload = json!({ "id": req.id, "createdAtMs": created, "expiresAtMs": expires, "canDecide": true, "request": request });
    // the other language: the warning line, the title of a local install card, and the note on an edit that will fail
    let mut other = localize_approval_payload(&payload, !tr);
    if req.tool == LOCAL_INSTALL_TOOL {
        let title = local_install_title(&req.input, !tr);
        other["request"]["title"] = json!(title);
        other["request"]["detail"] = json!(title);
    } else if kind == ApprovalKind::Exec && is_council(&req.input) {
        council_card_text(&mut other["request"], &req, !tr);
    } else if kind == ApprovalKind::Exec && req.tool == "edit_file" {
        if let Some(d) = failed_edit_preview(&req.input, !tr) {
            other["request"]["detail"] = json!(clip_detail(&d));
        }
    }
    let info = ApprovalInfo {
        id: req.id.clone(),
        kind,
        payload: payload.clone(),
        engine_run_id: req.run_id.clone(),
        session_key: key.clone(),
        created_at: created,
        expires_at: expires,
        full_diff: req.diff.clone(),
        dangerous: req.risk == RiskLevel::Dangerous,
        turkish: tr,
        payload_other: other,
    };
    let other = info.payload_in(!tr);
    lk(&ctx.approvals).insert(req.id.clone(), info);
    let wait = {
        let mut runs = lk(&ctx.runs);
        runs.get_mut(&req.run_id).map(|r| r.lifecycle("waiting-approval", json!({ "approvalId": req.id })))
    };
    if let Some(f) = wait {
        ctx.emit(f);
    }
    let requested = OutFrame::new(&format!("{}.approval.requested", kind.prefix()), payload);
    ctx.emit(in_both(requested, tr, |p| *p = other));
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
    let pending_idem = lk(&ctx.pending).get(&session_id).and_then(|q| q.front().map(|(_, k)| k.clone()));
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
    // An answer given by another model than the one asked for keeps that fact (and why) for the history.
    let mut meta = None;
    let mut route_frames = Vec::new();
    if message.role == Role::Assistant {
        // An Auto run (or one of several runs at once) the router switched without naming the run: its answer comes
        // from the model the router switched to, so the switch is this run's.
        if let (Some(r), Some(model)) = (run_engine.as_ref(), message.model.as_ref()) {
            let needs = lk(&ctx.runs).get(r).is_some_and(|st| st.route.as_ref().is_none_or(|n| &n.to != model));
            if needs {
                let chain = claim_router_chain(model);
                if !chain.is_empty() {
                    let tr = prefers_turkish(ctx);
                    if let Some(st) = lk(&ctx.runs).get_mut(r) {
                        for (from, to, code) in &chain {
                            apply_route(st, from, to, code, tr, &mut route_frames);
                        }
                    }
                }
            }
        }
        let route = run_engine.as_ref().and_then(|r| {
            let mut runs = lk(&ctx.runs);
            let n = runs.get_mut(r)?.route.as_mut().filter(|n| n.unsaved)?;
            n.unsaved = false;
            Some(n.stored())
        });
        if let Some(v) = route {
            pm_engine::msgmeta::put(&*ctx.deps.store, &session_id, &message.id, pm_engine::msgmeta::ROUTE, v).await;
        }
        meta = pm_engine::msgmeta::load_one(&*ctx.deps.store, &session_id, &message.id).await;
    }
    let tr = prefers_turkish(ctx);
    let mut opts = ConvertOpts {
        seq_start: seq,
        run_id: oc_run.clone(),
        idempotency_key: if message.role == Role::User { pending_idem.clone() } else { None },
        tool_result_max_chars: None,
        meta,
        turkish: tr,
    };
    let converted = convert_message(&message, &opts);
    // a note about a cut file or image: each window gets it in its own language
    let other = if has_cut_parts(&message) {
        opts.turkish = !tr;
        convert_message(&message, &opts)
    } else {
        Vec::new()
    };
    let mut frames = route_frames;
    if message.role == Role::Assistant {
        if let Some(r) = run_engine.as_ref() {
            if let Some(st) = lk(&ctx.runs).get_mut(r) {
                frames.extend(st.flush_text());
            }
        }
    }
    let snapshot = ctx.row_snapshot(&session_id, &key, &agent).await;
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
        if let Some(o) = other.get(i) {
            f = in_both(f, tr, |p| p["message"] = o.clone());
        }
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

/// Marks a session whose finished run is still being reported (see `UiCtx::finishing`).
struct Finishing<'a>(&'a UiCtx, String);
impl<'a> Finishing<'a> {
    fn new(ctx: &'a UiCtx, session_id: &str) -> Self {
        lk(&ctx.finishing).push(session_id.to_string());
        Self(ctx, session_id.to_string())
    }
}
impl Drop for Finishing<'_> {
    fn drop(&mut self) {
        let mut v = lk(&self.0.finishing);
        if let Some(i) = v.iter().position(|s| s == &self.1) {
            v.swap_remove(i);
        }
    }
}

/// The text of a run with the answer of its slash command after it.
fn with_note(text: &str, note: &BothTexts, turkish: bool) -> String {
    let note = note.get(turkish);
    match (text.is_empty(), note.is_empty()) {
        (_, true) => text.to_string(),
        (true, false) => note.to_string(),
        (false, false) => format!("{text}\n\n{note}"),
    }
}

async fn on_run_finished(ctx: &Arc<UiCtx>, run_id: String, session_id: String, stop: StopReason, error: Option<String>, usage: Option<Usage>) {
    ensure_run(ctx, &run_id, &session_id, None).await;
    lk(slash_runs()).remove(&run_id);
    let tr = prefers_turkish(ctx);
    // The chat was deleted while it was answering: the run could not store its text and reports a database error
    // nobody can act on. It was stopped, nothing failed.
    let gone = error.is_some() && matches!(ctx.deps.store.get_session(&session_id).await, Ok(None));
    let (stop, error) = if gone { (StopReason::Cancelled, None) } else { (stop, error) };
    let limit = match &error {
        Some(e) => limit_info(ctx, &run_id, e).await,
        None => LimitInfo::default(),
    };
    // the kind comes from the raw text: the sentence shown is in the window's language
    let kind = error.as_deref().map_or("unknown", error_kind);
    let other_error = error.as_deref().map(|e| friendly_error_with(e, !tr, &limit));
    let error = error.map(|e| friendly_error_with(&e, tr, &limit));
    // a delete or reset that waits for this run also waits for the events below
    let finishing = Finishing::new(ctx, &session_id);
    let mut frames = Vec::new();
    // the answer of a slash command that failed or was stopped: part of the last message, in each window's language
    let mut unsent_note = BothTexts::default();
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
                let message = |turkish: bool| {
                    let mut m = live_assistant(note.get(turkish), now());
                    m["__polymindNote"] = json!(true);
                    m["__openclaw"] = json!({ "id": id });
                    m
                };
                let f = OutFrame::new(
                    "chat",
                    json!({ "runId": format!("inject-{id}"), "sessionKey": r.session_key, "agentId": r.agent_id, "seq": 0, "state": "final", "message": message(tr) }),
                );
                frames.push(in_both(f, tr, |p| p["message"] = message(!tr)));
            } else {
                unsent_note = note;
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
            let other = other_error.clone().unwrap_or_default();
            let life = r.lifecycle("error", json!({ "message": e, "error": e }));
            frames.push(in_both(life, tr, |p| {
                p["data"]["message"] = json!(other);
                p["data"]["error"] = json!(other);
            }));
            let mut extra = json!({ "errorMessage": e, "errorKind": kind, "stopReason": "error" });
            if let Some(w) = limit.wait_ms {
                extra["retryAfterMs"] = json!(w);
            }
            let text = with_note(&r.text, &unsent_note, tr);
            if !text.is_empty() {
                extra["message"] = live_assistant(&text, now());
            }
            let other_text = with_note(&r.text, &unsent_note, !tr);
            let chat = r.chat("error", extra);
            frames.push(in_both(chat, tr, |p| {
                p["errorMessage"] = json!(other);
                if other_text != text {
                    p["message"] = live_assistant(&other_text, now());
                }
            }));
        } else if stop == StopReason::Cancelled {
            status = "killed";
            frames.push(r.lifecycle("end", json!({ "aborted": true })));
            let mut extra = json!({ "stopReason": "aborted" });
            let stopped = |text: &str| {
                let mut m = live_assistant(text, now());
                m["stopReason"] = json!("aborted");
                m
            };
            let text = with_note(&r.text, &unsent_note, tr);
            if !text.is_empty() {
                extra["message"] = stopped(&text);
            }
            let other_text = with_note(&r.text, &unsent_note, !tr);
            frames.push(in_both(r.chat("aborted", extra), tr, |p| {
                if other_text != text {
                    p["message"] = stopped(&other_text);
                }
            }));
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
            // which model answered, and why the one asked for did not
            let other_route = r.route.as_ref().and_then(|n| route_wire(&n.stored(), !tr));
            if let Some(route) = r.route.as_ref().and_then(|n| route_wire(&n.stored(), tr)) {
                if let Some(m) = msg.as_mut() {
                    m["polymindRoute"] = route.clone();
                }
                extra["polymindRoute"] = route;
            }
            if let Some(m) = msg {
                extra["message"] = m;
            }
            let fin = r.chat("final", extra);
            frames.push(in_both(fin, tr, |p| {
                if let Some(o) = other_route {
                    if p["message"].is_object() {
                        p["message"]["polymindRoute"] = o.clone();
                    }
                    p["polymindRoute"] = o;
                }
            }));
        }
        r.terminal_sent = true;
    }
    lk(&ctx.status).insert(session_id.clone(), SessionStatus { status, run_id: oc_run.clone(), error: error.clone() });
    // A failed run's key is not remembered: the same message sent again (a retry, or a send the UI made with the key
    // it had before the failure) must start a new run instead of being answered "ok" and silently dropped.
    if error.is_none() {
        ctx.remember_done(&session_id, &oc_run);
    }
    lk(&ctx.seq).remove(&session_id);
    for f in frames {
        ctx.emit(f);
    }
    if let Ok(Some(meta)) = ctx.deps.store.get_session(&session_id).await {
        ctx.emit_session_changed(&meta, "run-end").await;
    }
    drop(finishing);
    if parent.is_none() {
        // Not awaited: the send lock may be held by a delete that waits for more events of this chat, and this task is
        // the one that handles them.
        let ctx = ctx.clone();
        tokio::spawn(async move { crate::send::drain_queue(&ctx, &session_id).await });
    }
}

/// Why a tool did not run, read from the engine's error text. A closed approval always reads "The user denied
/// permission to run `x`. Reason: r"; when nobody answered, the reason the gate or the engine wrote says whether the
/// run was stopped or the time ran out, so the card does not read as the user's "Denied". Keep the lists in step with
/// gate.rs, pm-engine agentloop.rs and the UI's polymind/chat/tool-outcome.ts.
pub(crate) fn tool_outcome(output: &str, is_error: bool) -> Option<&'static str> {
    const STOPPED: [&str; 4] = ["cancelled", "run cancelled", "application closing", "permission request dropped"];
    const TIMED_OUT: [&str; 2] = ["approval expired", "approval timed out"];
    if !is_error {
        return None;
    }
    if output.starts_with("The user denied permission") {
        let reason = output.rsplit_once("Reason: ").map(|(_, r)| r.trim().to_lowercase());
        return Some(match reason.as_deref() {
            Some(r) if TIMED_OUT.contains(&r) => "timed-out",
            Some(r) if STOPPED.contains(&r) => "stopped",
            _ => "denied",
        });
    }
    if output.starts_with("Plan mode is active") {
        return Some("plan-blocked");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_outcome_tells_stopped_and_timed_out_apart_from_denied() {
        // the texts pm-engine agentloop.rs writes for a closed approval, with the reasons the gate and engine use
        let denied = |r: &str| format!("The user denied permission to run `bash`. Reason: {r}");
        assert_eq!(tool_outcome("The user denied permission to run `bash`.", true), Some("denied"));
        assert_eq!(tool_outcome(&denied("not now"), true), Some("denied"));
        for r in ["cancelled", "run cancelled", "application closing", "permission request dropped"] {
            assert_eq!(tool_outcome(&denied(r), true), Some("stopped"), "{r}");
        }
        for r in ["approval expired", "approval timed out"] {
            assert_eq!(tool_outcome(&denied(r), true), Some("timed-out"), "{r}");
        }
        assert_eq!(tool_outcome("Plan mode is active: edits are blocked.", true), Some("plan-blocked"));
        assert_eq!(tool_outcome("command failed", true), None);
        // a normal result is never an outcome, whatever its text
        assert_eq!(tool_outcome(&denied("cancelled"), false), None);
    }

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
        let refused = "Automation 'x' failed: the project folder '/work/a' does not exist";
        assert_eq!(slash_notice_text(refused, true), "'x' otomasyonu başarısız oldu: '/work/a' proje klasörü bulunamadı.");
        assert_eq!(slash_notice_text(refused, false), refused);
        assert_eq!(
            slash_notice_text("Automation 'x' delivery failed: webhook 'y' failed: 500", true),
            "'x' otomasyonunun sonucu iletilemedi: webhook 'y' failed: 500"
        );
        assert_eq!(slash_notice_text("Model error: boom", true), "Model hatası: boom");
        assert_eq!(slash_notice_text("Conversation compacted to fit the context window", true), "Sohbet, bağlam penceresine sığması için özetlendi");
        assert_eq!(slash_notice_text("Model error: boom", false), "Model error: boom");
    }

    #[test]
    fn a_kept_notice_reaches_its_own_run_only() {
        let t0 = 1_000_000;
        let stash = |run: &str, m: &str| lk(pending_notices()).entry(run.into()).or_default().push((t0, NoticeLevel::Warn, m.to_string()));
        // `edit_and_resend` warns, then starts its run: the warning must not be dropped, nor shown in another chat
        stash("kept-run-1", "restore warning");
        assert!(take_pending_notices("kept-run-2", t0 + 10).is_empty(), "another run takes nothing");
        let got = take_pending_notices("kept-run-1", t0 + 20);
        assert_eq!(got.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>(), ["restore warning"]);
        assert!(take_pending_notices("kept-run-1", t0 + 30).is_empty(), "taken once");
        // the notice of a run that never came is dropped
        stash("kept-run-3", "old");
        take_pending_notices("kept-run-4", t0 + RUN_NOTICE_WINDOW_MS + 1);
        assert!(!lk(pending_notices()).contains_key("kept-run-3"));
    }

    #[test]
    fn a_failed_compaction_is_a_warning_and_not_a_compaction() {
        let stream = |level, m: &str| notice_stream(level, notice_code(m));
        for level in [NoticeLevel::Info, NoticeLevel::Warn, NoticeLevel::Error] {
            assert_eq!(stream(level, "Compaction failed: no model answered"), ("notice", "warning"));
        }
        for m in ["Conversation compacted: older turns were summarized.", "Conversation compacted to fit the context window"] {
            assert_eq!(stream(NoticeLevel::Info, m), ("compaction", "end"));
        }
        // the word alone does not make it one
        assert_eq!(stream(NoticeLevel::Info, "Nothing to compact yet."), ("notice", "info"));
        assert_eq!(stream(NoticeLevel::Warn, "Model error: compact model not found"), ("notice", "warning"));
    }

    #[test]
    fn an_unclaimed_router_switch_goes_to_the_run_answered_by_its_target() {
        let m = |s: &str| -> ModelRef { s.parse().unwrap() };
        {
            let mut st = lk(router_fallbacks());
            for (f, t) in [("zz1/a", "zz1/b"), ("zz1/b", "zz1/c"), ("zz2/a", "zz2/b")] {
                st.push(RouterFallback { at: Instant::now(), from: m(f), to: m(t), code: "rate_limit", claimed: false });
            }
        }
        // a run answered by zz1/c takes the whole chain a -> b -> c, oldest first
        let chain = claim_router_chain(&m("zz1/c"));
        assert_eq!(chain.iter().map(|(f, t, _)| format!("{f}>{t}")).collect::<Vec<_>>(), vec!["zz1/a>zz1/b", "zz1/b>zz1/c"]);
        // claimed once only; another switch stays for its own run
        assert!(claim_router_chain(&m("zz1/c")).is_empty());
        assert_eq!(claim_router_chain(&m("zz2/b")).len(), 1);
    }

    #[test]
    fn the_danger_warning_follows_the_reader() {
        let p = json!({ "id": "a", "request": { "warningCode": "dangerous", "warningText": "This action is classified as dangerous." } });
        assert_eq!(localize_approval_payload(&p, true)["request"]["warningText"], "Bu işlem tehlikeli olarak sınıflandırıldı.");
        assert_eq!(localize_approval_payload(&p, false)["request"]["warningText"], "This action is classified as dangerous.");
        let plain = json!({ "id": "b", "request": { "command": "ls" } });
        assert_eq!(localize_approval_payload(&plain, true), plain);
    }

    #[test]
    fn an_approval_is_kept_in_both_languages_for_each_reader() {
        // S2-144: the note on an edit that will fail is language text too, not only the warning line
        let input = json!({ "path": "a.txt", "old_string": "x", "new_string": "y" });
        let en = json!({ "id": "a", "request": { "detail": failed_edit_preview(&input, false).unwrap() } });
        let tr = json!({ "id": "a", "request": { "detail": failed_edit_preview(&input, true).unwrap() } });
        let info = ApprovalInfo {
            id: "a".into(),
            kind: ApprovalKind::Exec,
            payload: en.clone(),
            engine_run_id: "r".into(),
            session_key: String::new(),
            created_at: 0,
            expires_at: 0,
            full_diff: None,
            dangerous: false,
            turkish: false,
            payload_other: tr.clone(),
        };
        assert_eq!(info.payload_in(false), en);
        assert_eq!(info.payload_in(true), tr);
        assert!(info.payload_in(true)["request"]["detail"].as_str().unwrap().contains("Değiştirilecek metin:"));
        assert!(info.payload_in(false)["request"]["detail"].as_str().unwrap().contains("Text to replace:"));
    }

    #[test]
    fn a_local_install_card_names_what_it_installs() {
        assert_eq!(local_install_title(&json!({ "runtime": "ollama" }), false), "Install Ollama");
        assert_eq!(local_install_title(&json!({ "runtime": "lmstudio" }), true), "LM Studio kurulumu");
        assert_eq!(local_install_title(&json!({}), false), "Install a local runtime");
    }

    #[tokio::test]
    async fn a_request_answers_in_its_own_windows_language() {
        assert!(with_request_language(true, async { REQUEST_TURKISH.try_with(|t| *t).unwrap() }).await);
        assert!(!with_request_language(false, async { REQUEST_TURKISH.try_with(|t| *t).unwrap() }).await);
        assert!(REQUEST_TURKISH.try_with(|t| *t).is_err(), "outside a request the last window decides");
    }

    #[test]
    fn team_errors_are_coded_and_translated() {
        let m = "invalid: unknown team member '@nobody'";
        assert_eq!(notice_code(m), Some("unknown_team_member"));
        assert!(slash_notice_text(m, true).starts_with("Bilinmeyen ekip üyesi '@nobody'"), "{}", slash_notice_text(m, true));
        assert_eq!(slash_notice_text(m, false), m);
        assert_eq!(notice_code("invalid: maximum sub-agent depth (3) reached"), Some("agent_depth_limit"));
        assert!(slash_notice_text("invalid: maximum sub-agent depth (3) reached", true).contains("(3)"));
        assert_eq!(notice_code("Usage: /council <question>"), Some("slash_usage"));
        assert_eq!(notice_code("Nothing to compact yet."), Some("nothing_to_compact"));
        assert_eq!(notice_code("Stopped after 40 turns (limit reached). Send a new message to continue."), Some("turn_limit"));
        assert_eq!(notice_code("something else"), None);
    }

    #[test]
    fn stop_notices_are_coded_and_translated() {
        // S2-30: `/stop` answers without a model call; the answer follows the window and carries a code
        let (stopped, idle) = (pm_engine::slash_text::STOPPED, pm_engine::slash_text::NOTHING_TO_STOP);
        assert_eq!(slash_notice_text(stopped, true), "Çalışan yanıt durduruldu.");
        assert_eq!(slash_notice_text(idle, true), "Bu sohbette çalışan bir yanıt yok.");
        assert_eq!(slash_notice_text(stopped, false), stopped);
        assert_eq!(notice_code(stopped), Some("stopped"));
        assert_eq!(notice_code(idle), Some("nothing_to_stop"));
        // `/help`: a Turkish heading and Turkish built-in descriptions; a workflow's own text stays as written
        let help = "Commands:\n/stop - Stop the reply that is running in this chat\n/help - List available commands\n/stop-all - my workflow\n/plan - Mine";
        assert_eq!(
            slash_notice_text(help, true),
            "Komutlar:\n/stop - Bu sohbette çalışan yanıtı durdur\n/help - Kullanılabilir komutları listele\n/stop-all - my workflow\n/plan - Mine"
        );
        assert_eq!(slash_notice_text(help, false), help);
    }

    #[test]
    fn a_routing_dead_end_names_the_filter_to_turn_off() {
        // S2-94: the texts pm-router routing.rs writes, with its blocking_filter_note
        let auto = "model not found: no usable model matches tags [] + tool support. Enable a provider and add a key (or start a local runtime) in Settings. Blocking routing filter: only, free-only.";
        let en = friendly_error(auto, false);
        assert!(en.starts_with("No usable model matches") && en.ends_with(" Turn off this routing filter: only these providers, free models only."), "{en}");
        let tr = friendly_error(auto, true);
        assert!(tr.ends_with(" Şu yönlendirme filtresini kapatın: yalnızca bu sağlayıcılar, yalnızca ücretsiz modeller."), "{tr}");
        assert!(!tr.contains("Blocking") && !tr.contains("free-only"), "{tr}");
        let picked = "Model error: model not found: none of the requested models passed the routing filters (only/ignore/free-only/capabilities) Blocking routing filter: ignore, capabilities.";
        let en = friendly_error(picked, false);
        assert_eq!(en, "Your routing filters leave out the model you picked. Turn off this routing filter: ignored providers, required capabilities.");
        let tr = friendly_error(picked, true);
        assert!(tr.contains("yok sayılan sağlayıcılar, gerekli yetenekler") && !tr.contains("only/ignore"), "{tr}");
        // no filter named: the old texts stay
        let plain = "none of the requested models passed the routing filters (only/ignore/free-only/capabilities)";
        assert!(friendly_error(plain, false).contains("images"));
        assert!(!friendly_error("model not found: no usable model matches tags [] + tool support.", false).contains("routing filter"));
        // an unknown name is left out, not shown raw
        assert_eq!(blocking_filter_text("x Blocking routing filter: price-cap.", false), "");
    }

    fn provider_status(id: &str, name: &str, cooldowns: &[Option<i64>]) -> ProviderStatus {
        let all: Vec<ProviderConfig> = serde_json::from_str(pm_router::Router::builtin_catalog()).unwrap();
        let mut config = all.into_iter().next().unwrap();
        config.id = id.into();
        config.display_name = name.into();
        let key = |c: &Option<i64>| KeyInfo { provider_id: id.into(), label: "k".into(), masked: String::new(), priority: 0, enabled: true, cooldown_until: *c, last_error: None };
        ProviderStatus {
            config,
            enabled: true,
            health: ProviderHealth::RateLimited,
            keys: cooldowns.iter().map(key).collect(),
            model_count: 1,
            requests_today: 0,
            tokens_today: 0,
            last_error: None,
        }
    }

    #[test]
    fn a_rate_limit_names_the_provider_and_the_wait() {
        // S1-29: Groq's key is parked for 10.86 s (it named the delay), or for the router's default time
        let t = 1_000_000;
        let ps = [provider_status("groq", "Groq", &[Some(t + 10_860)]), provider_status("cerebras", "Cerebras", &[Some(t + 5_000), None])];
        let raw = "rate limited: all 1 attempt(s) failed: groq/llama [key k]: rate limited: HTTP 429: SECRET BODY";
        let l = LimitInfo::new(raw, None, &ps, t);
        assert_eq!(friendly_error_with(raw, false, &l), "Busy: Groq limit reached. Usable again in about 11 s, or pick another model.");
        assert_eq!(friendly_error_with(raw, true, &l), "Meşgul: Groq sınırına ulaşıldı. Yaklaşık 11 sn sonra yeniden kullanılabilir ya da başka bir model seçin.");
        // the notice reads the same as the run's error
        let notice = format!("Model error: {raw}");
        for tr in [false, true] {
            assert_eq!(notice_text(&notice, tr, &LimitInfo::new(&notice, None, &ps, t)), friendly_error_with(raw, tr, &l));
        }
        // two providers: neither is blamed alone; a provider with a free key says nothing about the wait
        let two = "rate limited: all 2 attempt(s) failed: groq/a: rate limited: x; cerebras/b: rate limited: y";
        assert_eq!(LimitInfo::new(two, None, &ps, t), LimitInfo { provider: None, wait_ms: Some(10_860) });
        let free_key = "rate limited: all 1 attempt(s) failed: cerebras/b: rate limited: y";
        assert_eq!(LimitInfo::new(free_key, None, &ps, t), LimitInfo { provider: Some("Cerebras".into()), wait_ms: None });
        let more = "rate limited: all 4 attempt(s) failed: groq/a: x; groq/b: x; groq/c: x; +1 more";
        assert_eq!(LimitInfo::new(more, None, &ps, t).provider, None);
        // an answer that broke off names no model: the run's own provider
        assert_eq!(LimitInfo::new("rate limited: x", Some("groq"), &ps, t).provider.as_deref(), Some("Groq"));
        // nothing was tried: the router's own wait
        let parked = "rate limited: all 0 attempt(s) failed. Skipped 1 model(s) (cooling down: 1). Keys are cooling down after earlier rate limits; the first one is usable again in about 12 minutes.";
        assert_eq!(friendly_error_with(parked, false, &LimitInfo::new(parked, None, &ps, t)), "Busy: the provider's limit is reached. Usable again in about 12 min, or pick another model.");
        assert_eq!(LimitInfo::from_text("rate limited: HTTP 429: Please try again in 10.86s.").wait_ms, Some(10_860));
        // only a rate limit has a wait, and a text shown later (automations) tells none
        assert_eq!(LimitInfo::new("server error (503): all 1 attempt(s) failed: groq/a: try again in 5s", None, &ps, t), LimitInfo::default());
        assert_eq!(friendly_error(parked, false), "Busy: the provider's limit is reached. Try again in a moment, or pick another model.");
        assert_eq!([wait_text(88_001, false), wait_text(89_001, false), wait_text(90_000, true), wait_text(7_200_000, true)], ["89 s", "2 min", "2 dk", "2 sa"]);
    }

    #[test]
    fn no_provider_text_is_shown_in_any_language() {
        let body = "SECRET BODY {\"error\":1}";
        let errors = [
            ProviderError::Auth { message: body.into() },
            ProviderError::RateLimited { retry_after_ms: None, message: body.into() },
            ProviderError::QuotaExhausted { message: format!("HTTP 402: {body}") },
            ProviderError::QuotaExhausted { message: body.into() },
            ProviderError::ContextTooLong { message: body.into() },
            ProviderError::BadRequest { message: body.into() },
            ProviderError::ModelNotFound { message: body.into() },
            ProviderError::Network { message: body.into() },
            ProviderError::Server { status: 503, message: body.into() },
            ProviderError::Unsupported { message: body.into() },
            ProviderError::Other { message: format!("HTTP 418: {body}") },
            ProviderError::Other { message: "all 1 attempt(s) failed: a/x: SECRET BODY".into() },
            ProviderError::Other { message: body.into() },
        ];
        for e in errors {
            let raw = e.to_string();
            let (en, tr) = (friendly_error(&raw, false), friendly_error(&raw, true));
            assert!(!en.contains("SECRET") && !tr.contains("SECRET") && en != tr, "{raw}: {en} / {tr}");
            for prefix in ["Model error: ", "Compaction failed: ", "Automation 'x' failed: "] {
                for turkish in [false, true] {
                    let n = slash_notice_text(&format!("{prefix}{raw}"), turkish);
                    assert!(!n.contains("SECRET"), "{n}");
                }
            }
        }
        // a 402 is not a rate limit, in either language
        let paid = "quota exhausted: all 1 attempt(s) failed: a/x: quota exhausted: HTTP 402: x";
        assert!(friendly_error(paid, false).starts_with("This model is not free on your account"));
        assert!(friendly_error(paid, true).starts_with("Bu model hesabınızda ücretsiz değil"));
        assert!(friendly_error("authentication failed: no model could be tried (no provider had usable credentials). Add an API key for one of these providers in Settings.", false).starts_with("No key is added"));
        assert!(friendly_error("unsupported: 'codex' CLI not found in PATH (install it and log in)", true).starts_with("Bu modelin uygulaması başlatılamadı"));
    }

    #[test]
    fn a_key_the_keychain_cannot_read_is_not_a_missing_key() {
        // S1-30: pm-router routing.rs words the Auth error so; the summary before it may quote providers
        let raw = "All 1 providers failed: groq/x (auth). The saved key could not be read from the system keychain; unlock the keychain or allow Polymind to read it, or add the key again in Settings.";
        assert_eq!(friendly_error(raw, false), "Key could not be read. Unlock the keychain or add the key again.");
        assert_eq!(friendly_error(raw, true), "Anahtar okunamadı. Anahtar zincirinin kilidini açın ya da anahtarı yeniden ekleyin.");
        assert!(slash_notice_text(&format!("Model error: {raw}"), true).starts_with("Model hatası: Anahtar okunamadı."));
    }

    #[test]
    fn a_finished_model_listing_reaches_the_picker_and_accounts() {
        // the router lists a new key's models in the background and says `router.models` when done
        let names = |t: &str| status_change_events(t).into_iter().map(|(e, _)| e).collect::<Vec<_>>();
        assert_eq!(names("router.models"), ["chat.metadata.changed", "polymind.accounts.changed"]);
        assert_eq!(status_change_events("router.models")[1].1["scope"], "models");
        assert_eq!(names("catalog"), ["chat.metadata.changed"]);
        assert_eq!(names("mcp.server"), ["config.changed"]);
        assert!(names("media_job").is_empty());
    }

    #[test]
    fn a_council_approval_is_once_only_and_not_tied_to_a_chat() {
        // S2-142: polymind_council.rs UiGate::ask marks its requests with `council: true`
        let req = |tool: &str, input: Value, risk: RiskLevel| PermissionRequest {
            id: "a".into(),
            session_id: "council:r".into(),
            run_id: "r".into(),
            tool: tool.into(),
            input,
            risk,
            summary: String::new(),
            diff: None,
        };
        let (allowed, detached) = approval_scope(&req("test", json!({ "action": "test", "detail": "x", "council": true }), RiskLevel::Execute));
        assert_eq!(allowed, json!(["allow-once", "deny"]));
        assert!(detached);
        let (allowed, detached) = approval_scope(&req("bash", json!({ "command": "ls" }), RiskLevel::Execute));
        assert_eq!(allowed, json!(["allow-once", "allow-always", "deny"]));
        assert!(!detached);
        assert_eq!(approval_scope(&req("bash", json!({}), RiskLevel::Dangerous)), (json!(["allow-once", "deny"]), false));
        assert_eq!(approval_scope(&req(LOCAL_INSTALL_TOOL, json!({}), RiskLevel::Execute)), (json!(["allow-once", "deny"]), true));
    }

    #[test]
    fn fallback_notice_follows_the_language() {
        assert_eq!(fallback_notice("a/x", "b/y", "rate_limit", false), "b/y is answering: a/x was skipped because it hit a rate limit or its quota.");
        let t = fallback_notice("a/x", "b/y", "rate_limit", true);
        assert!(t.starts_with("Yanıtı b/y veriyor: a/x atlandı") && !t.contains("skipped"), "{t}");
    }

    #[test]
    fn router_and_engine_fallbacks_make_one_note() {
        let (a, b, c) = (ModelRef::new("p", "a"), ModelRef::new("q", "b"), ModelRef::new("r", "c"));
        let mut note = None;
        // the router reports the real reason first, the engine repeats the switch with a generic one
        assert!(merge_route(&mut note, &a, &b, "rate_limit"));
        assert!(!merge_route(&mut note, &a, &b, "unavailable"));
        assert_eq!(note.as_ref().unwrap().code, "rate_limit");
        // the router went on to a third model: one switch a -> c, still with the first reason
        note.as_mut().unwrap().unsaved = false;
        assert!(merge_route(&mut note, &b, &c, "server_error"));
        let n = note.clone().unwrap();
        assert_eq!((n.from.clone(), n.to.clone(), n.code, n.unsaved), (a.clone(), c.clone(), "rate_limit", true));
        assert!(!merge_route(&mut note, &a, &c, "unavailable"));
        // a generic note learns the reason when it comes later
        let mut g = None;
        merge_route(&mut g, &a, &b, "unavailable");
        g.as_mut().unwrap().unsaved = false;
        assert!(!merge_route(&mut g, &a, &b, "no_key"));
        assert_eq!(g.as_ref().map(|n| (n.code, n.unsaved)), Some(("no_key", true)));
        assert_eq!(n.stored()["reasonCode"], "rate_limit");
        // each switch keeps its own reason
        let hops: Vec<&str> = n.hops.iter().map(|h| h.2).collect();
        assert_eq!(hops, vec!["rate_limit", "server_error"]);
        assert_eq!(n.stored()["hops"][1]["reasonCode"], "server_error");
        // the engine repeating the second hop with a generic reason changes nothing
        let mut again = note.clone();
        again.as_mut().unwrap().unsaved = false;
        assert!(!merge_route(&mut again, &b, &c, "unavailable"));
        assert_eq!(again.unwrap().hops.len(), 2);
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
        // a deleted or unknown provider (pm-router): no advice about keys or tags
        let off = "model not found: all 0 attempt(s) failed. Skipped 1 model(s) (the provider is switched off: 1). That provider is switched off or its app is not installed; turn it on in Settings or pick another model.";
        assert!(friendly_error(off, false).starts_with("The provider of this model is switched off") && friendly_error(off, true).starts_with("Bu modelin sağlayıcısı kapalı"));
        let gone = "model not found: lab/m. That provider is not set up in Polymind; pick another model.";
        assert_eq!(friendly_error(gone, false), "The provider of this model is not set up in Polymind. Pick another model.");
        assert_eq!(friendly_error(gone, true), "Bu modelin sağlayıcısı Polymind'de kurulu değil. Başka bir model seçin.");
        // S1-61: the router's opt-in hint reads in the window's language
        for (kind, tr_word) in [("Signed-in subscription apps", "abonelik uygulamalarını"), ("Trial providers", "Deneme sağlayıcılarını")] {
            let raw = format!("model not found: no usable model matches tags [] + tool support. Enable a provider and add a key (or start a local runtime) in Settings. {kind} are used by Auto only when you allow them under Routing, or pick one of their models.");
            let t = friendly_error(&raw, true);
            assert!(t.contains(tr_word) && t.contains("Yönlendirme") && !t.contains("Routing"), "{t}");
            assert!(friendly_error(&raw, false).contains("allow them under Routing"));
        }
    }

    #[test]
    fn fallback_frames_carry_both_languages() {
        let mut r = RunState::new("R".into(), "s".into(), "agent:main:main".into(), "main".into(), None);
        let (a, b): (ModelRef, ModelRef) = ("groq/a".parse().unwrap(), "cerebras/b".parse().unwrap());
        let mut frames = Vec::new();
        apply_route(&mut r, &a, &b, "rate_limit", true, &mut frames);
        let notice = frames.iter().find(|f| f.payload["stream"] == "notice").unwrap();
        assert!(notice.payload_for(true)["data"]["message"].as_str().unwrap().starts_with("Yanıtı cerebras/b veriyor"));
        assert!(notice.payload_for(false)["data"]["message"].as_str().unwrap().starts_with("cerebras/b is answering"));
        let life = frames.iter().find(|f| f.payload["data"]["phase"] == "fallback").unwrap();
        assert_eq!(life.payload_for(false)["data"]["reason"], fallback_reason_text("rate_limit", false));
        assert_eq!(life.payload_for(false)["seq"], life.payload_for(true)["seq"]);
    }

    #[test]
    fn provider_text_outside_the_router_is_redacted() {
        // a CLI agent or local runtime error that never passed through the router
        let raw = "Rate limit reached in organization org_01HZX9ABCDEF2345 for key sk-proj-********************wxyz9";
        for tr in [false, true] {
            let t = friendly_error(raw, tr);
            assert!(!t.contains("org_01HZX9ABCDEF2345") && !t.contains("wxyz9") && !t.contains("sk-proj"), "{t}");
            assert!(t.contains("[id]") && t.contains("[key]"), "{t}");
            // the engine's "Model error: ..." notice goes the same way, in both languages
            let n = slash_notice_text(&format!("Model error: {raw}"), tr);
            assert!(!n.contains("org_01HZX9ABCDEF2345") && !n.contains("wxyz9"), "{n}");
        }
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
    fn an_edit_that_cannot_apply_says_so_instead_of_a_fake_diff() {
        let d = failed_edit_preview(&json!({ "path": "src/a.rs", "old_string": "port: 8080", "new_string": "port: 3000" }), false).unwrap();
        assert!(d.starts_with("src/a.rs could not be read") && !d.contains("@@"), "{d}");
        assert!(d.contains("port: 8080") && d.contains("port: 3000"));
        assert!(failed_edit_preview(&json!({ "path": "a", "old_string": "x", "new_string": "y" }), true).unwrap().contains("başarısız olacak"));
        assert!(failed_edit_preview(&json!({ "path": "a" }), false).is_none());
    }

    #[test]
    fn non_shell_approvals_show_their_input() {
        assert_eq!(args_suffix("cleanup", "demo_cleanup", &json!({ "path": "target" })), " path=target");
        assert_eq!(args_suffix("cleanup", "Delete target", &json!({ "path": "target" })), "", "already in the summary");
        assert_eq!(args_suffix("t", "x", &json!({ "n": 3, "skip": null })), " n=3");
        assert!(args_suffix("t", "x", &json!({ "s": "a".repeat(500) })).chars().count() < 220);
        // an install card shows the command that runs and nothing else; a council step has no inner flags in its text
        assert_eq!(args_suffix(LOCAL_INSTALL_TOOL, "brew install --cask lm-studio", &json!({ "runtime": "lmstudio" })), "");
        assert_eq!(args_suffix("test", "[test] cargo test", &json!({ "action": "test", "council": true, "timeoutMs": 900_000 })), "");
    }

    #[test]
    fn a_council_card_expires_when_the_council_gives_up() {
        let six_hours = 6 * 3_600_000;
        assert_eq!(approval_ttl_ms(six_hours, &json!({ "council": true, "timeoutMs": 900_000 })), 900_000);
        assert_eq!(approval_ttl_ms(60_000, &json!({ "council": true, "timeoutMs": 900_000 })), 60_000, "the gate still gives up first");
        assert_eq!(approval_ttl_ms(six_hours, &json!({ "council": true })), six_hours);
        // a tool's own argument of that name means something else
        assert_eq!(approval_ttl_ms(six_hours, &json!({ "timeoutMs": 5 })), six_hours);
        assert!(is_shell_tool("bash") && !is_shell_tool("demo_cleanup"));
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
