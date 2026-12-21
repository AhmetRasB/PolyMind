//! `polymind.council.*`: the AgentCouncil port (roles, deliberation, Execute Plan pipeline, history).
//!
//! * `polymind.council.agents` / `.agents.pin` / `.members`: installed CLI agents, model pins, picker data.
//! * `polymind.council.roles.get` / `.roles.set`: [`RoleConfig`] persisted in the store, per project.
//! * `polymind.council.projects.scan`: AgentCouncil's project selector.
//! * `polymind.council.discuss` / `.execute` / `.abort`: runs; progress streams as the
//!   `polymind.council.event` event (the `CouncilEnvelope` payloads of `pm-council`, plus `planReady` / `outcome`).
//! * `polymind.council.run.get` / `.runs` / `.session.get`: state recovery for a UI that reloaded.
//! * `polymind.council.history.list` / `.history.get`: saved session reports.
//!
//! Every shell command of the Execute Plan pipeline (and the agents' write access) is confirmed through the
//! regular approval flow (`exec.approval.requested`), see [`UiGate`].

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use pm_council::{
    agent_meta, agent_metas, detect_agents, discover_bin, find_project, list_history, plan_from_responses, role_info, roles_table, save_session_history,
    scan_projects, AgentResponse, Council, CouncilEnv, CouncilEnvelope, CouncilEvents, CouncilTurn, ExecutionGate, Lang, ModelMemberRunner,
    PlanExecutor, RoleConfig, ROLE_ORDER,
};
use pm_council::member::MemberRef;
use pm_types::*;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::ctx::ClawCtx;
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
];

/// Event carrying every `CouncilEnvelope` (and the adapter's `planReady` / `outcome` kinds).
pub const EVENT: &str = "polymind.council.event";

const KV_ROLES: &str = "council/roles";
const KV_PINS: &str = "council/pins";
const KV_SOURCE_DIR: &str = "council/source-dir";
const MAX_RUNS: usize = 24;
const MAX_EVENTS: usize = 4000;
const MAX_PROMPT_CHARS: usize = 60_000;
/// How long an approval card may stay open before the action is denied.
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(900);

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
}

struct SessionRec {
    id: String,
    project_name: String,
    project_path: String,
    lang: Lang,
    turns: Vec<CouncilTurn>,
    /// Report files written by the last save (replaced on the next one).
    saved: Vec<PathBuf>,
}

#[derive(Default)]
struct State {
    runs: HashMap<String, RunRec>,
    order: VecDeque<String>,
    sessions: HashMap<String, SessionRec>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
fn st() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long an approval card may stay open (`POLYMIND_COUNCIL_APPROVAL_TIMEOUT_MS` overrides the default).
fn approval_timeout() -> Duration {
    std::env::var("POLYMIND_COUNCIL_APPROVAL_TIMEOUT_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_millis).unwrap_or(DEFAULT_APPROVAL_TIMEOUT)
}

/// Record the event in the run log and broadcast it.
fn publish(ctx: &ClawCtx, run_id: &str, payload: Value) {
    let is_finished = payload.get("kind").and_then(Value::as_str) == Some("finished");
    {
        let mut s = st();
        if let Some(r) = s.runs.get_mut(run_id) {
            if is_finished {
                r.held_finished = Some(payload);
                return;
            }
            if r.events.len() < MAX_EVENTS {
                r.events.push(payload.clone());
            }
        }
    }
    ctx.emit(OutFrame::new(EVENT, payload));
}

/// Send the run's `finished` event (the held one, or a synthesized one when the work ended without it).
fn release_finished(ctx: &Arc<ClawCtx>, run_id: &str, mode: &str, crashed: bool) {
    let payload = {
        let mut s = st();
        let Some(r) = s.runs.get_mut(run_id) else { return };
        if r.finished_at.is_some() {
            return;
        }
        let payload = r.held_finished.take().unwrap_or_else(|| {
            let message = if crashed { "internal error" } else { "ended without result" };
            serde_json::to_value(CouncilEnvelope {
                run_id: run_id.to_string(),
                event: pm_council::CouncilEvent::Finished { mode: mode.into(), success: false, message: message.into() },
            })
            .unwrap_or(Value::Null)
        });
        r.finished_at = Some(now());
        r.success = payload.get("success").and_then(Value::as_bool);
        if r.events.len() < MAX_EVENTS {
            r.events.push(payload.clone());
        }
        payload
    };
    ctx.emit(OutFrame::new(EVENT, payload));
}

fn sink_for(ctx: &Arc<ClawCtx>, run_id: &str) -> EventSink {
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

fn register_run(rec: RunRec) {
    let mut s = st();
    s.order.push_back(rec.run_id.clone());
    s.runs.insert(rec.run_id.clone(), rec);
    while s.order.len() > MAX_RUNS {
        // never evict a run that is still going
        let Some(pos) = s.order.iter().position(|id| s.runs.get(id).is_none_or(|r| r.finished_at.is_some())) else { break };
        if let Some(id) = s.order.remove(pos) {
            s.runs.remove(&id);
        }
    }
}

fn run_summary(r: &RunRec) -> Value {
    json!({
        "runId": r.run_id, "mode": r.mode, "projectName": r.project_name, "projectPath": r.project_path, "sessionId": r.session_id,
        "startedAt": r.started_at, "finishedAt": r.finished_at, "success": r.success, "running": r.finished_at.is_none(),
    })
}

// ---------------------------------------------------------------- helpers

fn lang_of(p: &Value) -> Lang {
    p_str(p, "lang").and_then(Lang::parse).unwrap_or_default()
}

fn project_key(path: &str) -> String {
    let n = path.trim().replace('\\', "/");
    n.trim_end_matches('/').to_lowercase()
}

fn valid_id(s: &str) -> bool {
    (6..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

async fn kv_get(ctx: &ClawCtx, key: &str) -> Option<Value> {
    ctx.deps.store.kv_get(key).await.ok().flatten()
}

async fn load_pins(ctx: &ClawCtx) -> HashMap<String, String> {
    kv_get(ctx, KV_PINS)
        .await
        .and_then(|v| serde_json::from_value::<HashMap<String, String>>(v).ok())
        .unwrap_or_default()
}

/// The council environment: the host's (fake or real) one, completed with the engine runner, the user's
/// agent profiles as `alias:` members and the persisted model pins.
async fn build_env(ctx: &Arc<ClawCtx>) -> Arc<CouncilEnv> {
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
    Arc::new(env)
}

fn history_dir(ctx: &ClawCtx) -> PathBuf {
    ctx.deps
        .extras
        .council_history_dir
        .clone()
        .or_else(|| ctx.cfg.data_dir.as_ref().map(|d| d.join("council-history")))
        .unwrap_or_else(|| std::env::temp_dir().join("polymind-council-history"))
}

fn check_project_dir(path: &str) -> Result<PathBuf, RpcError> {
    if path.is_empty() {
        return Err(RpcError::invalid("projectPath required"));
    }
    let p = PathBuf::from(path);
    if !p.is_dir() {
        return Err(RpcError::invalid(format!("project folder not found: {path}")));
    }
    Ok(p)
}

fn project_name_of(path: &Path, given: Option<&str>) -> String {
    given.map(str::to_string).or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "project".into())
}

/// A member id is valid when it names a known CLI agent, a well-formed `model:` or a known `alias:`.
fn validate_member(env: &CouncilEnv, id: &str) -> Result<(), String> {
    match MemberRef::parse(id) {
        MemberRef::Cli(c) => agent_meta(&c).map(|_| ()).ok_or_else(|| format!("unknown agent: {id}")),
        MemberRef::Model(m) => match m.split_once('/') {
            Some((p, mo)) if !p.is_empty() && !mo.is_empty() => Ok(()),
            _ => Err(format!("invalid model member: {id} (expected model:<provider>/<model>)")),
        },
        MemberRef::Alias(h) => env.aliases.contains_key(&h).then_some(()).ok_or_else(|| format!("unknown alias: {id}")),
    }
}

fn roles_from_value(v: &Value, base: &RoleConfig) -> Result<RoleConfig, String> {
    let mut cfg = base.clone();
    let obj = v.as_object().ok_or("roles must be an object")?;
    for role in ROLE_ORDER {
        if let Some(id) = obj.get(role).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            cfg.set_member(role, id);
        }
    }
    if let Some(steps) = obj.get("activeSteps").and_then(Value::as_array) {
        let wanted: Vec<&str> = steps.iter().filter_map(Value::as_str).collect();
        cfg.active_steps = ROLE_ORDER.iter().filter(|r| wanted.contains(r)).map(|s| s.to_string()).collect();
        if cfg.active_steps.is_empty() {
            return Err("at least one step must stay active".into());
        }
    }
    Ok(cfg)
}

async fn load_roles(ctx: &ClawCtx, project_path: Option<&str>) -> (RoleConfig, &'static str) {
    if let Some(p) = project_path {
        if let Some(v) = kv_get(ctx, &format!("{KV_ROLES}/{}", project_key(p))).await {
            if let Ok(c) = serde_json::from_value::<RoleConfig>(v) {
                return (c, "project");
            }
        }
    }
    if let Some(v) = kv_get(ctx, KV_ROLES).await {
        if let Ok(c) = serde_json::from_value::<RoleConfig>(v) {
            return (c, "default");
        }
    }
    (RoleConfig::default(), "builtin")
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
    ctx: Arc<ClawCtx>,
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
        let title: String = format!("Council: {}", prompt.lines().next().unwrap_or("").chars().take(48).collect::<String>());
        let session = engine
            .create_session(pm_engine::CreateSessionArgs {
                title: Some(title),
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
    ctx: Arc<ClawCtx>,
    run_id: String,
    cancel: CancellationToken,
    timeout: Duration,
}

impl UiGate {
    pub fn new(ctx: Arc<ClawCtx>, run_id: &str, cancel: CancellationToken) -> Arc<Self> {
        Arc::new(Self { ctx, run_id: run_id.to_string(), cancel, timeout: approval_timeout() })
    }

    async fn ask(&self, action: &str, detail: &str) -> bool {
        let id = new_id();
        let risk = if action == "deploy" { RiskLevel::Dangerous } else { RiskLevel::Execute };
        let req = PermissionRequest {
            id: id.clone(),
            session_id: format!("council:{}", self.run_id),
            run_id: self.run_id.clone(),
            tool: action.to_string(),
            input: json!({ "action": action, "detail": detail, "council": true }),
            risk,
            summary: format!("[{action}] {detail}"),
            diff: None,
        };
        let gate = self.ctx.deps.gate.clone();
        self.ctx.deps.hub.emit(AgentEvent::PermissionRequested { request: req.clone() });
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
                gate.respond(&id, PermissionDecision::Deny { reason: Some("approval timed out".into()) });
                fut.await
            }
        };
        let allowed = !matches!(decision, PermissionDecision::Deny { .. });
        self.ctx.deps.hub.emit(AgentEvent::PermissionResolved { request_id: id, allowed });
        allowed
    }
}

#[async_trait]
impl ExecutionGate for UiGate {
    async fn confirm(&self, action: &str, detail: &str) -> bool {
        self.ask(action, detail).await
    }
}

// --------------------------------------------------------------- dispatch

pub async fn dispatch(ctx: &Arc<ClawCtx>, method: &str, p: &Value) -> Option<RpcResult> {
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
        "polymind.council.runs" => runs(),
        "polymind.council.run.get" => run_get(p),
        "polymind.council.session.get" => session_get(p),
        "polymind.council.history.list" => history_list(ctx, p).await,
        "polymind.council.history.get" => history_get(ctx, p).await,
        _ => return None,
    };
    Some(r)
}

async fn env_snapshot(ctx: &Arc<ClawCtx>) -> Arc<CouncilEnv> {
    build_env(ctx).await
}

async fn agents(ctx: &Arc<ClawCtx>, _p: &Value) -> RpcResult {
    let env = env_snapshot(ctx).await;
    let list = detect_agents(&env.bin_overrides).await;
    let pins = load_pins(ctx).await;
    let out: Vec<Value> = list
        .into_iter()
        .map(|a| {
            let pin = pins.get(&a.id).cloned().or_else(|| env.agent_models.get(&a.id).cloned());
            let mut v = serde_json::to_value(&a).unwrap_or(Value::Null);
            v["modelPin"] = pin.map(Value::String).unwrap_or(Value::Null);
            v
        })
        .collect();
    Ok(json!({ "agents": out, "defaultRoles": RoleConfig::default() }))
}

async fn agents_pin(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "agentId").ok_or_else(|| RpcError::invalid("agentId required"))?;
    agent_meta(id).ok_or_else(|| RpcError::invalid(format!("unknown agent: {id}")))?;
    let model = p.get("model").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if model.len() > 200 || model.chars().any(char::is_whitespace) {
        return Err(RpcError::invalid("invalid model slug"));
    }
    let mut pins = load_pins(ctx).await;
    if model.is_empty() {
        pins.remove(id);
    } else {
        pins.insert(id.to_string(), model.to_string());
    }
    ctx.deps.store.kv_set(KV_PINS, &json!(pins)).await?;
    Ok(json!({ "agentId": id, "modelPin": if model.is_empty() { Value::Null } else { json!(model) } }))
}

async fn members(ctx: &Arc<ClawCtx>) -> RpcResult {
    let env = env_snapshot(ctx).await;
    let pins = load_pins(ctx).await;
    let cli: Vec<Value> = agent_metas()
        .iter()
        .map(|m| {
            let loc = discover_bin(m.id, &env.bin_overrides);
            json!({
                "id": m.id, "name": m.name, "provider": m.provider, "icon": m.icon, "color": m.color, "roleEn": m.role_en, "roleTr": m.role_tr,
                "installed": loc.as_ref().is_some_and(|l| l.found), "modelPin": pins.get(m.id),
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

async fn roles_get(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let (cfg, scope) = load_roles(ctx, p_str(p, "projectPath")).await;
    Ok(roles_payload(&cfg, lang_of(p), scope))
}

async fn roles_set(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let roles = p.get("roles").ok_or_else(|| RpcError::invalid("roles required"))?;
    let path = p_str(p, "projectPath");
    let (base, _) = load_roles(ctx, path).await;
    let cfg = roles_from_value(roles, &base).map_err(RpcError::invalid)?;
    let env = env_snapshot(ctx).await;
    for role in ROLE_ORDER {
        if let Some(id) = cfg.member_for(role) {
            validate_member(&env, id).map_err(RpcError::invalid)?;
        }
    }
    let key = match path {
        Some(pp) => format!("{KV_ROLES}/{}", project_key(pp)),
        None => KV_ROLES.to_string(),
    };
    ctx.deps.store.kv_set(&key, &serde_json::to_value(&cfg).unwrap_or(Value::Null)).await?;
    Ok(roles_payload(&cfg, lang_of(p), if path.is_some() { "project" } else { "default" }))
}

async fn projects_scan(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let dir = match p_str(p, "sourceDir") {
        Some(d) => PathBuf::from(d),
        None => match kv_get(ctx, KV_SOURCE_DIR).await.and_then(|v| v.as_str().map(PathBuf::from)) {
            Some(d) => d,
            None => pm_council::default_source_dir(),
        },
    };
    if !dir.is_dir() {
        return Err(RpcError::invalid(format!("folder not found: {}", dir.display())));
    }
    let projects = scan_projects(&dir).await;
    let _ = ctx.deps.store.kv_set(KV_SOURCE_DIR, &json!(dir.display().to_string())).await;
    let registered: Vec<Value> = ctx
        .deps
        .store
        .list_projects()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|pr| json!({ "name": pr.name, "path": pr.path.display().to_string() }))
        .collect();
    let _ = find_project; // selection by number/name is a UI concern; the full list is returned
    Ok(json!({ "sourceDir": dir.display().to_string(), "projects": projects, "registered": registered }))
}

fn check_busy(project_path: &str) -> Result<(), RpcError> {
    let key = project_key(project_path);
    if st().runs.values().any(|r| r.finished_at.is_none() && project_key(&r.project_path) == key) {
        return Err(RpcError::invalid("a council run is already active for this project").with_detail_code("COUNCIL_BUSY"));
    }
    Ok(())
}

fn pick_run_id(p: &Value) -> Result<String, RpcError> {
    match p_str(p, "runId") {
        Some(id) if valid_id(id) => {
            if st().runs.contains_key(id) {
                return Err(RpcError::invalid("runId already used"));
            }
            Ok(id.to_string())
        }
        Some(_) => Err(RpcError::invalid("invalid runId")),
        None => Ok(new_id()),
    }
}

async fn discuss(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let path_s = p_str(p, "projectPath").ok_or_else(|| RpcError::invalid("projectPath required"))?;
    let path = check_project_dir(path_s)?;
    let prompt = p_str(p, "prompt").ok_or_else(|| RpcError::invalid("prompt required"))?.to_string();
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(RpcError::invalid("prompt too long"));
    }
    let lang = lang_of(p);
    let name = project_name_of(&path, p_str(p, "projectName"));
    let run_id = pick_run_id(p)?;
    check_busy(path_s)?;

    let (mut cfg, _) = load_roles(ctx, Some(path_s)).await;
    if let Some(r) = p.get("roles") {
        cfg = roles_from_value(r, &cfg).map_err(RpcError::invalid)?;
    }
    let env = build_env(ctx).await;
    for role in ROLE_ORDER {
        if let Some(id) = cfg.member_for(role) {
            validate_member(&env, id).map_err(RpcError::invalid)?;
        }
    }

    let session_id = match p_str(p, "sessionId") {
        Some(id) => {
            let s = st();
            let rec = s.sessions.get(id).ok_or_else(|| RpcError::invalid("unknown council session"))?;
            if project_key(&rec.project_path) != project_key(path_s) {
                return Err(RpcError::invalid("session belongs to another project"));
            }
            id.to_string()
        }
        None => {
            let id = new_id();
            // a saved report can seed the new session with its earlier rounds
            let seed: Vec<CouncilTurn> = p.get("turns").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
            st().sessions.insert(id.clone(), SessionRec { id: id.clone(), project_name: name.clone(), project_path: path_s.to_string(), lang, turns: seed, saved: vec![] });
            id
        }
    };
    let previous: Vec<CouncilTurn> = st().sessions.get(&session_id).map(|s| s.turns.clone()).unwrap_or_default();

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
    });

    let events = CouncilEvents::new(sink_for(ctx, &run_id), run_id.clone());
    let work = {
        let (ctx, run_id, session_id, name, path_s, prompt, cancel) = (ctx.clone(), run_id.clone(), session_id.clone(), name.clone(), path_s.to_string(), prompt.clone(), cancel.clone());
        async move {
            let council = Council::new(env);
            let responses = council.discuss(&name, &path_s, &prompt, &cfg, &previous, lang, &events, &cancel).await;
            finish_discussion(&ctx, &run_id, &session_id, &prompt, responses, lang).await;
        }
    };
    let ctx2 = ctx.clone();
    let rid = run_id.clone();
    tokio::spawn(async move {
        let crashed = tokio::spawn(work).await.is_err();
        release_finished(&ctx2, &rid, "discuss", crashed);
    });
    Ok(json!({ "runId": run_id, "sessionId": session_id, "projectName": name, "turn": st().sessions.get(&session_id).map(|s| s.turns.len() + 1).unwrap_or(1) }))
}

async fn finish_discussion(ctx: &Arc<ClawCtx>, run_id: &str, session_id: &str, prompt: &str, responses: Vec<AgentResponse>, lang: Lang) {
    let plan = plan_from_responses(&responses);
    let (turns, name, path, old_files) = {
        let mut s = st();
        let Some(sess) = s.sessions.get_mut(session_id) else { return };
        if !responses.is_empty() {
            sess.turns.push(CouncilTurn { user_prompt: prompt.to_string(), responses });
        }
        (sess.turns.clone(), sess.project_name.clone(), sess.project_path.clone(), std::mem::take(&mut sess.saved))
    };
    let mut file = Value::Null;
    if !turns.is_empty() {
        // The report of this session is rewritten: drop the previous files first so the new one keeps a clean name.
        for f in old_files {
            let _ = tokio::fs::remove_file(&f).await;
        }
        let dir = history_dir(ctx);
        match save_session_history(&dir, &name, &path, &turns, lang).await {
            Ok(saved) => {
                file = json!(saved.markdown_path.file_name().map(|n| n.to_string_lossy().into_owned()));
                if let Some(sess) = st().sessions.get_mut(session_id) {
                    sess.saved = vec![saved.markdown_path.clone(), saved.json_path.clone()];
                }
            }
            Err(e) => tracing::warn!("council history not saved: {e}"),
        }
    }
    publish(ctx, run_id, json!({ "runId": run_id, "kind": "planReady", "sessionId": session_id, "plan": plan, "historyFile": file, "turns": turns.len() }));
}

async fn execute(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let path_s = p_str(p, "projectPath").ok_or_else(|| RpcError::invalid("projectPath required"))?;
    let path = check_project_dir(path_s)?;
    let lang = lang_of(p);
    let name = project_name_of(&path, p_str(p, "projectName"));
    let session_id = p_str(p, "sessionId").map(str::to_string);
    let (mut plan, mut prompt) = (p_str(p, "plan").map(str::to_string), p_str(p, "prompt").map(str::to_string));
    if plan.is_none() {
        if let Some(id) = &session_id {
            let s = st();
            let sess = s.sessions.get(id).ok_or_else(|| RpcError::invalid("unknown council session"))?;
            if let Some(last) = sess.turns.last() {
                plan = Some(plan_from_responses(&last.responses));
                prompt = prompt.or_else(|| Some(last.user_prompt.clone()));
            }
        }
    }
    let plan = plan.filter(|s| !s.trim().is_empty()).ok_or_else(|| RpcError::invalid("no plan: run a discussion first").with_detail_code("COUNCIL_NO_PLAN"))?;
    let prompt = prompt.unwrap_or_default();
    let run_id = pick_run_id(p)?;
    check_busy(path_s)?;

    let (mut cfg, _) = load_roles(ctx, Some(path_s)).await;
    if let Some(r) = p.get("roles") {
        cfg = roles_from_value(r, &cfg).map_err(RpcError::invalid)?;
    }
    let cancel = CancellationToken::new();
    let gate = UiGate::new(ctx.clone(), &run_id, cancel.clone());
    let env = build_env(ctx).await;
    for role in ROLE_ORDER {
        if let Some(id) = cfg.member_for(role) {
            validate_member(&env, id).map_err(RpcError::invalid)?;
        }
    }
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
    });
    let events = CouncilEvents::new(sink_for(ctx, &run_id), run_id.clone());
    let work = {
        let (ctx, run_id, path_s, name) = (ctx.clone(), run_id.clone(), path_s.to_string(), name.clone());
        let (cancel, gate) = (cancel.clone(), gate.clone());
        async move {
            let mut exec = PlanExecutor::new(env, gate.clone() as Arc<dyn ExecutionGate>, cfg.clone());
            let outcome = exec.execute_plan(&name, &path_s, &plan, &prompt, Some(&cfg), lang, &events, &cancel).await;
            let ov = serde_json::to_value(&outcome).unwrap_or(Value::Null);
            if let Some(r) = st().runs.get_mut(&run_id) {
                r.outcome = Some(ov.clone());
            }
            publish(&ctx, &run_id, json!({ "runId": run_id, "kind": "outcome", "outcome": ov }));
        }
    };
    let ctx2 = ctx.clone();
    let rid = run_id.clone();
    tokio::spawn(async move {
        let crashed = tokio::spawn(work).await.is_err();
        release_finished(&ctx2, &rid, "execute", crashed);
    });
    Ok(json!({ "runId": run_id, "sessionId": session_id, "projectName": name }))
}

async fn abort(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "runId").ok_or_else(|| RpcError::invalid("runId required"))?;
    let (token, running) = {
        let s = st();
        let r = s.runs.get(id).ok_or_else(|| RpcError::invalid("unknown run"))?;
        (r.cancel.clone(), r.finished_at.is_none())
    };
    if running {
        token.cancel();
        ctx.deps.gate.cancel_run(id);
    }
    Ok(json!({ "runId": id, "aborted": running }))
}

fn runs() -> RpcResult {
    let s = st();
    let mut list: Vec<&RunRec> = s.runs.values().collect();
    list.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(json!({ "runs": list.into_iter().map(run_summary).collect::<Vec<_>>() }))
}

fn run_get(p: &Value) -> RpcResult {
    let id = p_str(p, "runId").ok_or_else(|| RpcError::invalid("runId required"))?;
    let s = st();
    let r = s.runs.get(id).ok_or_else(|| RpcError::invalid("unknown run"))?;
    let after = p_u64(p, "after").unwrap_or(0) as usize;
    Ok(json!({ "run": run_summary(r), "events": r.events.iter().skip(after).collect::<Vec<_>>(), "total": r.events.len(), "outcome": r.outcome }))
}

fn session_get(p: &Value) -> RpcResult {
    let id = p_str(p, "sessionId").ok_or_else(|| RpcError::invalid("sessionId required"))?;
    let s = st();
    let r = s.sessions.get(id).ok_or_else(|| RpcError::invalid("unknown council session"))?;
    let plan = r.turns.last().map(|t| plan_from_responses(&t.responses));
    Ok(json!({ "sessionId": r.id, "projectName": r.project_name, "projectPath": r.project_path, "lang": r.lang, "turns": r.turns, "plan": plan }))
}

async fn history_list(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let entries = list_history(&history_dir(ctx), p_str(p, "project")).await;
    Ok(json!({ "entries": entries }))
}

async fn history_get(ctx: &Arc<ClawCtx>, p: &Value) -> RpcResult {
    let name = p_str(p, "fileName").ok_or_else(|| RpcError::invalid("fileName required"))?;
    if name.contains(['/', '\\']) || name.contains("..") || !name.ends_with(".md") {
        return Err(RpcError::invalid("invalid fileName"));
    }
    let dir = history_dir(ctx);
    let md = tokio::fs::read_to_string(dir.join(name)).await.map_err(|_| RpcError::invalid("history entry not found"))?;
    let json_path = dir.join(name.trim_end_matches(".md")).with_extension("json");
    let data: Value = match tokio::fs::read(&json_path).await {
        Ok(b) => serde_json::from_slice(&b).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    let mut out = Map::new();
    out.insert("fileName".into(), json!(name));
    out.insert("markdown".into(), json!(md));
    out.insert("data".into(), data);
    Ok(Value::Object(out))
}
