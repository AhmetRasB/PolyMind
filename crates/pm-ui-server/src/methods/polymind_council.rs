//! `polymind.council.*`: the AgentCouncil port (roles, deliberation, Execute Plan pipeline, history).
//!
//! * `polymind.council.agents` / `.agents.pin` / `.members`: installed CLI agents, model pins, picker data.
//! * `polymind.council.roles.get` / `.roles.set`: [`RoleConfig`] persisted in the store, per project.
//! * `polymind.council.projects.scan`: AgentCouncil's project selector.
//! * `polymind.council.discuss` / `.execute` / `.abort`: runs; progress streams as the
//!   `polymind.council.event` event (the `CouncilEnvelope` payloads of `pm-council`, plus `planReady` / `outcome`).
//! * `polymind.council.run.get` / `.runs` / `.session.get`: state recovery for a UI that reloaded.
//! * `polymind.council.history.list` / `.history.get` / `.history.resume`: saved session reports.
//!
//! Every shell command of the Execute Plan pipeline (and the agents' write access) is confirmed through the
//! regular approval flow (`exec.approval.requested`), see [`UiGate`].

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use pm_council::{
    agent_meta, agent_metas, canonical_project_path, detect_agents, discover_bin, find_project, is_ready, list_history, plan_from_responses, probe_version,
    project_key, role_info, roles_table, save_session, scan_projects, session_status, take_other_language, task_title, AgentResponse, Council, CouncilEnv, CouncilEnvelope,
    CouncilEvents, CouncilTurn, ExecutionGate, Lang, ModelMemberRunner, PlanExecutor, RoleConfig, ROLE_ORDER,
};
use pm_council::member::MemberRef;
use pm_types::*;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::ctx::UiCtx;
use crate::hub::OutFrame;
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "polymind.council.agents",
    "polymind.council.agents.pin",
    "polymind.council.members",
    "polymind.council.roles.get",
    "polymind.council.roles.set",
    "polymind.council.projects.scan",
    "polymind.council.discuss",
    "polymind.council.execute",
    "polymind.council.abort",
    "polymind.council.runs",
    "polymind.council.run.get",
    "polymind.council.session.get",
    "polymind.council.history.list",
    "polymind.council.history.get",
    "polymind.council.history.resume",
];

/// Event carrying every `CouncilEnvelope` (and the adapter's `planReady` / `outcome` kinds).
pub const EVENT: &str = "polymind.council.event";

const KV_ROLES: &str = "council/roles";
const KV_PINS: &str = "council/pins";
const KV_SOURCE_DIR: &str = "council/source-dir";
const MAX_RUNS: usize = 24;
/// Discussions kept in memory (each holds all its rounds). An older one is still in the saved reports.
const MAX_SESSIONS: usize = 48;
/// Earlier rounds a client may hand over with a new discussion: number and size.
const MAX_SEED_ROUNDS: usize = 100;
const MAX_SEED_BYTES: usize = 2_000_000;
/// Longest member id and model pin (characters).
const MAX_MEMBER_CHARS: usize = 300;
const MAX_PIN_CHARS: usize = 200;
const MAX_EVENTS: usize = 4000;
const MAX_PROMPT_CHARS: usize = 60_000;
/// How long an approval card may stay open before the action is denied.
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(900);
/// An approval card nobody can answer (no UI connected for this long) is denied.
pub const DEFAULT_ORPHAN_GRACE: Duration = Duration::from_secs(60);

// ------------------------------------------------------------------ state

struct RunRec {
    run_id: String,
    mode: &'static str,
    project_name: String,
    project_path: String,
    session_id: String,
    started_at: i64,
    finished_at: Option<i64>,
    success: Option<bool>,
    cancel: CancellationToken,
    events: Vec<Value>,
    outcome: Option<Value>,
    /// The council's own `finished` event, held back until the adapter's closing events (`planReady`,
    /// `outcome`) went out so that `finished` is always the last event of a run.
    held_finished: Option<Value>,
    /// `completed` | `failed` | `cancelled` once finished.
    status: Option<String>,
    /// The user (or a takeover / orphan rule) stopped it.
    cancelled: bool,
    /// No UI was connected at some point during the run (the page was closed or reloaded).
    orphaned: bool,
    /// Approval cards currently open for this run.
    open_approvals: u32,
    /// Language of the page that started the run: the adapter's own messages use it.
    lang: Lang,
}

struct SessionRec {
    id: String,
    project_name: String,
    project_path: String,
    lang: Lang,
    turns: Vec<CouncilTurn>,
    /// Members that must answer for a round to count as ready.
    min_stages: usize,
    /// Roles of the last round (kept in the saved report).
    roles: Option<RoleConfig>,
    /// Report files written by the last save (replaced on the next one).
    saved: Vec<PathBuf>,
    /// Order of last use ([`next_use`]): the least recently used session is dropped first.
    used: u64,
}

fn next_use() -> u64 {
    static USES: AtomicU64 = AtomicU64::new(1);
    USES.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
struct State {
    runs: HashMap<String, RunRec>,
    order: VecDeque<String>,
    sessions: HashMap<String, SessionRec>,
}

impl State {
    /// Keeps `rec`, and drops the least recently used sessions above [`MAX_SESSIONS`] (never one a run still works on).
    fn add_session(&mut self, rec: SessionRec) {
        let new = rec.id.clone();
        self.sessions.insert(new.clone(), rec);
        while self.sessions.len() > MAX_SESSIONS {
            let busy = |id: &str| id == new || self.runs.values().any(|r| r.finished_at.is_none() && r.session_id == id);
            let Some(oldest) = self.sessions.values().filter(|s| !busy(&s.id)).min_by_key(|s| s.used).map(|s| s.id.clone()) else { break };
            self.sessions.remove(&oldest);
        }
    }
}

/// Held while the stored roles or pins are read, changed and written, so two windows do not undo each other's change.
static PREFS_WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
fn st() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long an approval card may stay open (`POLYMIND_COUNCIL_APPROVAL_TIMEOUT_MS` overrides the default).
fn approval_timeout() -> Duration {
    std::env::var("POLYMIND_COUNCIL_APPROVAL_TIMEOUT_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_millis).unwrap_or(DEFAULT_APPROVAL_TIMEOUT)
}

/// How long no UI may be connected before a pending approval is denied (`POLYMIND_COUNCIL_ORPHAN_MS` overrides it).
fn orphan_grace() -> Duration {
    std::env::var("POLYMIND_COUNCIL_ORPHAN_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_millis).unwrap_or(DEFAULT_ORPHAN_GRACE)
}

/// Resolves once no UI connection has been open for `grace` in a row.
async fn clients_gone_for(ctx: &UiCtx, grace: Duration) {
    let mut since: Option<Instant> = None;
    loop {
        if ctx.deps.hub.client_count() == 0 {
            if since.get_or_insert_with(Instant::now).elapsed() >= grace {
                return;
            }
        } else {
            since = None;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Marks the run as orphaned as soon as no UI is connected (checked until the run ends).
fn spawn_watchdog(ctx: &Arc<UiCtx>, run_id: &str) {
    let ctx = ctx.clone();
    let run_id = run_id.to_string();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let gone = ctx.deps.hub.client_count() == 0;
            let mut s = st();
            match s.runs.get_mut(&run_id) {
                Some(r) if r.finished_at.is_none() => {
                    if gone {
                        r.orphaned = true;
                    }
                }
                _ => return,
            }
        }
    });
}

/// Record the event in the run log and broadcast it, to each window in its own language.
fn publish(ctx: &UiCtx, run_id: &str, payload: Value) {
    if record_event(run_id, &payload) {
        ctx.emit(frame_of(payload));
    }
}

/// The frame of a council payload. The copy in the other language that `pm-council` puts inside
/// ([`pm_council::OTHER_LANGUAGE`]) becomes the frame's own: a window gets one language, never both (S2-174).
fn frame_of(mut payload: Value) -> OutFrame {
    match take_other_language(&mut payload) {
        Some((turkish, other)) => OutFrame::new(EVENT, payload).with_other_language(turkish, other),
        None => OutFrame::new(EVENT, payload),
    }
}

/// A payload the adapter makes itself, in `lang`, carrying its copy in the other language like the council's own events.
fn in_languages(lang: Lang, make: impl Fn(Lang) -> Value) -> Value {
    let (mut payload, other) = (make(lang), make(lang.toggled()));
    if payload.is_object() && other != payload {
        payload[pm_council::OTHER_LANGUAGE] = json!({ "lang": lang.toggled(), "payload": other });
    }
    payload
}

/// A logged event as a reader in `lang` sees it.
fn logged_event(event: &Value, lang: Lang) -> Value {
    let mut payload = event.clone();
    match take_other_language(&mut payload) {
        Some((turkish, other)) if turkish != lang.is_tr() => other,
        _ => payload,
    }
}

/// The language of the reader of an answer: what the page asked for, else the language of its window.
fn reader_lang(ctx: &UiCtx, p: &Value) -> Lang {
    p_str(p, "lang").and_then(Lang::parse).unwrap_or(if crate::translate::prefers_turkish(ctx) { Lang::Tr } else { Lang::En })
}

/// Tells every window that saved council choices changed, so an open Council page reads them again. The event has no
/// `runId`: it belongs to no run.
fn prefs_changed(ctx: &UiCtx, kind: &str, extra: Value) {
    let mut payload = extra;
    payload["kind"] = json!(kind);
    payload["ts"] = json!(now());
    ctx.emit(OutFrame::new(EVENT, payload));
}

/// Keeps `payload` in the run log; false when it must not be sent now (held `finished`, or the run already ended).
fn record_event(run_id: &str, payload: &Value) -> bool {
    let is_finished = payload.get("kind").and_then(Value::as_str) == Some("finished");
    let mut s = st();
    if let Some(r) = s.runs.get_mut(run_id) {
        // A run that was already ended (stopped, or force-finished because its task did not wind down) sends
        // nothing more: `finished` stays the last event the page sees.
        if r.finished_at.is_some() {
            return false;
        }
        if is_finished {
            r.held_finished = Some(payload.clone());
            return false;
        }
        if r.events.len() < MAX_EVENTS {
            r.events.push(payload.clone());
        }
    }
    true
}

/// A failed or stopped `finished` event the adapter makes itself (`message` in English): what the run log keeps (the
/// page's language, with its copy in the other one) and the frame that gives each window its own (S2-174).
fn adapter_finished(run_id: &str, mode: &str, message: &str, status: &str, lang: Lang) -> (Value, OutFrame) {
    let make = |lang: Lang| {
        serde_json::to_value(CouncilEnvelope {
            run_id: run_id.to_string(),
            event: pm_council::CouncilEvent::Finished { mode: mode.into(), success: false, message: adapter_text(message, lang), status: status.into() },
        })
        .unwrap_or(Value::Null)
    };
    let payload = in_languages(lang, make);
    (payload.clone(), frame_of(payload))
}

/// Send the run's `finished` event (the held one, or a synthesized one when the work ended without it).
fn release_finished(ctx: &Arc<UiCtx>, run_id: &str, mode: &str, crashed: bool) {
    let frame = {
        let mut s = st();
        let Some(r) = s.runs.get_mut(run_id) else { return };
        if r.finished_at.is_some() {
            return;
        }
        let lang = r.lang;
        let (payload, frame) = match r.held_finished.take() {
            Some(p) => (p.clone(), frame_of(p)),
            None => {
                let message = if crashed { "internal error" } else { "ended without result" };
                adapter_finished(run_id, mode, message, if r.cancelled { "cancelled" } else { "failed" }, lang)
            }
        };
        r.finished_at = Some(now());
        r.success = payload.get("success").and_then(Value::as_bool);
        let status = payload.get("status").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| if r.success == Some(true) { "completed".into() } else { "failed".into() });
        if status == "cancelled" {
            r.cancelled = true;
        }
        r.status = Some(status);
        if r.events.len() < MAX_EVENTS {
            r.events.push(payload);
        }
        frame
    };
    ctx.emit(frame);
}

/// End a run whose task did not stop in time: the project lock is released and the UI gets a `finished` event.
fn force_finish(ctx: &Arc<UiCtx>, run_id: &str, message: &str) {
    let frame = {
        let mut s = st();
        let Some(r) = s.runs.get_mut(run_id) else { return };
        if r.finished_at.is_some() {
            return;
        }
        let (payload, frame) = adapter_finished(run_id, r.mode, message, "cancelled", r.lang);
        r.finished_at = Some(now());
        r.success = Some(false);
        r.cancelled = true;
        r.status = Some("cancelled".into());
        r.held_finished = None;
        if r.events.len() < MAX_EVENTS {
            r.events.push(payload);
        }
        frame
    };
    ctx.emit(frame);
}

fn sink_for(ctx: &Arc<UiCtx>, run_id: &str) -> EventSink {
    let ctx = ctx.clone();
    let run_id = run_id.to_string();
    EventSink::new(move |e| {
        if let AgentEvent::Status { topic, payload } = e {
            if topic == pm_council::TOPIC {
                publish(&ctx, &run_id, payload);
            }
        }
    })
}

/// Registers a run. The project lock is re-checked under the same lock that inserts the run, so two runs started
/// at the same moment for one project cannot both pass [`claim_project`].
fn register_run(rec: RunRec) -> Result<(), RpcError> {
    let mut s = st();
    if s.runs.contains_key(&rec.run_id) {
        return Err(RpcError::invalid("runId already used").with_detail_code("COUNCIL_RUN_ID_USED"));
    }
    let key = project_key(&rec.project_path);
    if let Some(b) = s.runs.values().find(|r| r.finished_at.is_none() && project_key(&r.project_path) == key) {
        let blocker = Blocker { run_id: b.run_id.clone(), mode: b.mode, started_at: b.started_at, waiting: b.open_approvals > 0, orphaned: b.orphaned, token: b.cancel.clone() };
        return Err(busy_error(&blocker));
    }
    s.order.push_back(rec.run_id.clone());
    s.runs.insert(rec.run_id.clone(), rec);
    while s.order.len() > MAX_RUNS {
        // never evict a run that is still going
        let Some(pos) = s.order.iter().position(|id| s.runs.get(id).is_none_or(|r| r.finished_at.is_some())) else { break };
        if let Some(id) = s.order.remove(pos) {
            s.runs.remove(&id);
        }
    }
    Ok(())
}

fn run_summary(r: &RunRec) -> Value {
    let status = match (&r.status, r.finished_at) {
        (_, None) => "running".to_string(),
        (Some(s), _) => s.clone(),
        (None, Some(_)) => if r.success == Some(true) { "completed".into() } else { "failed".into() },
    };
    json!({
        "runId": r.run_id, "mode": r.mode, "projectName": r.project_name, "projectPath": r.project_path, "sessionId": r.session_id,
        "canonicalPath": canonical_project_path(&r.project_path),
        "startedAt": r.started_at, "finishedAt": r.finished_at, "success": r.success, "running": r.finished_at.is_none(),
        "status": status, "cancelled": r.cancelled || status == "cancelled", "waitingApproval": r.finished_at.is_none() && r.open_approvals > 0,
        "orphaned": r.orphaned,
    })
}

// ---------------------------------------------------------------- helpers

fn lang_of(p: &Value) -> Lang {
    p_str(p, "lang").and_then(Lang::parse).unwrap_or_default()
}

fn valid_id(s: &str) -> bool {
    (6..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

async fn kv_get(ctx: &UiCtx, key: &str) -> Option<Value> {
    ctx.deps.store.kv_get(key).await.ok().flatten()
}

async fn load_pins(ctx: &UiCtx) -> HashMap<String, String> {
    kv_get(ctx, KV_PINS)
        .await
        .and_then(|v| serde_json::from_value::<HashMap<String, String>>(v).ok())
        .unwrap_or_default()
}

/// The council environment: the host's (fake or real) one, completed with the engine runner, the user's
/// agent profiles as `alias:` members and the persisted model pins.
async fn build_env(ctx: &Arc<UiCtx>) -> Arc<CouncilEnv> {
    let mut env = ctx.deps.extras.council.as_ref().map(|e| (**e).clone()).unwrap_or_default();
    if env.runner.is_none() {
        env.runner = Some(Arc::new(EngineRunner { ctx: ctx.clone() }));
    }
    for a in ctx.load_agents().await {
        let handle = a.handle.trim_start_matches('@').to_string();
        env.aliases.entry(handle).or_insert(a.target.clone());
    }
    for (k, v) in load_pins(ctx).await {
        env.agent_models.entry(k).or_insert(v);
    }
    // picker labels ("Groq · gpt-oss 120B") instead of raw ids in every text the council builds
    let (choices, _) = super::agents::model_choices(ctx).await;
    for m in &choices {
        let (Some(prov), Some(id), Some(name)) = (m["provider"].as_str(), m["id"].as_str(), m["name"].as_str()) else { continue };
        if prov == "polymind" || prov == "preset" {
            continue;
        }
        let label = match m["providerName"].as_str() {
            Some(pn) if !pn.is_empty() => format!("{pn} · {name}"),
            _ => name.to_string(),
        };
        env.member_names.insert(format!("model:{prov}/{id}"), label);
    }
    Arc::new(env)
}

fn history_dir(ctx: &UiCtx) -> PathBuf {
    ctx.deps
        .extras
        .council_history_dir
        .clone()
        .or_else(|| ctx.cfg.data_dir.as_ref().map(|d| d.join("council-history")))
        .unwrap_or_else(|| std::env::temp_dir().join("polymind-council-history"))
}

/// A folder as an error message names it: a huge path is cut.
fn short_path(path: &str) -> String {
    let n = path.chars().count();
    if n <= 200 {
        return path.to_string();
    }
    format!("...{}", path.chars().skip(n - 197).collect::<String>())
}

fn check_project_dir(path: &str) -> Result<PathBuf, RpcError> {
    if path.is_empty() {
        return Err(RpcError::invalid("projectPath required").with_detail_code("COUNCIL_PROJECT_REQUIRED"));
    }
    let p = PathBuf::from(path);
    // a relative path would be read against the server's own working folder
    if !p.is_absolute() || !p.is_dir() {
        return Err(RpcError::invalid(format!("project folder not found: {}", short_path(path))).with_detail_code("COUNCIL_PROJECT_NOT_FOUND"));
    }
    if is_whole_disk(&p) {
        return Err(RpcError::invalid("The whole disk cannot be a project. Choose a folder in it.").with_detail_code("COUNCIL_PROJECT_IS_ROOT"));
    }
    if is_too_broad(&p) {
        return Err(RpcError::invalid("This folder is too broad for a project. Choose a folder in it.").with_detail_code("COUNCIL_PROJECT_TOO_BROAD"));
    }
    Ok(p)
}

/// Folders of the system that hold everybody's files, every drive or every program. Only the folder itself is too broad:
/// a project below it is fine.
#[cfg(unix)]
const SYSTEM_FOLDERS: &[&str] = &[
    "/Applications", "/Library", "/Users", "/Volumes", "/bin", "/boot", "/cores", "/dev", "/etc", "/home", "/lib", "/lib64", "/media", "/mnt", "/opt", "/private", "/proc", "/run",
    "/sbin", "/sys", "/usr", "/var",
];
const WINDOWS_FOLDERS: &[&str] = &["Users", "Windows", "Program Files", "Program Files (x86)", "ProgramData"];

/// Whether `p` is one of those folders (also through a link or `..`, or where the system disk shows up a second time).
/// See [`is_whole_disk`] for the disk itself.
pub(super) fn is_too_broad(p: &Path) -> bool {
    let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    is_system_folder(&p) || is_windows_folder(&p)
}

/// The same folder as one of the list, not only one with its name.
#[cfg(unix)]
fn is_system_folder(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| std::fs::metadata(p).ok().filter(|m| m.is_dir()).map(|m| (m.dev(), m.ino()));
    let Some(here) = id(p) else { return false };
    SYSTEM_FOLDERS.iter().any(|d| p == Path::new(d) || id(Path::new(d)) == Some(here))
}

#[cfg(not(unix))]
fn is_system_folder(_: &Path) -> bool {
    false
}

/// `Users` and the like on a drive, or on a Windows system disk mounted in a folder (`/mnt/c` in WSL).
fn is_windows_folder(p: &Path) -> bool {
    let (Some(name), Some(on)) = (p.file_name().and_then(|n| n.to_str()), p.parent()) else { return false };
    WINDOWS_FOLDERS.iter().any(|d| name.eq_ignore_ascii_case(d)) && ((cfg!(windows) && on.parent().is_none()) || on.join("Windows").join("System32").is_dir())
}

/// Whether `p` holds a whole disk (also through a link or `..`): whoever may work there may write to everything. That is
/// the root of a drive or a share, but also the places where the system disk shows up a second time: the data volume of
/// macOS, a bind mount of `/` on Linux, a Windows system disk mounted in a folder (`/mnt/c` in WSL).
pub(super) fn is_whole_disk(p: &Path) -> bool {
    let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if p.parent().is_none() || p.join("Windows").join("System32").is_dir() {
        return true;
    }
    // `/System` and `/System/Volumes` hold the data volume
    if cfg!(target_os = "macos") && Path::new("/System/Volumes/Data").starts_with(&p) {
        return true;
    }
    shows_the_system_disk(&p)
}

/// Whether the folder of all users or of all programs is found in `p` too: the same folder, not a link to it.
#[cfg(unix)]
fn shows_the_system_disk(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    ["Users", "home", "usr"].iter().any(|d| {
        let real = std::fs::metadata(Path::new("/").join(d)).ok().filter(|m| m.is_dir());
        let here = std::fs::symlink_metadata(p.join(d)).ok().filter(|m| m.is_dir());
        real.zip(here).is_some_and(|(a, b)| (a.dev(), a.ino()) == (b.dev(), b.ino()))
    })
}

#[cfg(not(unix))]
fn shows_the_system_disk(_: &Path) -> bool {
    false
}

/// The `projectPath` of a saved choice: absent or null means the default for every project. Blank text is no project:
/// it must not change the default of all of them.
fn project_param(p: &Value) -> Result<Option<&str>, RpcError> {
    match p.get("projectPath") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim())),
        Some(_) => Err(RpcError::invalid("projectPath required").with_detail_code("COUNCIL_PROJECT_REQUIRED")),
    }
}

/// An optional id or name of a request: absent or null is `None`. Blank text and another type are refused with `code`:
/// they must not count as "not given" (a blank `runId` stopped every run of the project, a blank `sessionId` started a
/// new session without the earlier rounds).
fn text_param<'a>(p: &'a Value, k: &str, code: &str) -> Result<Option<&'a str>, RpcError> {
    if p.get(k).is_some_and(|v| !v.is_null() && !v.is_string()) {
        return Err(RpcError::invalid(format!("{k} must be text")).with_detail_code(code));
    }
    if p.get(k).is_some_and(Value::is_string) && p_str(p, k).is_none() {
        return Err(super::feat_channels::blank(k, code));
    }
    Ok(p_str(p, k))
}

/// The options of a start (`discuss`, `execute`) have the type they should. A wrong one used to count as "not given":
/// the run started, but not the one that was asked for.
fn check_start_options(p: &Value) -> Result<(), RpcError> {
    use super::feat_channels::wrong_type;
    let given = |k: &str| p.get(k).filter(|v| !v.is_null());
    if let Some(k) = ["takeover", "allowUnavailable"].into_iter().find(|k| given(k).is_some_and(|v| !v.is_boolean())) {
        return Err(wrong_type(k, "true or false"));
    }
    if let Some(k) = ["projectName", "prompt", "plan"].into_iter().find(|k| given(k).is_some_and(|v| !v.is_string())) {
        return Err(wrong_type(k, "text"));
    }
    if given("minStages").is_some_and(|v| !v.as_u64().is_some_and(|n| n >= 1)) {
        return Err(wrong_type("minStages", "a whole number from 1"));
    }
    Ok(())
}

fn project_name_of(path: &Path, given: Option<&str>) -> String {
    given.map(str::to_string).or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "project".into())
}

/// A member id is valid when it names a known CLI agent, a well-formed `model:` or a known `alias:`.
fn validate_member(env: &CouncilEnv, id: &str) -> Result<(), String> {
    // not repeated in the message: it may be huge or unreadable
    let unseen = id.split([':', '/']).any(|part| !part.is_empty() && super::feat_channels::nothing_to_see(part));
    if id.chars().count() > MAX_MEMBER_CHARS || id.chars().any(|c| c.is_whitespace() || pm_remote_proto::names::is_hidden_char(c)) || unseen {
        return Err("invalid member id".into());
    }
    match MemberRef::parse(id) {
        MemberRef::Cli(c) => agent_meta(&c).map(|_| ()).ok_or_else(|| format!("unknown agent: {id}")),
        MemberRef::Model(m) => match m.split_once('/') {
            Some((p, mo)) if !p.is_empty() && !mo.is_empty() => Ok(()),
            _ => Err(format!("invalid model member: {id} (expected model:<provider>/<model>)")),
        },
        MemberRef::Alias(h) => env.aliases.contains_key(&h).then_some(()).ok_or_else(|| format!("unknown alias: {id}")),
    }
}

/// Refuses a newly chosen `model:` member that Polymind does not know (the picker lists only known ones). One that was
/// already saved stays: the preflight reports it when it cannot run.
async fn check_new_members(ctx: &Arc<UiCtx>, cfg: &RoleConfig, base: &RoleConfig) -> Result<(), RpcError> {
    // a host with its own member runner does not use the router's models
    if ctx.deps.extras.council.as_ref().is_some_and(|e| e.runner.is_some()) {
        return Ok(());
    }
    for role in ROLE_ORDER {
        let Some(id) = cfg.member_for(role).filter(|id| base.member_for(role) != Some(*id)) else { continue };
        let MemberRef::Model(m) = MemberRef::parse(id) else { continue };
        let Some((provider, model)) = m.split_once('/') else { continue };
        let target = RouteTarget::Model { model: ModelRef::new(provider, model), fallbacks: vec![] };
        if super::polymind_accounts::check_target_known(ctx, &target, "model").await.is_err() {
            return Err(RpcError::invalid(format!("unknown model: {id}")).with_detail_code("COUNCIL_MEMBER_UNAVAILABLE"));
        }
    }
    Ok(())
}

/// Reads `roles` over `base`. Refusals carry a stable code: COUNCIL_NO_ACTIVE_STEP when every step was turned off,
/// COUNCIL_INVALID_ROLES for a malformed value.
fn roles_from_value(v: &Value, base: &RoleConfig) -> Result<RoleConfig, RpcError> {
    let mut cfg = base.clone();
    let obj = v.as_object().ok_or_else(|| RpcError::invalid("roles must be an object").with_detail_code("COUNCIL_INVALID_ROLES"))?;
    let malformed = |k: &str| obj.get(k).is_some_and(|v| !v.is_null() && if k == "activeSteps" { !v.is_array() } else { !v.is_string() });
    if ROLE_ORDER.iter().any(|r| malformed(r)) || malformed("activeSteps") {
        return Err(RpcError::invalid("a role must name a member, and activeSteps must be a list").with_detail_code("COUNCIL_INVALID_ROLES"));
    }
    for role in ROLE_ORDER {
        if let Some(id) = obj.get(role).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            cfg.set_member(role, id);
        }
    }
    if let Some(steps) = obj.get("activeSteps").and_then(Value::as_array) {
        if !steps.iter().all(Value::is_string) {
            return Err(RpcError::invalid("a role must name a member, and activeSteps must be a list").with_detail_code("COUNCIL_INVALID_ROLES"));
        }
        let wanted: Vec<&str> = steps.iter().filter_map(Value::as_str).collect();
        cfg.active_steps = ROLE_ORDER.iter().filter(|r| wanted.contains(r)).map(|s| s.to_string()).collect();
        if cfg.active_steps.is_empty() {
            return Err(RpcError::invalid("at least one step must stay active").with_detail_code("COUNCIL_NO_ACTIVE_STEP"));
        }
    }
    Ok(cfg)
}

/// Storage key of a project's roles: the canonical project path (`/var/..` and `/private/var/..`, symlinks and a
/// trailing slash are one project).
fn roles_key(path: &str) -> String {
    format!("{KV_ROLES}/{}", project_key(path))
}

/// The key older versions used (the raw path, lower-cased): still read, so saved roles are not lost.
fn legacy_roles_key(path: &str) -> String {
    format!("{KV_ROLES}/{}", path.trim().replace('\\', "/").trim_end_matches('/').to_lowercase())
}

async fn load_roles(ctx: &Arc<UiCtx>, project_path: Option<&str>) -> (RoleConfig, &'static str) {
    if let Some(p) = project_path {
        for key in [roles_key(p), legacy_roles_key(p)] {
            if let Some(v) = kv_get(ctx, &key).await {
                if let Ok(c) = serde_json::from_value::<RoleConfig>(v) {
                    return (c, "project");
                }
            }
        }
    }
    if let Some(v) = kv_get(ctx, KV_ROLES).await {
        if let Ok(c) = serde_json::from_value::<RoleConfig>(v) {
            return (c, "default");
        }
    }
    let env = env_snapshot(ctx).await;
    let av = availability(ctx, &env).await;
    (default_roles(&av), "builtin")
}

/// Who in the council names a model of the provider `id`, for the notice after it is deleted: the projects with such a
/// role (the default roles as an entry of their own), and the CLI agents whose pinned model is written `<id>/<model>`.
/// A role that is an agent (`alias:`) is not here: that agent is named itself.
pub(super) async fn users_of_provider(ctx: &UiCtx, id: &str) -> Result<(Vec<String>, Vec<String>), RpcError> {
    let store = &ctx.deps.store;
    let on_it = |member: &str| matches!(MemberRef::parse(member), MemberRef::Model(m) if m.split_once('/').is_some_and(|(p, _)| p == id));
    let named: Vec<(String, String)> = store.list_projects().await?.into_iter().map(|p| (project_key(&p.path.to_string_lossy()), p.name)).collect();
    let saved = store.kv_list(KV_ROLES).await?;
    let mut projects = Vec::new();
    for (key, roles) in &saved {
        let Ok(cfg) = serde_json::from_value::<RoleConfig>(roles.clone()) else { continue };
        if !ROLE_ORDER.iter().any(|r| cfg.member_for(r).is_some_and(on_it)) {
            continue;
        }
        if key == KV_ROLES {
            projects.push(if crate::translate::prefers_turkish(ctx) { "Varsayılan konsey rolleri" } else { "Default council roles" }.to_string());
        } else if let Some(path) = key.strip_prefix(KV_ROLES).and_then(|k| k.strip_prefix('/')) {
            let now = project_key(path);
            // roles an older version saved, replaced since under the project's real path
            if now != path && saved.iter().any(|(k, _)| k.strip_prefix(KV_ROLES).and_then(|k| k.strip_prefix('/')) == Some(now.as_str())) {
                continue;
            }
            // (the key is in lower case: only a project Polymind knows has its name as written)
            let name = named.iter().find(|(k, _)| *k == now).map(|(_, n)| n.as_str());
            projects.push(name.unwrap_or_else(|| now.rsplit('/').next().unwrap_or(&now)).to_string());
        }
    }
    projects.sort();
    projects.dedup();
    let pins = load_pins(ctx).await;
    let pinned = |m: &str| m.split_once('/').is_some_and(|(p, _)| p == id);
    let agents = agent_metas().iter().filter(|a| pins.get(a.id).is_some_and(|m| pinned(m))).map(|a| a.name.to_string()).collect();
    Ok((projects, agents))
}

// ------------------------------------------------------------ availability

#[allow(clippy::type_complexity)] // per-agent cache: (checked at, availability)
static CLI_CACHE: LazyLock<Mutex<HashMap<String, (Instant, Result<(), String>)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const CLI_CACHE_TTL: Duration = Duration::from_secs(20);

/// The next question about a CLI agent checks it again: another page just checked, or Council's own list is asked for.
pub(super) fn forget_cli_checks() {
    CLI_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The provider that runs the same program as this agent: by its command name, or by the path Council found it at.
fn bridge_of<'a>(env: &CouncilEnv, bridges: &'a [(String, String)], id: &str) -> Option<&'a str> {
    let found = discover_bin(id, &env.bin_overrides).filter(|l| l.found);
    bridges.iter().find(|(cmd, _)| cmd == id || found.as_ref().is_some_and(|l| l.path == Path::new(cmd))).map(|(_, prov)| prov.as_str())
}

/// Can this CLI agent run right now? `Err` is a short plain reason. What the check finds is told to the router under
/// `provider`, so the Dashboard and the chat picker follow it.
async fn cli_usable(ctx: &UiCtx, env: &CouncilEnv, id: &str, provider: Option<&str>) -> Result<(), String> {
    if !env.cli_enabled {
        return Err("Command-line agents are turned off here.".into());
    }
    let Some(loc) = discover_bin(id, &env.bin_overrides) else { return Err("Unknown agent.".into()) };
    if !loc.found {
        return Err("Not installed.".into());
    }
    let key = format!("{id}|{}", loc.path.display());
    if let Some((at, r)) = CLI_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if at.elapsed() < CLI_CACHE_TTL {
            return r.clone();
        }
    }
    let path_s = loc.path.display().to_string();
    let res = if matches!(id, "claude" | "codex") {
        let info = tokio::time::timeout(Duration::from_secs(12), pm_providers::detect_cli(id, &path_s)).await;
        if let (Ok(i), Some(prov)) = (&info, provider) {
            super::polymind_accounts::note_cli_check(ctx, prov, i);
        }
        match info {
            Ok(info) if !info.installed => Err("Installed, but it does not start. Reinstall it.".to_string()),
            Ok(info) if info.logged_in == Some(false) => Err("Not signed in.".to_string()),
            Ok(_) => Ok(()),
            Err(_) => Err("It did not answer when checked.".to_string()),
        }
    } else if probe_version(&loc.path).await.is_some() {
        Ok(())
    } else {
        Err("Installed, but it does not start. Reinstall it.".to_string())
    };
    CLI_CACHE.lock().unwrap_or_else(|e| e.into_inner()).insert(key, (Instant::now(), res.clone()));
    res
}

struct ModelAvail {
    /// Providers with at least one usable model (enabled, key / sign-in present).
    providers: std::collections::HashSet<String>,
    /// `(member id, free, local)` of every usable model.
    models: Vec<(String, bool, bool)>,
}

struct Availability {
    /// `false` when the host supplies its own member runner: models are then not checked against the router.
    check_models: bool,
    models: ModelAvail,
    cli: Vec<(String, Result<(), String>)>,
}

async fn availability(ctx: &Arc<UiCtx>, env: &CouncilEnv) -> Availability {
    let check_models = ctx.deps.extras.council.as_ref().is_none_or(|e| e.runner.is_none());
    // The router's own check of the same CLI (Accounts, the chat picker) knows an expired login or an account that may
    // not use it: Council says the same, so the pages cannot disagree (S1-24).
    let bridges: Vec<(String, String)> = ctx
        .deps
        .router
        .list_providers()
        .await
        .into_iter()
        .filter(|st| st.config.auth == AuthMethod::CliLogin)
        .map(|st| (st.config.cli_command.clone().unwrap_or_else(|| st.config.id.clone()), st.config.id))
        .collect();
    // before the models are listed: the check also decides whether the CLI's models are offered
    let cli = futures::future::join_all(agent_metas().iter().map(|m| {
        let provider = bridge_of(env, &bridges, m.id);
        async move {
            let own = cli_usable(ctx, env, m.id, provider).await;
            (m.id.to_string(), with_router_problem(own, provider.and_then(|p| ctx.deps.router.cli_problem(p))))
        }
    }))
    .await;
    let (choices, _) = super::agents::model_choices(ctx).await;
    let mut models = ModelAvail { providers: Default::default(), models: vec![] };
    for m in &choices {
        let (Some(prov), Some(id)) = (m["provider"].as_str(), m["id"].as_str()) else { continue };
        if prov == "polymind" || prov == "preset" || m["available"] != true {
            continue;
        }
        models.providers.insert(prov.to_string());
        let free = m["tags"].as_array().is_some_and(|t| t.iter().any(|x| x == "free"));
        models.models.push((format!("model:{prov}/{id}"), free, m["local"] == true));
    }
    Availability { check_models, models, cli }
}

/// A CLI agent's own check, overruled by the router's known problem with the same CLI: `sign_in_again` (its login
/// expired) or `not_eligible` (the account may not use it). A CLI that does not start keeps its own reason.
fn with_router_problem(own: Result<(), String>, problem: Option<&str>) -> Result<(), String> {
    match (own, problem) {
        (Ok(()), Some("sign_in_again")) => Err("Sign in again.".into()),
        (Ok(()), Some(_)) => Err("Not available for this account.".into()),
        // "not signed in" is all the own check can tell; the router knows why
        (Err(e), Some(p)) if e == "Not signed in." => with_router_problem(Ok(()), Some(p)),
        (r, _) => r,
    }
}

impl Availability {
    /// `Ok` or the short reason a member cannot run.
    fn check(&self, env: &CouncilEnv, id: &str) -> Result<(), String> {
        let provider_ok = |prov: &str| {
            if !self.check_models || self.models.providers.contains(prov) {
                Ok(())
            } else {
                Err("Not set up. Add its key or sign in under Settings.".to_string())
            }
        };
        match MemberRef::parse(id) {
            MemberRef::Cli(c) => self.cli.iter().find(|(i, _)| *i == c).map(|(_, r)| r.clone()).unwrap_or_else(|| Err("Unknown agent.".into())),
            MemberRef::Model(m) => match m.split_once('/') {
                Some((prov, _)) => provider_ok(prov),
                None => Err("Not a valid model.".into()),
            },
            MemberRef::Alias(h) => match env.aliases.get(&h) {
                Some(RouteTarget::Model { model, .. }) => provider_ok(&model.provider),
                Some(_) => Ok(()),
                None => Err("Unknown alias.".into()),
            },
        }
    }
}

/// Defaults that only name members that can run: installed + signed-in CLI agents first, else free API models.
fn default_roles(av: &Availability) -> RoleConfig {
    let usable_cli: Vec<String> = av.cli.iter().filter(|(_, r)| r.is_ok()).map(|(i, _)| i.clone()).collect();
    let mut models: Vec<&(String, bool, bool)> = av.models.models.iter().collect();
    models.sort_by_key(|(_, free, local)| (!*free, !*local));
    let ids: Vec<String> = models.into_iter().take(20).map(|(id, _, _)| id.clone()).collect();
    RoleConfig::defaults_for(&usable_cli, &ids)
}

/// Refusals of the council methods: English message -> Turkish (`{}` is the one variable part). The page has its own
/// sentence for most codes; every other reader gets the text from here.
const TR_MESSAGES: &[(&str, &str)] = &[
    ("{} must be text", "{} metin olmalı"),
    ("{} must not be empty", "{} boş olmamalı"),
    ("{} must be true or false", "{} true ya da false olmalı"),
    ("{} must be a whole number from 1", "{} 1 ya da daha büyük bir tam sayı olmalı"),
    ("{} must be a list of rounds", "{} bir tur listesi olmalı"),
    ("runId already used", "Bu çalıştırma kimliği zaten kullanıldı."),
    ("invalid runId", "Çalıştırma kimliği geçerli değil."),
    ("runId required", "Çalıştırma kimliği gerekli."),
    ("unknown run", "Bu çalıştırma bulunamadı."),
    ("runId or projectPath required", "Çalıştırma kimliği ya da proje klasörü gerekli."),
    ("projectPath required", "Proje klasörü gerekli."),
    ("project folder not found: {}", "Proje klasörü bulunamadı: {}"),
    ("sourceDir must be a folder", "sourceDir bir klasör olmalı."),
    ("folder not found: {}", "Klasör bulunamadı: {}"),
    ("The whole disk cannot be a project. Choose a folder in it.", "Diskin tamamı proje olamaz. İçinden bir klasör seçin."),
    ("This folder is too broad for a project. Choose a folder in it.", "Bu klasör bir proje için fazla geniş. İçinden bir klasör seçin."),
    ("The whole disk cannot be scanned for projects. Choose a folder in it.", "Diskin tamamı projeler için taranamaz. İçinden bir klasör seçin."),
    ("invalid member id", "Üye kimliği geçerli değil."),
    ("unknown agent: {}", "Bilinmeyen ajan: {}"),
    ("unknown alias: {}", "Bilinmeyen takma ad: {}"),
    ("unknown model: {}", "Bilinmeyen model: {}"),
    ("invalid model member: {} (expected model:<provider>/<model>)", "Geçersiz model üyesi: {} (model:<sağlayıcı>/<model> biçiminde olmalı)"),
    ("roles required", "Roller gerekli."),
    ("roles must be an object", "Roller geçerli değil."),
    ("a role must name a member, and activeSteps must be a list", "Roller geçerli değil."),
    ("at least one step must stay active", "En az bir adım açık kalmalı."),
    ("Some roles cannot run: {}. Pick another member for them and try again.", "Bazı roller çalışamıyor: {}. Bu roller için başka bir üye seçip yeniden deneyin."),
    ("agentId required", "Ajan kimliği gerekli."),
    ("invalid model slug", "Model adı geçerli değil."),
    ("A council run is already active for this project. Stop it, or start again with takeover to replace it.", "Bu projede zaten süren bir konsey çalışması var. Onu durdurun ya da yerine geçerek yeniden başlatın."),
    ("prompt required", "Görev metni gerekli."),
    ("prompt too long", "Görev metni çok uzun."),
    ("too many earlier rounds", "Önceki turlar çok fazla. Yeni bir konsey oturumu başlatın."),
    ("unknown council session", "Bu konsey oturumu artık yok."),
    ("session belongs to another project", "Bu oturum başka bir projeye ait."),
    ("The last discussion did not get enough answers to build a plan from. Run it again first.", "Son tartışmada plan çıkarmaya yetecek kadar yanıt alınamadı. Önce yeniden çalıştırın."),
    ("no plan: run a discussion first", "Plan yok: önce bir tartışma çalıştırın."),
    ("sessionId required", "Oturum kimliği gerekli."),
    ("fileName required", "Dosya adı gerekli."),
    ("invalid fileName", "Dosya adı geçerli değil."),
    ("history entry not found", "Bu kayıt bulunamadı."),
    ("This report has no rounds to continue.", "Bu raporda sürdürülecek tur yok."),
];

/// The adapter's own run messages (the page shows them as is) in the language of the page.
fn adapter_text(msg: &str, lang: Lang) -> String {
    if lang != Lang::Tr {
        return msg.to_string();
    }
    if let Some(rest) = msg.strip_prefix("Not enough members answered (") {
        // "Not enough members answered ({succeeded} of {required} needed), so ..."
        if let Some((a, b)) = rest.split_once(" of ").and_then(|(a, r)| Some((a, r.split_once(" needed)")?.0))) {
            return format!("Yeterli üye yanıt vermedi (gereken {b}, yanıt veren {a}); bu yüzden uygulanacak bir plan yok. Başarısız olan üyeleri düzeltip yeniden çalıştırın.");
        }
    }
    match msg {
        "internal error" => "İç hata.",
        "ended without result" => "Sonuç olmadan sona erdi.",
        "Stopped." => "Durduruldu.",
        "Stopped: a newer run took over this project." => "Durduruldu: bu projeyi daha yeni bir çalışma devraldı.",
        "The council result is ready." => "Konsey sonucu hazır.",
        other => other,
    }
    .to_string()
}

/// A short "cannot run" reason in the language of the page (the UI shows it as is).
fn reason_text(reason: &str, lang: Lang) -> String {
    if lang != Lang::Tr {
        return reason.to_string();
    }
    match reason {
        "Command-line agents are turned off here." => "Komut satırı ajanları burada kapalı.",
        "Unknown agent." => "Bilinmeyen ajan.",
        "Not installed." => "Yüklü değil.",
        "Installed, but it does not start. Reinstall it." => "Yüklü ama başlamıyor. Yeniden yükleyin.",
        "Not signed in." => "Oturum açılmamış.",
        "Sign in again." => "Yeniden oturum açın.",
        "Not available for this account." => "Bu hesapla kullanılamıyor.",
        "It did not answer when checked." => "Denetlenirken yanıt vermedi.",
        "Not set up. Add its key or sign in under Settings." => "Kurulmamış. Ayarlar'dan anahtarını ekleyin ya da oturum açın.",
        "Not a valid model." => "Geçerli bir model değil.",
        "Unknown alias." => "Bilinmeyen takma ad.",
        other => other,
    }
    .to_string()
}

/// The active `roles` of `cfg` whose member cannot run, as `{ role, roleTitle, member, memberName, reason }`.
fn unusable_roles(av: &Availability, env: &CouncilEnv, cfg: &RoleConfig, roles: &[&str], lang: Lang) -> Vec<Value> {
    let table = roles_table(cfg, lang);
    roles
        .iter()
        .filter(|r| cfg.is_active(r))
        .filter_map(|role| {
            let id = cfg.member_for(role)?;
            let reason = reason_text(&av.check(env, id).err()?, lang);
            let row = table.iter().find(|t| t.role == *role);
            Some(json!({
                "role": role,
                "roleTitle": role_info(role, lang).title,
                "member": id,
                "memberName": row.map(|r| r.member_name.clone()).unwrap_or_else(|| id.to_string()),
                "reason": reason,
            }))
        })
        .collect()
}

fn roles_unavailable_error(problems: &[Value], suggested: &RoleConfig) -> RpcError {
    let list = problems
        .iter()
        .map(|p| format!("{} ({}): {}", p["roleTitle"].as_str().unwrap_or(""), p["memberName"].as_str().unwrap_or(""), p["reason"].as_str().unwrap_or("").trim_end_matches('.')))
        .collect::<Vec<_>>()
        .join("; ");
    RpcError::invalid(format!("Some roles cannot run: {list}. Pick another member for them and try again."))
        .with_details(json!({ "code": "COUNCIL_ROLES_UNAVAILABLE", "reason": "COUNCIL_ROLES_UNAVAILABLE", "roles": problems, "suggestedRoles": suggested }))
}

fn roles_payload(cfg: &RoleConfig, lang: Lang, scope: &str) -> Value {
    let table = roles_table(cfg, lang);
    let infos: Vec<Value> = ROLE_ORDER.iter().map(|r| serde_json::to_value(role_info(r, lang)).unwrap_or(Value::Null)).collect();
    json!({ "roles": cfg, "table": table, "info": infos, "scope": scope, "order": ROLE_ORDER })
}

// --------------------------------------------------------- model members

/// `ModelMemberRunner` over the Engine's headless run: one throw-away session per call in the project folder.
///
/// Write access is approved before the call: the pipeline asks the gate (`agent_write`) before a member edits
/// the project. The headless run itself only does what the user's auto-approve settings allow and never
/// runs `Dangerous` tools.
struct EngineRunner {
    ctx: Arc<UiCtx>,
}

#[async_trait]
impl ModelMemberRunner for EngineRunner {
    async fn run(&self, target: &RouteTarget, prompt: &str, project_dir: &Path, write_mode: bool, cancel: CancellationToken) -> Result<String, String> {
        let guard = if write_mode {
            "You may edit files and run commands inside the project folder to carry out the task. Anything the host does not approve will be refused."
        } else {
            "Read-only task: inspect the project but do NOT modify any file or run state-changing commands."
        };
        let full = format!("{guard}\n\n{prompt}");
        let engine = self.ctx.deps.engine.clone();
        // Internal throw-away session: a sub-agent kind with a neutral title, so no chat list shows it or its prompt.
        let session = engine
            .create_session(pm_engine::CreateSessionArgs {
                title: Some(pm_council::INTERNAL_SESSION_TITLE.to_string()),
                kind: Some(SessionKind::SubAgent),
                target: Some(target.clone()),
                cwd: Some(project_dir.display().to_string()),
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;
        let sid = session.id.clone();
        let store = self.ctx.deps.store.clone();
        // Explicit profile: discussion is read-only in the project folder; Execute Plan (already confirmed through
        // the `agent_write` gate action) may edit the project and run safe commands. Never network, never Dangerous.
        let policy = if write_mode {
            pm_types::AutoApprove { read_project: true, read_all: false, edit_project: true, edit_all: false, execute_safe: true, execute_all: false, browser: false, network: false, mcp: false, yolo: false, ..Default::default() }
        } else {
            pm_types::AutoApprove { read_project: true, read_all: false, edit_project: false, edit_all: false, execute_safe: false, execute_all: false, browser: false, network: false, mcp: false, yolo: false, ..Default::default() }
        };
        let fut = engine.run_headless_with(&full, Some(target.clone()), None, Some(project_dir.to_path_buf()), Some(sid.clone()), Some(policy));
        let res = tokio::select! {
            _ = cancel.cancelled() => { engine.cancel_session(&sid); Err("cancelled".to_string()) }
            r = fut => r.map(|(_, text)| text).map_err(|e| e.to_string()),
        };
        // The member output lives in the council report; do not clutter the session list.
        let _ = store.delete_session(&sid).await;
        res
    }
}

// ------------------------------------------------------------------- gate

/// `ExecutionGate` over the regular approval flow: emits a permission request (`exec.approval.requested`, the
/// existing approval card with the action, command and folder) and waits for `approval.resolve`.
/// Denied on timeout, on abort and when the answer is "deny".
pub struct UiGate {
    ctx: Arc<UiCtx>,
    run_id: String,
    cancel: CancellationToken,
    timeout: Duration,
    /// Set when a card was denied because no UI was connected: every later card is denied at once (no pile of cards).
    auto_deny: AtomicBool,
    /// The last refusal came from nobody (time ran out, or no window was open).
    unanswered: AtomicBool,
}

impl UiGate {
    pub fn new(ctx: Arc<UiCtx>, run_id: &str, cancel: CancellationToken) -> Arc<Self> {
        Arc::new(Self { ctx, run_id: run_id.to_string(), cancel, timeout: approval_timeout(), auto_deny: AtomicBool::new(false), unanswered: AtomicBool::new(false) })
    }

    fn open_cards(&self, delta: i32) {
        if let Some(r) = st().runs.get_mut(&self.run_id) {
            r.open_approvals = (r.open_approvals as i32 + delta).max(0) as u32;
        }
    }

    async fn ask(&self, action: &str, detail: &str, detail_tr: Option<&str>) -> bool {
        if self.auto_deny.load(Ordering::SeqCst) || self.cancel.is_cancelled() {
            return false;
        }
        self.unanswered.store(false, Ordering::SeqCst);
        let id = new_id();
        let risk = if action == "deploy" { RiskLevel::Dangerous } else { RiskLevel::Execute };
        let req = PermissionRequest {
            id: id.clone(),
            session_id: format!("council:{}", self.run_id),
            run_id: self.run_id.clone(),
            tool: action.to_string(),
            // read by the approval card: once only, no chat, when it really expires, and its text in Turkish
            input: json!({ "action": action, "detail": detail, "council": true, "timeoutMs": self.timeout.as_millis() as u64, "detailTr": detail_tr }),
            risk,
            summary: format!("[{action}] {detail}"),
            diff: None,
        };
        let gate = self.ctx.deps.gate.clone();
        self.ctx.deps.hub.emit(AgentEvent::PermissionRequested { request: req.clone() });
        self.open_cards(1);
        let mut fut = Box::pin({
            let gate = gate.clone();
            async move { gate.request(req).await }
        });
        let decision = tokio::select! {
            d = &mut fut => d,
            _ = self.cancel.cancelled() => {
                gate.respond(&id, PermissionDecision::Deny { reason: Some("run cancelled".into()) });
                fut.await
            }
            _ = tokio::time::sleep(self.timeout) => {
                // false when an answer came in at the same moment: that answer counts
                let timed_out = gate.respond(&id, PermissionDecision::Deny { reason: Some("approval timed out".into()) });
                self.unanswered.store(timed_out, Ordering::SeqCst);
                fut.await
            }
            // the page that would answer is gone (closed / reloaded and not back): deny instead of holding the project
            _ = clients_gone_for(&self.ctx, orphan_grace()) => {
                self.auto_deny.store(true, Ordering::SeqCst);
                let nobody = gate.respond(&id, PermissionDecision::Deny { reason: Some("no client connected".into()) });
                self.unanswered.store(nobody, Ordering::SeqCst);
                fut.await
            }
        };
        self.open_cards(-1);
        let allowed = !matches!(decision, PermissionDecision::Deny { .. });
        self.ctx.deps.hub.emit(AgentEvent::PermissionResolved { request_id: id, allowed });
        allowed
    }
}

#[async_trait]
impl ExecutionGate for UiGate {
    async fn confirm(&self, action: &str, detail: &str) -> bool {
        self.ask(action, detail, None).await
    }

    async fn confirm_write(&self, detail: &str, detail_tr: &str) -> bool {
        self.ask("agent_write", detail, Some(detail_tr)).await
    }

    fn unanswered(&self) -> bool {
        self.unanswered.load(Ordering::SeqCst)
    }
}

// --------------------------------------------------------------- dispatch

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    let r = match method {
        "polymind.council.agents" => agents(ctx, p).await,
        "polymind.council.agents.pin" => agents_pin(ctx, p).await,
        "polymind.council.members" => members(ctx).await,
        "polymind.council.roles.get" => roles_get(ctx, p).await,
        "polymind.council.roles.set" => roles_set(ctx, p).await,
        "polymind.council.projects.scan" => projects_scan(ctx, p).await,
        "polymind.council.discuss" => discuss(ctx, p).await,
        "polymind.council.execute" => execute(ctx, p).await,
        "polymind.council.abort" => abort(ctx, p).await,
        "polymind.council.runs" => runs(p),
        "polymind.council.run.get" => run_get(ctx, p),
        "polymind.council.session.get" => session_get(ctx, p),
        "polymind.council.history.list" => history_list(ctx, p).await,
        "polymind.council.history.get" => history_get(ctx, p).await,
        "polymind.council.history.resume" => history_resume(ctx, p).await,
        _ => return None,
    };
    // refusals follow the window that asked
    Some(r.map_err(|mut e| {
        if crate::translate::prefers_turkish(ctx) {
            if let Some(tr) = super::feat_automation::tr_lookup(TR_MESSAGES, &e.message) {
                e.message = tr;
            }
        }
        e
    }))
}

async fn env_snapshot(ctx: &Arc<UiCtx>) -> Arc<CouncilEnv> {
    build_env(ctx).await
}

async fn agents(ctx: &Arc<UiCtx>, _p: &Value) -> RpcResult {
    // the page asks for this list when it opens and on "refresh": look again instead of repeating an old answer
    forget_cli_checks();
    let env = env_snapshot(ctx).await;
    let list = if env.cli_enabled { detect_agents(&env.bin_overrides).await } else { vec![] };
    let av = availability(ctx, &env).await;
    let pins = load_pins(ctx).await;
    let mut out: Vec<Value> = list
        .into_iter()
        .map(|a| {
            let pin = pins.get(&a.id).cloned().or_else(|| env.agent_models.get(&a.id).cloned());
            let mut v = serde_json::to_value(&a).unwrap_or(Value::Null);
            v["modelPin"] = pin.map(Value::String).unwrap_or(Value::Null);
            v
        })
        .collect();
    if !env.cli_enabled {
        // command-line agents are switched off (demo / test mode): still list them, as not installed
        out = agent_metas()
            .iter()
            .map(|m| {
                json!({
                    "id": m.id, "name": m.name, "provider": m.provider, "icon": m.icon, "color": m.color, "roleEn": m.role_en, "roleTr": m.role_tr,
                    "defaultActive": m.default_active, "installed": false, "binPath": "", "version": null, "broken": false, "modelPin": null,
                })
            })
            .collect();
    }
    for v in out.iter_mut() {
        let id = v["id"].as_str().unwrap_or("").to_string();
        let r = av.cli.iter().find(|(i, _)| *i == id).map(|(_, r)| r.clone()).unwrap_or_else(|| Err("Unknown agent.".into()));
        v["usable"] = json!(r.is_ok());
        v["reason"] = r.err().map(Value::String).unwrap_or(Value::Null);
    }
    // defaults only name members that can run (installed + signed-in CLIs first, else free API models)
    Ok(json!({ "agents": out, "defaultRoles": default_roles(&av) }))
}

async fn agents_pin(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "agentId").ok_or_else(|| RpcError::invalid("agentId required").with_detail_code("COUNCIL_AGENT_REQUIRED"))?;
    agent_meta(id).ok_or_else(|| RpcError::invalid(format!("unknown agent: {id}")).with_detail_code("COUNCIL_UNKNOWN_AGENT"))?;
    // absent, null or empty clears the pin; another type is a mistake, not a wish to clear it
    let model = match p.get("model") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => s.trim(),
        Some(_) => return Err(RpcError::invalid("invalid model slug").with_detail_code("COUNCIL_INVALID_MODEL")),
    };
    if model.chars().count() > MAX_PIN_CHARS || model.chars().any(|c| c.is_whitespace() || pm_remote_proto::names::is_hidden_char(c)) || (!model.is_empty() && super::feat_channels::nothing_to_see(model)) {
        return Err(RpcError::invalid("invalid model slug").with_detail_code("COUNCIL_INVALID_MODEL"));
    }
    let _writing = PREFS_WRITES.lock().await;
    let mut pins = load_pins(ctx).await;
    if model.is_empty() {
        pins.remove(id);
    } else {
        pins.insert(id.to_string(), model.to_string());
    }
    ctx.deps.store.kv_set(KV_PINS, &json!(pins)).await?;
    prefs_changed(ctx, "agentsChanged", json!({ "agentId": id }));
    Ok(json!({ "agentId": id, "modelPin": if model.is_empty() { Value::Null } else { json!(model) } }))
}

async fn members(ctx: &Arc<UiCtx>) -> RpcResult {
    let env = env_snapshot(ctx).await;
    let pins = load_pins(ctx).await;
    let av = availability(ctx, &env).await;
    let cli: Vec<Value> = agent_metas()
        .iter()
        .map(|m| {
            let loc = discover_bin(m.id, &env.bin_overrides);
            let r = av.cli.iter().find(|(i, _)| i == m.id).map(|(_, r)| r.clone()).unwrap_or_else(|| Err("Unknown agent.".into()));
            json!({
                "id": m.id, "name": m.name, "provider": m.provider, "icon": m.icon, "color": m.color, "roleEn": m.role_en, "roleTr": m.role_tr,
                "installed": env.cli_enabled && loc.as_ref().is_some_and(|l| l.found), "modelPin": pins.get(m.id),
                "usable": r.is_ok(), "reason": r.err(),
            })
        })
        .collect();
    let (choices, _) = super::agents::model_choices(ctx).await;
    let models: Vec<Value> = choices
        .into_iter()
        .filter(|m| m["provider"] != "polymind" && m["provider"] != "preset" && m["id"].is_string() && m["provider"].is_string())
        .map(|m| {
            let (prov, id) = (m["provider"].as_str().unwrap_or(""), m["id"].as_str().unwrap_or(""));
            json!({
                "id": format!("model:{prov}/{id}"), "name": m["name"], "provider": prov, "providerName": m["providerName"],
                "available": m["available"], "local": m["local"], "free": m["tags"].as_array().is_some_and(|t| t.iter().any(|x| x == "free")),
            })
        })
        .collect();
    let mut aliases: Vec<Value> = env.aliases.keys().map(|h| json!({ "id": format!("alias:{h}"), "name": format!("@{h}") })).collect();
    aliases.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    Ok(json!({ "cli": cli, "models": models, "aliases": aliases }))
}

async fn roles_get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (cfg, scope) = load_roles(ctx, project_param(p)?).await;
    let env = env_snapshot(ctx).await;
    let av = availability(ctx, &env).await;
    let mut out = roles_payload(&cfg, lang_of(p), scope);
    // members of the saved / default roles that cannot run right now (the UI marks them instead of silently starting)
    out["unavailable"] = json!(unusable_roles(&av, &env, &cfg, &ROLE_ORDER, lang_of(p)));
    Ok(out)
}

async fn roles_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let roles = p.get("roles").ok_or_else(|| RpcError::invalid("roles required").with_detail_code("COUNCIL_ROLES_REQUIRED"))?;
    let path = project_param(p)?;
    if let Some(pp) = path {
        check_project_dir(pp)?;
    }
    let _writing = PREFS_WRITES.lock().await;
    let (base, _) = load_roles(ctx, path).await;
    let cfg = roles_from_value(roles, &base)?;
    let env = env_snapshot(ctx).await;
    for role in ROLE_ORDER {
        if let Some(id) = cfg.member_for(role) {
            validate_member(&env, id).map_err(|e| RpcError::invalid(e).with_detail_code("COUNCIL_MEMBER_UNAVAILABLE"))?;
        }
    }
    check_new_members(ctx, &cfg, &base).await?;
    let key = match path {
        Some(pp) => roles_key(pp),
        None => KV_ROLES.to_string(),
    };
    ctx.deps.store.kv_set(&key, &serde_json::to_value(&cfg).unwrap_or(Value::Null)).await?;
    prefs_changed(ctx, "rolesChanged", json!({ "projectPath": path }));
    Ok(roles_payload(&cfg, lang_of(p), if path.is_some() { "project" } else { "default" }))
}

async fn projects_scan(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // blank or another type is no folder: it scanned the default one as if nothing had been given
    if p.get("sourceDir").is_some_and(|v| !v.is_null()) && p_str(p, "sourceDir").is_none() {
        return Err(RpcError::invalid("sourceDir must be a folder").with_detail_code("COUNCIL_FOLDER_NOT_FOUND"));
    }
    let dir = match p_str(p, "sourceDir") {
        Some(d) => PathBuf::from(d),
        // (a relative one was stored by an earlier version)
        None => match kv_get(ctx, KV_SOURCE_DIR).await.and_then(|v| v.as_str().map(PathBuf::from)).filter(|d| d.is_absolute()) {
            Some(d) => d,
            None => pm_council::default_source_dir(),
        },
    };
    // a relative path would be read against the server's own working folder
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(RpcError::invalid(format!("folder not found: {}", short_path(&dir.to_string_lossy()))).with_detail_code("COUNCIL_FOLDER_NOT_FOUND"));
    }
    if is_whole_disk(&dir) {
        return Err(RpcError::invalid("The whole disk cannot be scanned for projects. Choose a folder in it.").with_detail_code("COUNCIL_FOLDER_IS_ROOT"));
    }
    let mut projects = scan_projects(&dir).await;
    // Polymind's own data folders (meetings, media, checkpoints, ...) are never projects, even when the scan is
    // pointed at the data directory.
    if let Some(data) = ctx.cfg.data_dir.clone() {
        let paths: Vec<PathBuf> = projects.iter().map(|pr| pr.path.clone()).collect();
        let keep: Vec<bool> = tokio::task::spawn_blocking(move || {
            let data = std::fs::canonicalize(&data).unwrap_or(data);
            paths.iter().map(|p| !std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()).starts_with(&data)).collect()
        })
        .await
        .unwrap_or_default();
        let mut it = keep.into_iter();
        projects.retain(|_| it.next().unwrap_or(true));
        for (i, pr) in projects.iter_mut().enumerate() {
            pr.index = i + 1;
        }
    }
    let _ = ctx.deps.store.kv_set(KV_SOURCE_DIR, &json!(dir.display().to_string())).await;
    // The same folder reached through an alias (`/var` vs `/private/var`) or a symlink is one project: registered
    // projects that the scan already lists (or that repeat) are left out.
    let mut seen: std::collections::HashSet<String> = projects.iter().map(|pr| project_key(&pr.path.to_string_lossy())).collect();
    let registered: Vec<Value> = ctx
        .deps
        .store
        .list_projects()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|pr| seen.insert(project_key(&pr.path.to_string_lossy())))
        .map(|pr| json!({ "name": pr.name, "path": pr.path.display().to_string(), "canonicalPath": canonical_project_path(&pr.path.to_string_lossy()) }))
        .collect();
    let _ = find_project; // selection by number/name is a UI concern; the full list is returned
    Ok(json!({ "sourceDir": dir.display().to_string(), "projects": projects, "registered": registered }))
}

struct Blocker {
    run_id: String,
    mode: &'static str,
    started_at: i64,
    waiting: bool,
    orphaned: bool,
    token: CancellationToken,
}

fn blockers(project_path: &str) -> Vec<Blocker> {
    let key = project_key(project_path);
    st()
        .runs
        .values()
        .filter(|r| r.finished_at.is_none() && project_key(&r.project_path) == key)
        .map(|r| Blocker { run_id: r.run_id.clone(), mode: r.mode, started_at: r.started_at, waiting: r.open_approvals > 0, orphaned: r.orphaned, token: r.cancel.clone() })
        .collect()
}

fn busy_error(b: &Blocker) -> RpcError {
    RpcError::invalid("A council run is already active for this project. Stop it, or start again with takeover to replace it.").with_details(json!({
        "code": "COUNCIL_BUSY", "reason": "COUNCIL_BUSY",
        "runId": b.run_id, "mode": b.mode, "startedAt": b.started_at, "waitingApproval": b.waiting, "orphaned": b.orphaned,
    }))
}

/// Fast, non-destructive check. A run whose UI is gone (`orphaned`) or an explicit `takeover` may be replaced.
fn check_busy(project_path: &str, takeover: bool) -> Result<(), RpcError> {
    let bl = blockers(project_path);
    match bl.first() {
        Some(b) if !(takeover || bl.iter().all(|x| x.orphaned)) => Err(busy_error(b)),
        _ => Ok(()),
    }
}

fn cancel_run_rec(ctx: &Arc<UiCtx>, run_id: &str, token: &CancellationToken) {
    if let Some(r) = st().runs.get_mut(run_id) {
        r.cancelled = true;
    }
    token.cancel();
    ctx.deps.gate.cancel_run(run_id);
    // A task that does not wind down must not keep the project locked.
    let (ctx, id) = (ctx.clone(), run_id.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(8)).await;
        force_finish(&ctx, &id, "Stopped.");
    });
}

/// Take the project for a new run: stops the runs that still hold it (only allowed for `takeover` or when their UI
/// is gone) and waits for them to end.
async fn claim_project(ctx: &Arc<UiCtx>, project_path: &str, takeover: bool) -> Result<(), RpcError> {
    let bl = blockers(project_path);
    let Some(first) = bl.first() else { return Ok(()) };
    if !(takeover || bl.iter().all(|x| x.orphaned)) {
        return Err(busy_error(first));
    }
    for b in &bl {
        cancel_run_rec(ctx, &b.run_id, &b.token);
    }
    for _ in 0..100 {
        if blockers(project_path).is_empty() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for b in blockers(project_path) {
        force_finish(ctx, &b.run_id, "Stopped: a newer run took over this project.");
    }
    match blockers(project_path).first() {
        Some(b) => Err(busy_error(b)),
        None => Ok(()),
    }
}

fn pick_run_id(p: &Value) -> Result<String, RpcError> {
    // a run id that is blank or not text is refused too: with a new id the page could not follow its own run
    if p.get("runId").is_some_and(|v| !v.is_null()) && p_str(p, "runId").is_none() {
        return Err(RpcError::invalid("invalid runId").with_detail_code("COUNCIL_INVALID_RUN_ID"));
    }
    match p_str(p, "runId") {
        Some(id) if valid_id(id) => {
            if st().runs.contains_key(id) {
                return Err(RpcError::invalid("runId already used").with_detail_code("COUNCIL_RUN_ID_USED"));
            }
            Ok(id.to_string())
        }
        Some(_) => Err(RpcError::invalid("invalid runId").with_detail_code("COUNCIL_INVALID_RUN_ID")),
        None => Ok(new_id()),
    }
}

/// The earlier rounds a client hands over with a new discussion (a saved report it continues), bounded: they are sent to
/// every member and saved again.
fn seed_rounds(p: &Value) -> Result<Vec<CouncilTurn>, RpcError> {
    let Some(v) = p.get("turns").filter(|v| !v.is_null()) else { return Ok(vec![]) };
    if v.as_array().is_some_and(|a| a.len() > MAX_SEED_ROUNDS) || v.to_string().len() > MAX_SEED_BYTES {
        return Err(RpcError::invalid("too many earlier rounds").with_detail_code("COUNCIL_TOO_MANY_ROUNDS"));
    }
    // rounds that cannot be read must not be left out without a word: the members would not know them
    serde_json::from_value(v.clone()).map_err(|_| super::feat_channels::wrong_type("turns", "a list of rounds"))
}

/// `minStages` (optional): members that must answer for a discussion to count as ready.
fn env_with_min(env: Arc<CouncilEnv>, p: &Value) -> Arc<CouncilEnv> {
    match p_u64(p, "minStages") {
        Some(n) if n >= 1 && (n as usize) != env.min_stages => {
            let mut e = (*env).clone();
            e.min_stages = (n as usize).min(5);
            Arc::new(e)
        }
        _ => env,
    }
}

async fn discuss(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    check_start_options(p)?;
    // a saved report can seed the new session with its earlier rounds
    let seed = seed_rounds(p)?;
    let path_s = p_str(p, "projectPath").ok_or_else(|| RpcError::invalid("projectPath required").with_detail_code("COUNCIL_PROJECT_REQUIRED"))?;
    let path = check_project_dir(path_s)?;
    let prompt = p_str(p, "prompt").ok_or_else(|| RpcError::invalid("prompt required").with_detail_code("COUNCIL_PROMPT_REQUIRED"))?.to_string();
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(RpcError::invalid("prompt too long").with_detail_code("COUNCIL_PROMPT_TOO_LONG"));
    }
    let lang = lang_of(p);
    let name = project_name_of(&path, p_str(p, "projectName"));
    let run_id = pick_run_id(p)?;
    let takeover = p_bool(p, "takeover").unwrap_or(false);
    check_busy(path_s, takeover)?;

    let (mut cfg, _) = load_roles(ctx, Some(path_s)).await;
    if let Some(r) = p.get("roles") {
        cfg = roles_from_value(r, &cfg)?;
    }
    let env = env_with_min(build_env(ctx).await, p);
    for role in ROLE_ORDER {
        if let Some(id) = cfg.member_for(role) {
            validate_member(&env, id).map_err(|e| RpcError::invalid(e).with_detail_code("COUNCIL_MEMBER_UNAVAILABLE"))?;
        }
    }
    // Preflight: every active role must be able to run, otherwise nothing starts.
    if !p_bool(p, "allowUnavailable").unwrap_or(false) {
        let av = availability(ctx, &env).await;
        let problems = unusable_roles(&av, &env, &cfg, &ROLE_ORDER, lang);
        if !problems.is_empty() {
            return Err(roles_unavailable_error(&problems, &default_roles(&av)));
        }
    }

    let (session_id, new_session, previous) = match text_param(p, "sessionId", "COUNCIL_SESSION_ID_REQUIRED")? {
        Some(id) => {
            let mut s = st();
            let rec = s.sessions.get_mut(id).ok_or_else(|| RpcError::invalid("unknown council session").with_detail_code("COUNCIL_UNKNOWN_SESSION"))?;
            if project_key(&rec.project_path) != project_key(path_s) {
                return Err(RpcError::invalid("session belongs to another project").with_detail_code("COUNCIL_SESSION_OTHER_PROJECT"));
            }
            rec.used = next_use();
            (id.to_string(), None, rec.turns.clone())
        }
        None => {
            let id = new_id();
            let rec = SessionRec {
                id: id.clone(), project_name: name.clone(), project_path: path_s.to_string(), lang, turns: seed.clone(), roles: None, min_stages: env.min_stages, saved: vec![], used: next_use(),
            };
            (id, Some(rec), seed)
        }
    };
    let turn = previous.len() + 1;

    claim_project(ctx, path_s, takeover).await?;
    let cancel = CancellationToken::new();
    register_run(RunRec {
        run_id: run_id.clone(),
        mode: "discuss",
        project_name: name.clone(),
        project_path: path_s.to_string(),
        session_id: session_id.clone(),
        started_at: now(),
        finished_at: None,
        success: None,
        cancel: cancel.clone(),
        events: vec![],
        outcome: None,
        held_finished: None,
        status: None,
        cancelled: false,
        orphaned: false,
        open_approvals: 0,
        lang,
    })?;
    // only now: a refused start (the project is busy) leaves no session behind
    if let Some(rec) = new_session {
        st().add_session(rec);
    }
    spawn_watchdog(ctx, &run_id);

    let events = CouncilEvents::new(sink_for(ctx, &run_id), run_id.clone());
    let work = {
        let (ctx, run_id, session_id, name, path_s, prompt, cancel) = (ctx.clone(), run_id.clone(), session_id.clone(), name.clone(), path_s.to_string(), prompt.clone(), cancel.clone());
        let cfg = cfg.clone();
        async move {
            let min_stages = env.min_stages;
            let council = Council::new(env);
            let responses = council.discuss(&name, &path_s, &prompt, &cfg, &previous, lang, &events, &cancel).await;
            finish_discussion(&ctx, &run_id, &session_id, &prompt, responses, lang, &cfg, min_stages).await;
        }
    };
    let ctx2 = ctx.clone();
    let rid = run_id.clone();
    tokio::spawn(async move {
        let crashed = tokio::spawn(work).await.is_err();
        release_finished(&ctx2, &rid, "discuss", crashed);
    });
    Ok(json!({ "runId": run_id, "sessionId": session_id, "projectName": name, "turn": turn }))
}

#[allow(clippy::too_many_arguments)]
async fn finish_discussion(ctx: &Arc<UiCtx>, run_id: &str, session_id: &str, prompt: &str, responses: Vec<AgentResponse>, lang: Lang, cfg: &RoleConfig, min_stages: usize) {
    // A run that was force-finished (stopped, or taken over by a newer run) must not add a late round to the session
    // or rewrite its report under the newer run.
    if st().runs.get(run_id).is_some_and(|r| r.finished_at.is_some()) {
        return;
    }
    let ready = is_ready(&responses, min_stages);
    let succeeded = responses.iter().filter(|r| r.usable()).count();
    let required = pm_council::required_successes(min_stages, responses.len());
    // A failed or stopped discussion is not a plan: the UI must not offer "Execute Plan" for it.
    let plan_in = {
        let responses = responses.clone();
        move |l: Lang| if ready { plan_from_responses(&responses, l) } else { String::new() }
    };
    let (turns, name, path, old_files) = {
        let mut s = st();
        let Some(sess) = s.sessions.get_mut(session_id) else { return };
        if !responses.is_empty() {
            sess.turns.push(CouncilTurn { user_prompt: prompt.to_string(), responses });
        }
        sess.roles = Some(cfg.clone());
        (sess.turns.clone(), sess.project_name.clone(), sess.project_path.clone(), std::mem::take(&mut sess.saved))
    };
    let mut file = Value::Null;
    if !turns.is_empty() {
        // The report of this session is rewritten: drop the previous files first so the new one keeps a clean name.
        for f in old_files {
            let _ = tokio::fs::remove_file(&f).await;
        }
        let dir = history_dir(ctx);
        match save_session(&dir, &name, &path, &turns, lang, Some(cfg)).await {
            Ok(saved) => {
                file = json!(saved.markdown_path.file_name().map(|n| n.to_string_lossy().into_owned()));
                if let Some(sess) = st().sessions.get_mut(session_id) {
                    sess.saved = vec![saved.markdown_path.clone(), saved.json_path.clone()];
                }
            }
            Err(e) => tracing::warn!("council history not saved: {e}"),
        }
    }
    let message = if ready {
        "The council result is ready.".to_string()
    } else {
        format!("Not enough members answered ({succeeded} of {required} needed), so there is no plan to execute. Fix the members that failed and run it again.")
    };
    let event = in_languages(lang, |l| {
        json!({
            "runId": run_id, "kind": "planReady", "sessionId": session_id, "plan": plan_in(l), "historyFile": file, "turns": turns.len(),
            "ready": ready, "succeeded": succeeded, "required": required, "status": session_status(&turns), "message": adapter_text(&message, l),
        })
    });
    publish(ctx, run_id, event);
}

async fn execute(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    check_start_options(p)?;
    // not used here (the plan is), but refused as `discuss` refuses it
    seed_rounds(p)?;
    let path_s = p_str(p, "projectPath").ok_or_else(|| RpcError::invalid("projectPath required").with_detail_code("COUNCIL_PROJECT_REQUIRED"))?;
    let path = check_project_dir(path_s)?;
    let lang = lang_of(p);
    let name = project_name_of(&path, p_str(p, "projectName"));
    let session_id = text_param(p, "sessionId", "COUNCIL_SESSION_ID_REQUIRED")?.map(str::to_string);
    let env = env_with_min(build_env(ctx).await, p);
    let (mut plan, mut prompt) = (p_str(p, "plan").map(str::to_string), p_str(p, "prompt").map(str::to_string));
    if let Some(id) = &session_id {
        // A plan discussed for one project must never be carried out in another one.
        if let Some(sess) = st().sessions.get(id) {
            if project_key(&sess.project_path) != project_key(path_s) {
                return Err(RpcError::invalid("session belongs to another project").with_detail_code("COUNCIL_SESSION_OTHER_PROJECT"));
            }
        }
    }
    if plan.is_none() {
        if let Some(id) = &session_id {
            let s = st();
            let sess = s.sessions.get(id).ok_or_else(|| RpcError::invalid("unknown council session").with_detail_code("COUNCIL_UNKNOWN_SESSION"))?;
            if let Some(last) = sess.turns.last() {
                if !is_ready(&last.responses, env.min_stages) {
                    return Err(RpcError::invalid("The last discussion did not get enough answers to build a plan from. Run it again first.").with_detail_code("COUNCIL_NOT_READY"));
                }
                plan = Some(plan_from_responses(&last.responses, lang));
                prompt = prompt.or_else(|| Some(last.user_prompt.clone()));
            }
        }
    }
    let plan = plan.filter(|s| !s.trim().is_empty()).ok_or_else(|| RpcError::invalid("no plan: run a discussion first").with_detail_code("COUNCIL_NO_PLAN"))?;
    let prompt = prompt.unwrap_or_default();
    let run_id = pick_run_id(p)?;
    let takeover = p_bool(p, "takeover").unwrap_or(false);
    check_busy(path_s, takeover)?;

    let (mut cfg, _) = load_roles(ctx, Some(path_s)).await;
    if let Some(r) = p.get("roles") {
        cfg = roles_from_value(r, &cfg)?;
    }
    for role in ROLE_ORDER {
        if let Some(id) = cfg.member_for(role) {
            validate_member(&env, id).map_err(|e| RpcError::invalid(e).with_detail_code("COUNCIL_MEMBER_UNAVAILABLE"))?;
        }
    }
    // Preflight: the developer must be able to run. A reviewer or tester that cannot is reported as a warning (the
    // pipeline skips an unavailable reviewer instead of treating it as a rejection).
    let mut warnings: Vec<Value> = vec![];
    {
        let av = availability(ctx, &env).await;
        if !p_bool(p, "allowUnavailable").unwrap_or(false) {
            let mut all = unusable_roles(&av, &env, &cfg, &["coder", "reviewer", "tester"], lang);
            let (blocking, soft): (Vec<Value>, Vec<Value>) = all.drain(..).partition(|v| v["role"] == "coder");
            if !blocking.is_empty() {
                return Err(roles_unavailable_error(&blocking, &default_roles(&av)));
            }
            warnings = soft;
        }
    }
    claim_project(ctx, path_s, takeover).await?;
    let cancel = CancellationToken::new();
    let gate = UiGate::new(ctx.clone(), &run_id, cancel.clone());
    register_run(RunRec {
        run_id: run_id.clone(),
        mode: "execute",
        project_name: name.clone(),
        project_path: path_s.to_string(),
        session_id: session_id.clone().unwrap_or_default(),
        started_at: now(),
        finished_at: None,
        success: None,
        cancel: cancel.clone(),
        events: vec![],
        outcome: None,
        held_finished: None,
        status: None,
        cancelled: false,
        orphaned: false,
        open_approvals: 0,
        lang,
    })?;
    spawn_watchdog(ctx, &run_id);
    let events = CouncilEvents::new(sink_for(ctx, &run_id), run_id.clone());
    let work = {
        let (ctx, run_id, path_s, name) = (ctx.clone(), run_id.clone(), path_s.to_string(), name.clone());
        let (cancel, gate) = (cancel.clone(), gate.clone());
        async move {
            let mut exec = PlanExecutor::new(env, gate.clone() as Arc<dyn ExecutionGate>, cfg.clone());
            let outcome = exec.execute_plan(&name, &path_s, &plan, &prompt, Some(&cfg), lang, &events, &cancel).await;
            let ov = serde_json::to_value(&outcome).unwrap_or(Value::Null);
            // the closing message in the other language comes with the pipeline's own `finished` event
            let other_message = {
                let mut s = st();
                let r = s.runs.get_mut(&run_id);
                let other = r.as_ref().and_then(|r| r.held_finished.as_ref()).map(|f| logged_event(f, lang.toggled())["message"].clone());
                if let Some(r) = r {
                    r.outcome = Some(ov.clone());
                }
                other.filter(Value::is_string)
            };
            let event = in_languages(lang, |l| {
                let mut outcome = ov.clone();
                if let Some(m) = other_message.as_ref().filter(|_| l != lang) {
                    outcome["message"] = m.clone();
                }
                json!({ "runId": run_id, "kind": "outcome", "outcome": outcome })
            });
            publish(&ctx, &run_id, event);
        }
    };
    let ctx2 = ctx.clone();
    let rid = run_id.clone();
    tokio::spawn(async move {
        let crashed = tokio::spawn(work).await.is_err();
        release_finished(&ctx2, &rid, "execute", crashed);
    });
    Ok(json!({ "runId": run_id, "sessionId": session_id, "projectName": name, "warnings": warnings }))
}

/// Stop a run by `runId`, or every active run of a project by `projectPath` (works for runs whose UI is gone).
async fn abort(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // a run id that cannot be read must not stop every run of the project instead
    if let Some(id) = text_param(p, "runId", "COUNCIL_INVALID_RUN_ID")? {
        let (token, running) = {
            let s = st();
            let r = s.runs.get(id).ok_or_else(|| RpcError::invalid("unknown run").with_detail_code("COUNCIL_UNKNOWN_RUN"))?;
            (r.cancel.clone(), r.finished_at.is_none())
        };
        if running {
            cancel_run_rec(ctx, id, &token);
        }
        return Ok(json!({ "runId": id, "aborted": running, "runIds": if running { vec![id.to_string()] } else { vec![] } }));
    }
    let path = p_str(p, "projectPath").ok_or_else(|| RpcError::invalid("runId or projectPath required").with_detail_code("COUNCIL_RUN_OR_PROJECT_REQUIRED"))?;
    let bl = blockers(path);
    for b in &bl {
        cancel_run_rec(ctx, &b.run_id, &b.token);
    }
    Ok(json!({ "aborted": !bl.is_empty(), "runIds": bl.iter().map(|b| b.run_id.clone()).collect::<Vec<_>>() }))
}

fn runs(p: &Value) -> RpcResult {
    let key = project_param(p)?.map(project_key);
    let s = st();
    let mut list: Vec<&RunRec> = s.runs.values().filter(|r| key.as_ref().is_none_or(|k| project_key(&r.project_path) == *k)).collect();
    list.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(json!({ "runs": list.into_iter().map(run_summary).collect::<Vec<_>>() }))
}

fn run_get(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = p_str(p, "runId").ok_or_else(|| RpcError::invalid("runId required").with_detail_code("COUNCIL_RUN_ID_REQUIRED"))?;
    let s = st();
    let r = s.runs.get(id).ok_or_else(|| RpcError::invalid("unknown run").with_detail_code("COUNCIL_UNKNOWN_RUN"))?;
    let after = p_u64(p, "after").unwrap_or(0) as usize;
    let lang = reader_lang(ctx, p);
    let events: Vec<Value> = r.events.iter().skip(after).map(|e| logged_event(e, lang)).collect();
    let outcome = r.events.iter().rev().find(|e| e["kind"] == "outcome").map(|e| logged_event(e, lang)["outcome"].clone()).or_else(|| r.outcome.clone());
    Ok(json!({ "run": run_summary(r), "events": events, "total": r.events.len(), "outcome": outcome }))
}

fn session_get(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = p_str(p, "sessionId").ok_or_else(|| RpcError::invalid("sessionId required").with_detail_code("COUNCIL_SESSION_ID_REQUIRED"))?;
    let s = st();
    let r = s.sessions.get(id).ok_or_else(|| RpcError::invalid("unknown council session").with_detail_code("COUNCIL_UNKNOWN_SESSION"))?;
    let ready = r.turns.last().is_some_and(|t| is_ready(&t.responses, r.min_stages));
    let plan = r.turns.last().map(|t| if ready { plan_from_responses(&t.responses, reader_lang(ctx, p)) } else { String::new() });
    Ok(json!({ "sessionId": r.id, "projectName": r.project_name, "projectPath": r.project_path, "lang": r.lang, "turns": r.turns, "plan": plan, "ready": ready, "roles": r.roles }))
}

async fn history_list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let entries = list_history(&history_dir(ctx), text_param(p, "project", "COUNCIL_PROJECT_REQUIRED")?).await;
    Ok(json!({ "entries": entries }))
}

/// Reads a saved report: `(file name, markdown, json twin)`.
async fn read_history(ctx: &Arc<UiCtx>, p: &Value) -> Result<(String, String, Value, PathBuf), RpcError> {
    let name = p_str(p, "fileName").ok_or_else(|| RpcError::invalid("fileName required").with_detail_code("COUNCIL_FILE_NAME_REQUIRED"))?;
    if name.contains(['/', '\\']) || name.contains("..") || !name.ends_with(".md") {
        return Err(RpcError::invalid("invalid fileName").with_detail_code("COUNCIL_INVALID_FILE_NAME"));
    }
    let dir = history_dir(ctx);
    let md = tokio::fs::read_to_string(dir.join(name)).await.map_err(|_| RpcError::invalid("history entry not found").with_detail_code("COUNCIL_HISTORY_NOT_FOUND"))?;
    let json_path = dir.join(name.trim_end_matches(".md")).with_extension("json");
    let data: Value = match tokio::fs::read(&json_path).await {
        Ok(b) => serde_json::from_slice(&b).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    Ok((name.to_string(), md, data, dir))
}

async fn history_get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (name, md, data, _) = read_history(ctx, p).await?;
    let mut out = Map::new();
    out.insert("fileName".into(), json!(name));
    out.insert("markdown".into(), json!(md));
    out.insert("data".into(), data);
    Ok(Value::Object(out))
}

/// Continue a saved session: a new server-side session seeded with its rounds, plus everything the UI needs to show
/// it again (rounds, plan, roles, project). `discuss` with the returned `sessionId` adds the next round.
async fn history_resume(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (file_name, _md, data, dir) = read_history(ctx, p).await?;
    let turns: Vec<CouncilTurn> = data.get("turns").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    if turns.is_empty() {
        return Err(RpcError::invalid("This report has no rounds to continue.").with_detail_code("COUNCIL_HISTORY_EMPTY"));
    }
    let project_path = data["projectPath"].as_str().unwrap_or("").to_string();
    let project = data["project"].as_str().map(str::to_string).unwrap_or_else(|| project_name_of(Path::new(&project_path), None));
    let lang = data.get("lang").and_then(|v| serde_json::from_value::<Lang>(v.clone()).ok()).unwrap_or_else(|| lang_of(p));
    let project_exists = !project_path.is_empty() && Path::new(&project_path).is_dir();
    let (cfg, scope) = match data.get("roles").and_then(|v| serde_json::from_value::<RoleConfig>(v.clone()).ok()) {
        Some(c) => (c, "saved"),
        None => load_roles(ctx, Some(&project_path)).await,
    };
    let env = build_env(ctx).await;
    let min_stages = env.min_stages;
    let ready = turns.last().is_some_and(|t| is_ready(&t.responses, min_stages));
    // the plan is worded for the reader; without a stated language, like the report
    let plan_lang = p_str(p, "lang").and_then(Lang::parse).unwrap_or(lang);
    let plan = if ready { turns.last().map(|t| plan_from_responses(&t.responses, plan_lang)).unwrap_or_default() } else { String::new() };
    let saved: Vec<PathBuf> = [dir.join(&file_name), dir.join(file_name.trim_end_matches(".md")).with_extension("json")].into_iter().filter(|f| f.is_file()).collect();
    let id = new_id();
    st().add_session(SessionRec {
        id: id.clone(), project_name: project.clone(), project_path: project_path.clone(), lang, turns: turns.clone(), roles: Some(cfg.clone()), min_stages, saved, used: next_use(),
    });
    let title = data["title"].as_str().map(str::to_string).unwrap_or_else(|| task_title(&turns[0].user_prompt));
    Ok(json!({
        "sessionId": id, "fileName": file_name, "project": project, "projectName": project, "projectPath": project_path, "canonicalPath": canonical_project_path(&project_path),
        "projectExists": project_exists, "lang": lang, "title": title, "status": session_status(&turns), "savedAt": data["savedAt"],
        "turns": turns, "rounds": turns.len(), "plan": plan, "ready": ready,
        "roles": roles_payload(&cfg, lang, scope),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_disk_is_recognised_in_other_places_too() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_whole_disk(dir.path().ancestors().last().unwrap()));
        assert!(!is_whole_disk(dir.path()));
        // a project may have folders with these names
        for d in ["Users", "home", "usr", "Windows"] {
            std::fs::create_dir_all(dir.path().join("proj").join(d)).unwrap();
        }
        assert!(!is_whole_disk(&dir.path().join("proj")));
        // a Windows system disk mounted in a folder
        std::fs::create_dir_all(dir.path().join("c/Windows/System32")).unwrap();
        assert!(is_whole_disk(&dir.path().join("c")) && !is_whole_disk(&dir.path().join("c/Windows")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/", dir.path().join("link")).unwrap();
            assert!(is_whole_disk(&dir.path().join("link")));
            // a project with a link to the system's folder is not the system disk
            std::fs::create_dir(dir.path().join("p2")).unwrap();
            std::os::unix::fs::symlink("/usr", dir.path().join("p2/usr")).unwrap();
            assert!(!is_whole_disk(&dir.path().join("p2")));
        }
        #[cfg(target_os = "macos")]
        for d in ["/System/Volumes/Data", "/System/Volumes/Data/", "/System/Volumes", "/System"] {
            assert!(is_whole_disk(Path::new(d)), "{d}");
        }
    }

    /// S2-236: whoever may work in the folder of all users or all programs may write to all of them.
    #[test]
    fn a_folder_of_the_system_is_too_broad_and_a_project_below_it_is_not() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_too_broad(dir.path()));
        // the names alone say nothing
        for d in ["Users", "home", "usr", "Program Files"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
            assert!(!is_too_broad(&dir.path().join(d)), "{d}");
        }
        std::fs::create_dir_all(dir.path().join("c/Windows/System32")).unwrap();
        std::fs::create_dir_all(dir.path().join("c/Users/ada/app")).unwrap();
        for (d, broad) in [("c/Users", true), ("c/Windows", true), ("c/Users/ada", false), ("c/Users/ada/app", false)] {
            assert_eq!(is_too_broad(&dir.path().join(d)), broad, "{d}");
        }
        #[cfg(unix)]
        {
            for d in SYSTEM_FOLDERS.iter().map(Path::new).filter(|d| d.is_dir()) {
                assert!(is_too_broad(d), "{}", d.display());
            }
            assert!(is_too_broad(Path::new("/usr/")) && is_too_broad(Path::new("/usr/bin/..")));
            assert!(!is_too_broad(Path::new("/usr/share")));
            std::os::unix::fs::symlink("/usr", dir.path().join("link")).unwrap();
            assert!(is_too_broad(&dir.path().join("link")));
        }
        #[cfg(target_os = "macos")]
        assert!(is_too_broad(Path::new("/System/Volumes/Data/Users")));
        #[cfg(windows)]
        for d in ["C:\\Users", "c:\\windows", "C:\\Program Files"] {
            assert!(is_too_broad(Path::new(d)), "{d}");
        }
    }

    #[test]
    fn a_finished_event_the_adapter_makes_follows_each_windows_language() {
        let (stored, f) = adapter_finished("r1", "plan", "Stopped.", "cancelled", Lang::Tr);
        assert_eq!(stored["message"], "Durduruldu.", "the run log keeps the page's language");
        assert_eq!(f.payload_for(false)["message"], "Stopped.");
        assert_eq!(f.payload_for(true)["message"], "Durduruldu.");
        assert_eq!(f.payload_for(true)["status"], "cancelled");
    }

    #[test]
    fn the_routers_cli_problem_overrules_the_councils_own_check() {
        // S1-24: Accounts and the chat picker read the router's problem; Council must not call the same CLI ready
        assert_eq!(with_router_problem(Ok(()), None), Ok(()));
        assert_eq!(with_router_problem(Ok(()), Some("sign_in_again")), Err("Sign in again.".to_string()));
        assert_eq!(with_router_problem(Ok(()), Some("not_eligible")), Err("Not available for this account.".to_string()));
        assert_eq!(with_router_problem(Err("Not signed in.".into()), Some("sign_in_again")), Err("Sign in again.".to_string()));
        assert_eq!(with_router_problem(Err("Not signed in.".into()), Some("not_eligible")), Err("Not available for this account.".to_string()));
        // a CLI that is missing or does not start keeps its own, more basic reason
        assert_eq!(with_router_problem(Err("Not installed.".into()), Some("not_eligible")), Err("Not installed.".to_string()));
    }

    #[test]
    fn every_cannot_run_reason_has_a_turkish_text() {
        // every reason literal produced by `cli_usable` / `Availability::check`
        let reasons = [
            "Command-line agents are turned off here.",
            "Unknown agent.",
            "Not installed.",
            "Installed, but it does not start. Reinstall it.",
            "Not signed in.",
            "Sign in again.",
            "Not available for this account.",
            "It did not answer when checked.",
            "Not set up. Add its key or sign in under Settings.",
            "Not a valid model.",
            "Unknown alias.",
        ];
        for r in reasons {
            let tr = reason_text(r, Lang::Tr);
            assert_ne!(tr, r, "{r} has no Turkish text");
            assert_eq!(reason_text(r, Lang::En), r);
        }
        assert_eq!(reason_text("something new", Lang::Tr), "something new");
    }

    fn rec(id: &str, path: &str, finished: bool) -> RunRec {
        RunRec {
            run_id: id.into(),
            mode: "discuss",
            project_name: "p".into(),
            project_path: path.into(),
            session_id: String::new(),
            started_at: 1,
            finished_at: finished.then_some(2),
            success: None,
            cancel: CancellationToken::new(),
            events: vec![],
            outcome: None,
            held_finished: None,
            status: None,
            cancelled: false,
            orphaned: false,
            open_approvals: 0,
            lang: Lang::default(),
        }
    }

    #[test]
    fn adapter_messages_follow_the_page_language() {
        assert_eq!(adapter_text("Stopped.", Lang::En), "Stopped.");
        assert_eq!(adapter_text("Stopped.", Lang::Tr), "Durduruldu.");
        let m = "Not enough members answered (1 of 3 needed), so there is no plan to execute. Fix the members that failed and run it again.";
        assert_eq!(adapter_text(m, Lang::En), m);
        assert!(adapter_text(m, Lang::Tr).starts_with("Yeterli üye yanıt vermedi (gereken 3, yanıt veren 1)"), "{}", adapter_text(m, Lang::Tr));
        assert_eq!(adapter_text("something new", Lang::Tr), "something new");
    }

    #[test]
    fn nothing_is_published_after_a_run_was_finished() {
        let id = format!("t-{}", uuid::Uuid::new_v4().simple());
        register_run(rec(&id, &format!("/tmp/council-pub-{id}"), true)).unwrap();
        assert!(!record_event(&id, &json!({ "runId": id, "kind": "stageStarted" })));
        assert!(!record_event(&id, &json!({ "runId": id, "kind": "finished" })));
        let s = st();
        let r = s.runs.get(&id).unwrap();
        assert!(r.events.is_empty() && r.held_finished.is_none());
    }

    #[test]
    fn old_sessions_are_dropped_but_never_one_in_use() {
        let mut s = State::default();
        let sess = |id: &str| SessionRec {
            id: id.into(), project_name: "p".into(), project_path: "/p".into(), lang: Lang::En, turns: vec![], min_stages: 1, roles: None, saved: vec![], used: next_use(),
        };
        let mut run = rec("r", "/p", false);
        run.session_id = "s0".into();
        s.runs.insert("r".into(), run);
        for i in 0..MAX_SESSIONS {
            s.add_session(sess(&format!("s{i}")));
        }
        s.sessions.get_mut("s1").unwrap().used = next_use();
        s.add_session(sess("new"));
        assert_eq!(s.sessions.len(), MAX_SESSIONS);
        assert!(s.sessions.contains_key("s0"), "a run still works on it");
        assert!(s.sessions.contains_key("s1"), "used again a moment ago");
        assert!(!s.sessions.contains_key("s2") && s.sessions.contains_key("new"));
    }

    #[test]
    fn every_refusal_has_a_turkish_text() {
        // every message literal given to `RpcError::invalid` in this file
        let code = include_str!("polymind_council.rs").split("#[cfg(test)]").next().unwrap();
        let mut n = 0;
        for part in code.split("RpcError::invalid(").skip(1) {
            let part = part.strip_prefix("format!(").unwrap_or(part);
            let Some(text) = part.strip_prefix('"').and_then(|t| t.split('"').next()) else { continue };
            // `{path}` stands for the variable part
            let shown = match (text.find('{'), text.find('}')) {
                (Some(a), Some(b)) => format!("{}x{}", &text[..a], &text[b + 1..]),
                _ => text.to_string(),
            };
            assert!(super::super::feat_automation::tr_lookup(TR_MESSAGES, &shown).is_some(), "no Turkish text: {text}");
            n += 1;
        }
        assert!(n > 20, "{n}");
    }

    #[test]
    fn one_running_run_per_project() {
        let dir = format!("/tmp/polymind-council-unit-{}", new_id());
        let a = format!("unit-a-{}", new_id());
        let b = format!("unit-b-{}", new_id());
        register_run(rec(&a, &dir, false)).unwrap();
        let e = register_run(rec(&b, &dir, false)).unwrap_err();
        assert_eq!(e.details.as_ref().and_then(|d| d["code"].as_str()), Some("COUNCIL_BUSY"));
        assert!(register_run(rec(&a, &format!("{dir}-other"), false)).is_err(), "a run id is used once");
        st().runs.get_mut(&a).unwrap().finished_at = Some(3);
        register_run(rec(&b, &dir, false)).unwrap();
        let mut s = st();
        for id in [&a, &b] {
            s.runs.remove(id);
            s.order.retain(|x| x != id);
        }
    }
}
