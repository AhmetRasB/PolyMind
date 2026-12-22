//! `polymind.local.*`: local models (hardware, recommendations, Ollama / LM Studio management).
//!
//! * `polymind.local.hardware`  `{refresh?}`: CPU / RAM / GPUs / free disk of this machine.
//! * `polymind.local.recommend` `{ctx?, refresh?}`: hardware + curated models with fit / memory / speed estimates, per use case tiers.
//! * `polymind.local.runtimes`: Ollama + LM Studio status, official install command, running jobs.
//! * `polymind.local.install`   `{runtime}`: APPROVAL-GATED. Returns the exact command at once and raises an approval card
//!   (`exec.approval.requested`); the command only runs after the user allowed it.
//! * `polymind.local.start`     `{runtime}`: start the runtime's server.
//! * `polymind.local.pull` `{runtime, model}`: download (Ollama `/api/pull`, LM Studio `lms get`).
//! * `polymind.local.cancel`    `{id}`: cancel a pull / install job.
//! * `polymind.local.tune`      `{model, numCtx?, name?}`: Ollama only; creates a derived model with a larger `num_ctx`.
//! * `polymind.local.settings`  `{showUncensored?}`: get / set (persisted). The opt-in "uncensored" category is hidden unless enabled.
//! * `polymind.local.delete`    `{runtime, model}`, `polymind.local.models`: installed local models.
//!
//! Progress of installs and pulls streams as the `polymind.local.progress` event
//! `{id, kind: "pull"|"install", runtime, model?, status, phase, message, percent, completed, total, speedBps, etaSecs, error?}`;
//! `status` is `awaiting_approval | running | done | error | cancelled | denied`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pm_local::{Endpoints, LocalError, PullProgress};
use pm_types::*;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "polymind.local.hardware",
    "polymind.local.recommend",
    "polymind.local.runtimes",
    "polymind.local.install",
    "polymind.local.start",
    "polymind.local.pull",
    "polymind.local.cancel",
    "polymind.local.delete",
    "polymind.local.models",
    "polymind.local.tune",
    "polymind.local.settings",
];

const EV_PROGRESS: &str = "polymind.local.progress";
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);
const HW_TTL: Duration = Duration::from_secs(60);

struct Job {
    kind: &'static str,
    runtime: String,
    model: Option<String>,
    cancel: CancellationToken,
    last: Value,
}

struct State {
    jobs: HashMap<String, Job>,
    hw: Option<(Instant, pm_local::HardwareInfo)>,
}

fn st() -> std::sync::MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State { jobs: HashMap::new(), hw: None })).lock().unwrap_or_else(|e| e.into_inner())
}

fn req_str<'a>(p: &'a Value, k: &str) -> Result<&'a str, RpcError> {
    p_str(p, k).ok_or_else(|| RpcError::invalid(format!("{k} required")))
}

fn runtime_param(p: &Value) -> Result<&str, RpcError> {
    match req_str(p, "runtime")? {
        r @ ("ollama" | "lmstudio") => Ok(r),
        other => Err(RpcError::invalid(format!("unknown runtime: {other} (ollama | lmstudio)"))),
    }
}

fn map_err(e: LocalError) -> RpcError {
    match e {
        LocalError::Invalid(m) => RpcError::invalid(m),
        LocalError::Unsupported(m) => RpcError::invalid(m).with_detail_code("UNSUPPORTED"),
        LocalError::Cancelled => RpcError::invalid("cancelled"),
        LocalError::Failed(m) => RpcError::unavailable(m),
    }
}

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    let r = match method {
        "polymind.local.hardware" => hardware(p).await,
        "polymind.local.recommend" => recommend(ctx, p).await,
        "polymind.local.runtimes" => runtimes(ctx, p).await,
        "polymind.local.install" => install(ctx, p).await,
        "polymind.local.start" => start(ctx, p).await,
        "polymind.local.pull" => pull(ctx, p).await,
        "polymind.local.cancel" => cancel(p),
        "polymind.local.delete" => delete(ctx, p).await,
        "polymind.local.models" => models(ctx, p).await,
        "polymind.local.tune" => tune(ctx, p).await,
        "polymind.local.settings" => settings(ctx, p).await,
        _ => return None,
    };
    // Errors the user reads follow the UI language (pm-local and this module word them in English).
    Some(match r {
        Err(mut e) if crate::translate::prefers_turkish(ctx) => {
            e.message = tr_message(&e.message);
            Err(e)
        }
        r => r,
    })
}

/// Turkish forms of the English errors of `pm_local` and of this module (`{}` keeps the variable part).
/// More specific patterns come first: the first match wins.
const TR_MESSAGES: &[(&str, &str)] = &[
    ("invalid model name (example: qwen3.5:9b)", "Geçersiz model adı (örnek: qwen3.5:9b)."),
    ("invalid model name: {}", "Geçersiz model adı: {}"),
    ("cannot reach Ollama at {}", "Ollama'ya ulaşılamıyor: {}"),
    ("cannot reach Ollama: {}", "Ollama'ya ulaşılamıyor: {}"),
    ("Ollama answered {}", "Ollama hata döndürdü: {}"),
    ("download stalled (no data for 300 s)", "İndirme durdu (300 saniye boyunca veri gelmedi)."),
    ("Ollama sent an unreadable answer (a progress line over 1 MB)", "Ollama okunamayan bir yanıt gönderdi (1 MB'tan uzun bir ilerleme satırı)."),
    ("the download ended before Ollama reported success", "İndirme, Ollama başarılı olduğunu bildirmeden sona erdi."),
    ("Ollama at {} runs on another machine; start it there", "{} adresindeki Ollama başka bir bilgisayarda çalışıyor; onu orada başlatın."),
    ("ollama serve exited early ({})", "ollama serve erken kapandı ({})."),
    ("Ollama did not answer within 25 s", "Ollama 25 saniye içinde yanıt vermedi."),
    ("the `lms` CLI is not available: open LM Studio once, then retry", "`lms` komut satırı aracı yok: LM Studio'yu bir kez açın, sonra yeniden deneyin."),
    ("the `lms` CLI is not available; open LM Studio once", "`lms` komut satırı aracı yok; LM Studio'yu bir kez açın."),
    ("lms server start failed: {}", "LM Studio sunucusu başlatılamadı: {}"),
    ("LM Studio's server did not answer", "LM Studio sunucusu yanıt vermedi."),
    ("lms get exited with code {}", "lms get {} çıkış koduyla sona erdi."),
    ("LM Studio models are deleted in the LM Studio app (My Models)", "LM Studio modelleri LM Studio uygulamasında (My Models) silinir."),
    ("this runtime has to be installed manually", "Bu çalışma ortamının elle kurulması gerekiyor."),
    ("unknown install method", "Bilinmeyen kurulum yöntemi."),
    ("winget is not available; use the download page", "winget yok; indirme sayfasını kullanın."),
    ("Homebrew is not installed; use the download page", "Homebrew kurulu değil; indirme sayfasını kullanın."),
    ("On Linux use the official install script from the download page (it needs sudo)", "Linux'ta indirme sayfasındaki resmi kurulum betiğini kullanın (sudo gerekir)."),
    ("Download the installer from the official page", "Yükleyiciyi resmi sayfadan indirin."),
    ("install it manually", "Elle kurun."),
    ("an install is already in progress", "Zaten bir kurulum sürüyor."),
    ("the installer exited with code {}", "Yükleyici {} çıkış koduyla sona erdi."),
    ("numCtx must be between 2048 and 1048576", "Bağlam uzunluğu 2048 ile 1048576 arasında olmalı."),
    ("model not found: {}", "Model bulunamadı: {}"),
    ("unknown runtime: {}", "Bilinmeyen çalışma ortamı: {}"),
    ("unknown runtime", "Bilinmeyen çalışma ortamı."),
    ("cannot start {}", "Başlatılamadı: {}"),
    ("cancelled", "İptal edildi."),
    ("{} is already downloading", "{} zaten indiriliyor."),
    ("{} is already installed", "{} zaten kurulu."),
    ("{} is not installed", "{} kurulu değil."),
    ("{} required", "{} gerekli."),
];

fn tr_message(msg: &str) -> String {
    super::feat_automation::tr_lookup(TR_MESSAGES, msg).unwrap_or_else(|| msg.to_string())
}

// ---------------------------------------------------------------- helpers

/// Base URLs of the runtimes as configured in the router (falls back to the defaults).
async fn endpoints(ctx: &Arc<UiCtx>, p: &Value) -> Endpoints {
    let mut ep = Endpoints::default();
    for s in ctx.deps.router.list_providers().await {
        match (s.config.id.as_str(), s.config.base_url) {
            ("ollama", Some(b)) if b.starts_with("http") => ep.ollama = b,
            ("lmstudio", Some(b)) if b.starts_with("http") => ep.lmstudio = b,
            _ => {}
        }
    }
    // Explicit per-call override (tests, remote runtimes on this machine's network): loopback hosts only.
    for (key, slot) in [("ollamaUrl", &mut ep.ollama), ("lmstudioUrl", &mut ep.lmstudio)] {
        if let Some(u) = p_str(p, key).filter(|u| is_loopback_url(u)) {
            *slot = u.to_string();
        }
    }
    ep
}

fn is_loopback_url(u: &str) -> bool {
    let Some(rest) = u.strip_prefix("http://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // `http://localhost:1@other.host/` reaches `other.host`: user info is never accepted.
    if authority.contains('@') {
        return false;
    }
    // `[::1]:11434` / `[::1]` or `host:port` / `host`; `port` keeps its leading ':' (or is empty)
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some(hp) => hp,
            None => return false,
        },
        None => match authority.find(':') {
            Some(i) => authority.split_at(i),
            None => (authority, ""),
        },
    };
    let port_ok = port.is_empty() || port.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok());
    port_ok && matches!(host.to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "::1")
}

async fn hardware_cached(refresh: bool) -> pm_local::HardwareInfo {
    if !refresh {
        if let Some((t, hw)) = &st().hw {
            if t.elapsed() < HW_TTL {
                return hw.clone();
            }
        }
    }
    let hw = pm_local::detect_hardware(None).await;
    st().hw = Some((Instant::now(), hw.clone()));
    hw
}

fn ts() -> i64 {
    now()
}

fn progress_payload(id: &str, kind: &str, runtime: &str, model: Option<&str>, status: &str, p: Option<&PullProgress>, error: Option<&str>) -> Value {
    let mut v = json!({
        "id": id, "kind": kind, "runtime": runtime, "model": model, "status": status, "ts": ts(),
        "phase": p.map(|p| p.phase.as_str()).unwrap_or(status),
        "message": p.map(|p| p.message.as_str()).unwrap_or(""),
        "percent": p.and_then(|p| p.percent),
        "completed": p.map(|p| p.completed).unwrap_or(0),
        "total": p.map(|p| p.total).unwrap_or(0),
        "speedBps": p.and_then(|p| p.speed_bps),
        "etaSecs": p.and_then(|p| p.eta_secs),
    });
    if let Some(e) = error {
        v["error"] = json!(e);
        v["message"] = json!(e);
    }
    v
}

fn publish(ctx: &UiCtx, mut payload: Value) {
    // The failure text of a job is read on the page: word it in the UI language.
    if let Some(e) = payload.get("error").and_then(Value::as_str).filter(|_| crate::translate::prefers_turkish(ctx)).map(tr_message) {
        payload["error"] = json!(e);
        payload["message"] = json!(e);
    }
    let id = payload["id"].as_str().unwrap_or_default().to_string();
    let status = payload["status"].as_str().unwrap_or_default().to_string();
    {
        let mut s = st();
        if matches!(status.as_str(), "done" | "error" | "cancelled" | "denied") {
            s.jobs.remove(&id);
        } else if let Some(j) = s.jobs.get_mut(&id) {
            j.last = payload.clone();
        }
    }
    ctx.emit_event(EV_PROGRESS, payload);
}

/// Registers a job unless the same work (same kind + runtime, and same model for pulls) is already running.
/// Check and insert happen under one lock, so two quick clicks cannot start the same download twice.
fn register_job(kind: &'static str, runtime: &str, model: Option<&str>) -> Option<(String, CancellationToken)> {
    let mut s = st();
    if s.jobs.values().any(|j| j.kind == kind && j.runtime == runtime && j.model.as_deref() == model) {
        return None;
    }
    let id = format!("{kind}-{}", uuid::Uuid::new_v4().simple());
    let cancel = CancellationToken::new();
    s.jobs.insert(id.clone(), Job { kind, runtime: runtime.into(), model: model.map(String::from), cancel: cancel.clone(), last: Value::Null });
    Some((id, cancel))
}

fn jobs_json() -> Vec<Value> {
    let s = st();
    let mut v: Vec<Value> = s
        .jobs
        .iter()
        .map(|(id, j)| {
            let mut last = if j.last.is_null() { json!({ "status": "running" }) } else { j.last.clone() };
            last["id"] = json!(id);
            last["kind"] = json!(j.kind);
            last["runtime"] = json!(j.runtime);
            last["model"] = json!(j.model);
            last
        })
        .collect();
    v.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    v
}

/// Re-probe the runtimes so the router (and every model picker) sees new / removed local models.
async fn refresh_router(ctx: &Arc<UiCtx>) {
    let _ = ctx.deps.router.detect_local_runtimes().await;
    ctx.emit_event("polymind.accounts.changed", json!({ "scope": "local", "ts": ts() }));
    ctx.emit_event("polymind.accounts.changed", json!({ "scope": "models", "ts": ts() }));
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
}

// ---------------------------------------------------------------- read methods

async fn hardware(p: &Value) -> RpcResult {
    let hw = hardware_cached(p_bool(p, "refresh").unwrap_or(false)).await;
    Ok(json!({ "ts": ts(), "hardware": hw }))
}

async fn recommend(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let hw = hardware_cached(p_bool(p, "refresh").unwrap_or(false)).await;
    let ep = endpoints(ctx, p).await;
    let installed: Vec<String> = pm_local::list_installed(&ep).await.into_iter().map(|m| m.id).collect();
    let opts = pm_local::RecommendOptions { include_uncensored: load_settings(ctx).await.0 };
    let set = pm_local::recommend_with(&hw, p_u64(p, "ctx").map(|c| c.min(u32::MAX as u64) as u32), &installed, &opts);
    let mut v = serde_json::to_value(&set)?;
    v["ts"] = json!(ts());
    v["hardware"] = serde_json::to_value(&hw)?;
    v["showUncensored"] = json!(opts.include_uncensored);
    Ok(v)
}

async fn runtimes(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let ep = endpoints(ctx, p).await;
    let rt = pm_local::detect_runtimes(&ep).await;
    Ok(json!({ "ts": ts(), "runtimes": rt, "jobs": jobs_json() }))
}

async fn models(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let ep = endpoints(ctx, p).await;
    let list = pm_local::list_installed(&ep).await;
    Ok(json!({ "ts": ts(), "models": list, "jobs": jobs_json() }))
}

// ---------------------------------------------------------------- start / cancel / delete

async fn start(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let runtime = runtime_param(p)?;
    let ep = endpoints(ctx, p).await;
    pm_local::start_runtime(runtime, &ep).await.map_err(map_err)?;
    refresh_router(ctx).await;
    let rt = pm_local::detect_runtimes(&ep).await;
    Ok(json!({ "ok": true, "runtime": rt.into_iter().find(|r| r.id == runtime) }))
}

fn cancel(p: &Value) -> RpcResult {
    let id = req_str(p, "id")?;
    let token = st().jobs.get(id).map(|j| j.cancel.clone());
    match token {
        Some(t) => {
            t.cancel();
            Ok(json!({ "id": id, "cancelled": true }))
        }
        None => Ok(json!({ "id": id, "cancelled": false })),
    }
}

async fn delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let runtime = runtime_param(p)?;
    let model = req_str(p, "model")?;
    let ep = endpoints(ctx, p).await;
    pm_local::delete_model(runtime, model, &ep).await.map_err(map_err)?;
    refresh_router(ctx).await;
    Ok(json!({ "ok": true, "runtime": runtime, "model": model }))
}

// ---------------------------------------------------------------- pull

async fn pull(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let runtime = runtime_param(p)?.to_string();
    let model = req_str(p, "model")?.to_string();
    if !pm_local::pull::valid_model_name(&model) {
        return Err(RpcError::invalid("invalid model name (example: qwen3.5:9b)"));
    }
    if st().jobs.values().any(|j| j.kind == "pull" && j.runtime == runtime && j.model.as_deref() == Some(&model)) {
        return Err(RpcError::invalid(format!("{model} is already downloading")));
    }
    let ep = endpoints(ctx, p).await;
    // Fail early with a clear message instead of a stream error.
    let infos = pm_local::detect_runtimes(&ep).await;
    let info = infos.into_iter().find(|r| r.id == runtime).ok_or_else(|| RpcError::invalid("unknown runtime"))?;
    if !info.installed {
        return Err(RpcError::invalid(format!("{} is not installed", info.name)).with_detail_code("RUNTIME_NOT_INSTALLED"));
    }
    if runtime == "ollama" && !info.running {
        pm_local::start_runtime("ollama", &ep).await.map_err(map_err)?;
    }
    let lms_path = if runtime == "lmstudio" {
        Some(info.path.clone().filter(|_| info.cli_ready).ok_or_else(|| RpcError::invalid("the `lms` CLI is not available: open LM Studio once, then retry").with_detail_code("LMS_CLI_MISSING"))?)
    } else {
        None
    };
    let (id, cancel) = register_job("pull", &runtime, Some(&model)).ok_or_else(|| RpcError::invalid(format!("{model} is already downloading")))?;
    let c = ctx.clone();
    let (jid, rt, m) = (id.clone(), runtime.clone(), model.clone());
    tokio::spawn(async move {
        publish(&c, progress_payload(&jid, "pull", &rt, Some(&m), "running", None, None));
        let c2 = c.clone();
        let (j2, r2, m2) = (jid.clone(), rt.clone(), m.clone());
        let last_sent = Arc::new(Mutex::new((Instant::now() - Duration::from_secs(1), -1.0f64, String::new())));
        let on = move |pr: PullProgress| {
            // throttle: at most ~4 events/s, always forward phase changes and whole-percent steps
            let mut l = last_sent.lock().unwrap_or_else(|e| e.into_inner());
            let pct = pr.percent.unwrap_or(-1.0);
            if l.0.elapsed() < Duration::from_millis(250) && pr.phase == l.2 && (pct - l.1).abs() < 1.0 {
                return;
            }
            *l = (Instant::now(), pct, pr.phase.clone());
            publish(&c2, progress_payload(&j2, "pull", &r2, Some(&m2), "running", Some(&pr), None));
        };
        let res = match (rt.as_str(), lms_path) {
            ("lmstudio", Some(path)) => pm_local::lms_get(&path, &m, cancel.clone(), on).await,
            _ => pm_local::ollama_pull(&ep.ollama, &m, cancel.clone(), on).await,
        };
        match res {
            Ok(()) => {
                let done = PullProgress { phase: "done".into(), message: "success".into(), percent: Some(100.0), ..Default::default() };
                publish(&c, progress_payload(&jid, "pull", &rt, Some(&m), "done", Some(&done), None));
                refresh_router(&c).await;
            }
            Err(LocalError::Cancelled) => publish(&c, progress_payload(&jid, "pull", &rt, Some(&m), "cancelled", None, None)),
            Err(e) => publish(&c, progress_payload(&jid, "pull", &rt, Some(&m), "error", None, Some(&e.to_string()))),
        }
    });
    Ok(json!({ "id": id, "runtime": runtime, "model": model }))
}

// ---------------------------------------------------------------- install (approval gated)

async fn install(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let runtime = runtime_param(p)?.to_string();
    let ep = endpoints(ctx, p).await;
    let info = pm_local::detect_runtimes(&ep).await.into_iter().find(|r| r.id == runtime).ok_or_else(|| RpcError::invalid("unknown runtime"))?;
    if info.installed {
        return Err(RpcError::invalid(format!("{} is already installed", info.name)).with_detail_code("ALREADY_INSTALLED"));
    }
    let plan = info.install.clone();
    let Some(command) = plan.command.clone().filter(|_| plan.available) else {
        return Err(RpcError::invalid(plan.reason.clone().unwrap_or_else(|| "install it manually".into()))
            .with_details(json!({ "code": "MANUAL_INSTALL", "reason": "MANUAL_INSTALL", "reasonCode": plan.reason_code, "url": plan.url })));
    };
    let (id, cancel) = register_job("install", &runtime, None).ok_or_else(|| RpcError::invalid("an install is already in progress"))?;
    let approval_id = new_id();
    let c = ctx.clone();
    let (jid, rt, cmd, name, aid) = (id.clone(), runtime.clone(), command.clone(), info.name.clone(), approval_id.clone());
    tokio::spawn(async move {
        publish(&c, progress_payload(&jid, "install", &rt, None, "awaiting_approval", None, None));
        let req = PermissionRequest {
            id: aid.clone(),
            session_id: format!("local:{jid}"),
            run_id: jid.clone(),
            tool: "local_install".into(),
            input: json!({ "action": "install", "runtime": rt, "command": cmd }),
            risk: RiskLevel::Execute,
            summary: cmd.clone(),
            diff: None,
        };
        let gate = c.deps.gate.clone();
        c.deps.hub.emit(AgentEvent::PermissionRequested { request: req.clone() });
        let mut fut = Box::pin({
            let gate = gate.clone();
            async move { gate.request(req).await }
        });
        let decision = tokio::select! {
            d = &mut fut => d,
            _ = cancel.cancelled() => {
                gate.respond(&aid, PermissionDecision::Deny { reason: Some("cancelled".into()) });
                fut.await
            }
            _ = tokio::time::sleep(APPROVAL_TIMEOUT) => {
                gate.respond(&aid, PermissionDecision::Deny { reason: Some("approval timed out".into()) });
                fut.await
            }
        };
        let allowed = !matches!(decision, PermissionDecision::Deny { .. });
        c.deps.hub.emit(AgentEvent::PermissionResolved { request_id: aid.clone(), allowed });
        if !allowed {
            let status = if cancel.is_cancelled() { "cancelled" } else { "denied" };
            publish(&c, progress_payload(&jid, "install", &rt, None, status, None, None));
            return;
        }
        publish(&c, progress_payload(&jid, "install", &rt, None, "running", Some(&PullProgress { phase: "install".into(), message: format!("$ {cmd}"), ..Default::default() }), None));
        let c2 = c.clone();
        let (j2, r2) = (jid.clone(), rt.clone());
        let res = pm_local::run_install(&plan, &cancel, move |line| {
            publish(&c2, progress_payload(&j2, "install", &r2, None, "running", Some(&PullProgress { phase: "install".into(), message: line, ..Default::default() }), None));
        })
        .await;
        match res {
            Ok(0) => {
                let ep = endpoints(&c, &Value::Null).await;
                // The installer may leave the app stopped: start Ollama's server so pulls work right away.
                if rt == "ollama" {
                    let _ = pm_local::start_runtime("ollama", &ep).await;
                }
                publish(&c, progress_payload(&jid, "install", &rt, None, "done", Some(&PullProgress { phase: "done".into(), message: format!("{name} installed"), percent: Some(100.0), ..Default::default() }), None));
                refresh_router(&c).await;
            }
            Ok(code) => publish(&c, progress_payload(&jid, "install", &rt, None, "error", None, Some(&format!("the installer exited with code {code}")))),
            Err(LocalError::Cancelled) => publish(&c, progress_payload(&jid, "install", &rt, None, "cancelled", None, None)),
            Err(e) => publish(&c, progress_payload(&jid, "install", &rt, None, "error", None, Some(&e.to_string()))),
        }
    });
    Ok(json!({ "id": id, "runtime": runtime, "command": command, "approvalId": approval_id, "status": "awaiting_approval" }))
}

// ---------------------------------------------------------------- settings / tune

const KV_SETTINGS: &str = "local/settings";

/// `(showUncensored,)`
async fn load_settings(ctx: &Arc<UiCtx>) -> (bool,) {
    let v = ctx.deps.store.kv_get(KV_SETTINGS).await.ok().flatten().unwrap_or(Value::Null);
    (v.get("showUncensored").and_then(Value::as_bool).unwrap_or(false),)
}

async fn settings(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    if let Some(b) = p_bool(p, "showUncensored") {
        ctx.deps.store.kv_set(KV_SETTINGS, &json!({ "showUncensored": b })).await?;
    }
    let (show,) = load_settings(ctx).await;
    Ok(json!({ "showUncensored": show }))
}

async fn tune(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let model = req_str(p, "model")?;
    let num_ctx = p_u64(p, "numCtx").ok_or_else(|| RpcError::invalid("numCtx required"))?.min(u32::MAX as u64) as u32;
    let ep = endpoints(ctx, p).await;
    let name = pm_local::tune::ollama_create_tuned(&ep.ollama, model, p_str(p, "name"), num_ctx, None).await.map_err(map_err)?;
    refresh_router(ctx).await;
    Ok(json!({ "ok": true, "name": name, "from": model, "numCtx": num_ctx, "modelfile": pm_local::tune::build_modelfile(model, num_ctx, None) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_urls_only() {
        for ok in ["http://localhost:11434", "http://127.0.0.1:1234/v1", "http://[::1]:11434", "http://LOCALHOST", "http://[::1]/api"] {
            assert!(is_loopback_url(ok), "{ok}");
        }
        for bad in [
            "https://localhost:11434",
            "http://localhost:1@evil.example/",
            "http://localhost@evil.example",
            "http://127.0.0.1.evil.example",
            "http://evil.example/localhost",
            "http://[::1",
            "http://localhost:99999",
            "http://localhost:",
            "http://10.0.0.5:11434",
        ] {
            assert!(!is_loopback_url(bad), "{bad}");
        }
    }

    #[test]
    fn local_errors_have_turkish_forms() {
        assert_eq!(tr_message("Ollama did not answer within 25 s"), "Ollama 25 saniye içinde yanıt vermedi.");
        assert_eq!(tr_message("download stalled (no data for 300 s)"), "İndirme durdu (300 saniye boyunca veri gelmedi).");
        assert_eq!(tr_message("lms get exited with code 3"), "lms get 3 çıkış koduyla sona erdi.");
        assert_eq!(tr_message("Ollama at 10.0.0.5:11434 runs on another machine; start it there"), "10.0.0.5:11434 adresindeki Ollama başka bir bilgisayarda çalışıyor; onu orada başlatın.");
        assert_eq!(tr_message("invalid model name (example: qwen3.5:9b)"), "Geçersiz model adı (örnek: qwen3.5:9b).");
        assert_eq!(tr_message("invalid model name: a b"), "Geçersiz model adı: a b");
        assert_eq!(tr_message("qwen3:8b is already downloading"), "qwen3:8b zaten indiriliyor.");
        assert_eq!(tr_message("LM Studio is not installed"), "LM Studio kurulu değil.");
        assert_eq!(tr_message("unknown runtime: x (ollama | lmstudio)"), "Bilinmeyen çalışma ortamı: x (ollama | lmstudio)");
        assert_eq!(tr_message("unknown runtime"), "Bilinmeyen çalışma ortamı.");
        assert_eq!(tr_message("runtime required"), "runtime gerekli.");
        assert_eq!(tr_message("cannot reach Ollama at http://127.0.0.1:11434: connection refused"), "Ollama'ya ulaşılamıyor: http://127.0.0.1:11434: connection refused");
        // unknown text (for example a model's own error from lms) stays as it is
        assert_eq!(tr_message("Model ghost/xyz was not found in the catalog"), "Model ghost/xyz was not found in the catalog");
    }

    #[test]
    fn the_same_job_cannot_be_registered_twice() {
        let rt = "ollama";
        let model = format!("test-model-{}", uuid::Uuid::new_v4().simple());
        let (id, _) = register_job("pull", rt, Some(&model)).expect("first registration");
        assert!(register_job("pull", rt, Some(&model)).is_none());
        // another model of the same runtime is fine
        let other = format!("{model}-b");
        let (id2, _) = register_job("pull", rt, Some(&other)).expect("other model");
        st().jobs.remove(&id);
        st().jobs.remove(&id2);
        assert!(register_job("pull", rt, Some(&model)).map(|(i, _)| st().jobs.remove(&i)).is_some());
    }
}
