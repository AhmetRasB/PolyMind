//! Polymind "dashboard / systems / secrets / worktrees / templates" screens: RPC adapter between the OpenClaw-protocol UI
//! and the Polymind backend. Owned by one feature; other code only calls `dispatch` / `METHODS` from `methods/mod.rs`.
//!
//! * `polymind.dashboard.overview`: recent sessions, running runs, provider health, today's token totals (no costs),
//!   council and studio activity.
//! * `polymind.system.info`: versions, data folder, database size, MCP servers, CLI agents, local model services, updater.
//! * `polymind.secrets.{list,set,remove,test}`: NAMES and status of stored API keys; values never leave the keychain.
//!   Writes go through the same router path as the accounts page (`polymind.keys.*`).
//! * `worktrees.{list,branches,create,remove,prune}` and `projects.checkoutOptions`: real `git worktree` over the `git` CLI.
//! * `polymind.templates.{list,save,delete,used,export,import}`: reusable prompt / agent presets kept in the kv store.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use pm_types::*;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::convert::{parse_target, target_to_ref};
use crate::ctx::UiCtx;
use crate::wire::*;

/// Methods this module answers (advertised in the hello frame).
pub const METHODS: &[&str] = &[
    "polymind.dashboard.overview",
    "polymind.system.info",
    "polymind.secrets.list",
    "polymind.secrets.set",
    "polymind.secrets.remove",
    "polymind.secrets.test",
    "worktrees.list",
    "worktrees.branches",
    "worktrees.create",
    "worktrees.remove",
    "worktrees.prune",
    "projects.checkoutOptions",
    "polymind.templates.list",
    "polymind.templates.save",
    "polymind.templates.delete",
    "polymind.templates.used",
    "polymind.templates.export",
    "polymind.templates.import",
];

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "polymind.dashboard.overview" => dashboard(ctx, p).await,
        "polymind.system.info" => system_info(ctx).await,
        "polymind.secrets.list" => secrets_list(ctx).await,
        "polymind.secrets.set" => secrets_set(ctx, p).await,
        "polymind.secrets.remove" => secrets_remove(ctx, p).await,
        "polymind.secrets.test" => secrets_test(ctx, p).await,
        "worktrees.list" => worktrees_list(ctx, p).await,
        "worktrees.branches" => worktrees_branches(ctx, p).await,
        "worktrees.create" => worktrees_create(ctx, p).await,
        "worktrees.remove" => worktrees_remove(ctx, p).await,
        "worktrees.prune" => worktrees_prune(ctx, p).await,
        "projects.checkoutOptions" => checkout_options(ctx, p).await,
        "polymind.templates.list" => templates_list(ctx).await,
        "polymind.templates.save" => templates_save(ctx, p).await,
        "polymind.templates.delete" => templates_delete(ctx, p).await,
        "polymind.templates.used" => templates_used(ctx, p).await,
        "polymind.templates.export" => templates_export(ctx, p).await,
        "polymind.templates.import" => templates_import(ctx, p).await,
        _ => return None,
    })
}

fn req_str<'a>(p: &'a Value, k: &str) -> Result<&'a str, RpcError> {
    p_str(p, k).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| RpcError::invalid(format!("{k} required")))
}

fn clip(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        format!("{t}…")
    } else {
        t
    }
}

fn hex16(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn ms_of(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

// =============================================================== dashboard

async fn dashboard(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let store = &ctx.deps.store;
    let agents = ctx.load_agents().await;
    let now_ms_v = now();
    let since = p.get("sinceMs").and_then(Value::as_i64).filter(|s| *s > 0 && *s <= now_ms_v).unwrap_or(now_ms_v - now_ms_v.rem_euclid(86_400_000));

    // sessions
    let all = store.list_sessions(None, false).await.unwrap_or_default();
    let mut shown: Vec<&SessionMeta> = all.iter().filter(|m| m.kind != SessionKind::SubAgent).collect();
    shown.sort_by_key(|m| std::cmp::Reverse(m.updated_at));
    let recent: Vec<Value> = shown
        .iter()
        .take(8)
        .map(|m| {
            let (provider, model) = target_to_ref(&m.target);
            json!({
                "key": ctx.key_of(m, &agents),
                "title": m.title,
                "updatedAt": m.updated_at,
                "provider": provider,
                "model": model,
                "totalTokens": m.total_tokens,
                "running": !ctx.active_runs_of(&m.id).is_empty(),
                "projectId": m.project_id,
            })
        })
        .collect();

    // running runs
    let titles: HashMap<&str, &SessionMeta> = all.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut running = Vec::new();
    for (run_id, session_id) in ctx.deps.engine.active_runs() {
        let meta = titles.get(session_id.as_str());
        running.push(json!({
            "runId": run_id,
            "sessionKey": meta.map(|m| ctx.key_of(m, &agents)),
            "title": meta.map(|m| m.title.clone()),
        }));
    }

    // providers and keys
    let providers = ctx.deps.router.list_providers().await;
    let usable_provider = |s: &ProviderStatus| s.enabled && !matches!(s.health, ProviderHealth::NoKey | ProviderHealth::NotInstalled | ProviderHealth::AuthError);
    let enabled_ids: HashSet<&str> = providers.iter().filter(|s| usable_provider(s)).map(|s| s.config.id.as_str()).collect();
    let free_models = ctx.deps.router.list_models().await.iter().filter(|m| m.free && enabled_ids.contains(m.provider.as_str())).count();
    let key_count: usize = providers.iter().map(|s| s.keys.len()).sum();
    let mut prov_rows: Vec<Value> = providers
        .iter()
        .filter(|s| s.enabled || !s.keys.is_empty())
        .map(|s| {
            json!({
                "id": s.config.id,
                "name": s.config.display_name,
                "tier": serde_json::to_value(s.config.tier).unwrap_or(Value::Null),
                "health": serde_json::to_value(s.health).unwrap_or(Value::Null),
                "enabled": s.enabled,
                "keyCount": s.keys.len(),
                "models": s.model_count,
                "requestsToday": s.requests_today,
                "tokensToday": s.tokens_today,
                "lastError": s.last_error.as_deref().map(|e| clip(e, 160)),
            })
        })
        .collect();
    prov_rows.truncate(16);
    let healthy = providers.iter().filter(|s| s.enabled && s.health == ProviderHealth::Ok).count();
    let attention = providers
        .iter()
        .filter(|s| s.enabled && matches!(s.health, ProviderHealth::AuthError | ProviderHealth::Down | ProviderHealth::RateLimited))
        .count();

    // today (tokens and counts only)
    let usage = store.usage_summary(&UsageQuery { since: Some(since), ..Default::default() }).await.unwrap_or_default();

    // council
    let history_dir = ctx
        .deps
        .extras
        .council_history_dir
        .clone()
        .or_else(|| ctx.cfg.data_dir.as_ref().map(|d| d.join("council-history")));
    let council: Vec<Value> = match &history_dir {
        Some(dir) => pm_council::list_history(dir, None)
            .await
            .into_iter()
            .take(4)
            .map(|h| json!({ "id": h.file_name, "title": h.title, "status": h.status, "project": h.project, "timestamp": h.timestamp, "rounds": h.rounds }))
            .collect(),
        None => vec![],
    };

    // studio
    let studio: Vec<Value> = match &ctx.deps.extras.media {
        Some(m) => m
            .list_jobs(4)
            .await
            .into_iter()
            .map(|j| {
                json!({
                    "id": j.id,
                    "kind": serde_json::to_value(j.kind).unwrap_or(Value::Null),
                    "status": serde_json::to_value(j.status).unwrap_or(Value::Null),
                    "prompt": clip(&j.prompt, 120),
                    "model": j.model.to_string(),
                    "createdAt": j.created_at,
                    "assets": j.assets.len(),
                })
            })
            .collect(),
        None => vec![],
    };

    let projects = store.list_projects().await.unwrap_or_default();
    let mcp = ctx.deps.mcp.list().await;
    Ok(json!({
        "ts": now_ms_v,
        "sinceMs": since,
        "sessions": { "total": shown.len(), "recent": recent },
        "running": running,
        "providers": {
            "enabled": providers.iter().filter(|s| s.enabled).count(),
            "healthy": healthy,
            "attention": attention,
            "keys": key_count,
            "freeModels": free_models,
            "rows": prov_rows,
        },
        "today": {
            "requests": usage.total.requests,
            "errors": usage.total.errors,
            "inputTokens": usage.total.input_tokens,
            "outputTokens": usage.total.output_tokens,
        },
        "council": council,
        "studio": studio,
        "projects": projects.len(),
        "mcp": { "enabled": mcp.iter().filter(|s| s.config.enabled).count(), "running": mcp.iter().filter(|s| s.state == McpServerState::Running).count() },
    }))
}

// =============================================================== systems

fn dir_stats(root: &Path) -> (u64, bool) {
    // Bounded walk: the data folder holds a database, caches and generated media; never follow links.
    let mut total = 0u64;
    let mut seen = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 50_000 {
                return (total, true);
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if let Ok(md) = e.metadata() {
                total += md.len();
            }
        }
    }
    (total, false)
}

async fn local_endpoints(ctx: &Arc<UiCtx>) -> pm_local::Endpoints {
    let mut ep = pm_local::Endpoints::default();
    for s in ctx.deps.router.list_providers().await {
        match (s.config.id.as_str(), s.config.base_url) {
            ("ollama", Some(b)) if b.starts_with("http") => ep.ollama = b,
            ("lmstudio", Some(b)) if b.starts_with("http") => ep.lmstudio = b,
            _ => {}
        }
    }
    ep
}

async fn system_info(ctx: &Arc<UiCtx>) -> RpcResult {
    let data_dir = ctx.cfg.data_dir.clone();
    let files = async {
        let Some(dir) = data_dir.clone() else { return Value::Null };
        tokio::task::spawn_blocking(move || {
            let size = |n: &str| std::fs::metadata(dir.join(n)).map(|m| m.len()).unwrap_or(0);
            let db = size("polymind.db") + size("polymind.db-wal") + size("polymind.db-shm");
            let knowledge = size("knowledge.db") + size("knowledge.db-wal") + size("knowledge.db-shm");
            let (total, truncated) = dir_stats(&dir);
            json!({ "path": dir.display().to_string(), "exists": dir.is_dir(), "dbBytes": db, "knowledgeBytes": knowledge, "totalBytes": total, "totalTruncated": truncated })
        })
        .await
        .unwrap_or(Value::Null)
    };
    let mcp = async {
        let list = ctx.deps.mcp.list().await;
        json!({
            "servers": list.iter().map(|s| json!({
                "name": s.config.name,
                "enabled": s.config.enabled,
                "state": serde_json::to_value(s.state).unwrap_or(Value::Null),
                "toolCount": s.tools.len(),
                "error": s.error.as_deref().map(|e| clip(e, 200)),
            })).collect::<Vec<_>>(),
        })
    };
    let clis = async {
        match super::polymind_accounts::dispatch(ctx, "polymind.cli.detect", &json!({})).await {
            Some(Ok(v)) => v.get("clis").cloned().unwrap_or(json!([])),
            _ => json!([]),
        }
    };
    let local = async {
        let ep = local_endpoints(ctx).await;
        match tokio::time::timeout(Duration::from_secs(12), pm_local::detect_runtimes(&ep)).await {
            Ok(rt) => json!({ "runtimes": rt.iter().map(|r| json!({
                "id": r.id, "name": r.name, "installed": r.installed, "running": r.running,
                "version": r.version, "modelCount": r.model_count, "baseUrl": r.base_url, "path": r.path,
            })).collect::<Vec<_>>() }),
            Err(_) => json!({ "runtimes": [], "error": "timeout" }),
        }
    };
    let hardware = async {
        match tokio::time::timeout(Duration::from_secs(10), pm_local::detect_hardware(None)).await {
            Ok(hw) => serde_json::to_value(&hw).ok().map(|v| {
                json!({
                    "cpu": v["cpu"]["brand"], "cores": v["cpu"]["logicalCores"], "ramMb": v["ram"]["totalMb"], "ramFreeMb": v["ram"]["freeMb"],
                    "gpus": v["gpus"].as_array().map(|g| g.iter().map(|x| x["name"].clone()).collect::<Vec<_>>()).unwrap_or_default(),
                    "diskFreeGb": v["disk"]["freeGb"], "diskTotalGb": v["disk"]["totalGb"],
                })
            }),
            Err(_) => None,
        }
    };
    let (data, mcp, clis, local, hardware) = tokio::join!(files, mcp, clis, local, hardware);
    let gateway = ctx.deps.gateway.is_some();
    Ok(json!({
        "ts": now(),
        "app": {
            "name": ctx.cfg.assistant_name,
            "version": ctx.cfg.server_version,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "uptimeMs": ctx.started.elapsed().as_millis() as u64,
            "activeRuns": ctx.deps.engine.active_runs().len(),
            "connections": ctx.conns.load(std::sync::atomic::Ordering::Relaxed),
            "channelGateway": gateway,
        },
        "data": data,
        "hardware": hardware,
        "mcp": mcp,
        "clis": clis,
        "local": local,
        "updater": { "supported": ctx.deps.extras.updater.is_some() },
    }))
}

// =============================================================== secrets

const KV_SECRET_AT: &str = "polymind/secrets/updated/";

fn secret_at_key(provider: &str, label: &str) -> String {
    format!("{KV_SECRET_AT}{provider}/{label}")
}

async fn secrets_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let providers = ctx.deps.router.list_providers().await;
    let stamps: HashMap<String, i64> = ctx
        .deps
        .store
        .kv_list(KV_SECRET_AT)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(KV_SECRET_AT)?.to_string(), v.as_i64()?)))
        .collect();
    let t = now();
    let mut rows = Vec::new();
    for s in &providers {
        let c = &s.config;
        if c.auth != AuthMethod::ApiKey && s.keys.is_empty() {
            continue;
        }
        let mut keys = s.keys.clone();
        keys.sort_by_key(|k| k.priority);
        rows.push(json!({
            "provider": c.id,
            "providerName": c.display_name,
            "tier": serde_json::to_value(c.tier).unwrap_or(Value::Null),
            "custom": !c.builtin,
            "enabled": s.enabled,
            "health": serde_json::to_value(s.health).unwrap_or(Value::Null),
            "envVar": c.api_key_env,
            "signupUrl": c.signup_url,
            "status": if keys.is_empty() { "notSet" } else { "set" },
            "keys": keys.iter().map(|k| {
                let status = if !k.enabled { "disabled" } else if k.cooldown_until.is_some_and(|u| u > t) { "cooldown" } else if k.last_error.is_some() { "error" } else { "ok" };
                json!({
                    "label": k.label,
                    "fromEnv": k.label == "env",
                    "enabled": k.enabled,
                    "priority": k.priority,
                    "status": status,
                    "cooldownUntil": k.cooldown_until,
                    "lastError": k.last_error.as_deref().map(|e| clip(e, 200)),
                    "updatedAt": stamps.get(&format!("{}/{}", c.id, k.label)),
                })
            }).collect::<Vec<_>>(),
        }));
    }
    Ok(json!({ "ts": t, "providers": rows }))
}

async fn secrets_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = req_str(p, "provider")?.to_string();
    let r = super::polymind_accounts::dispatch(ctx, "polymind.keys.add", p).await.unwrap_or_else(|| Err(RpcError::unavailable("keys are not available")))?;
    let label = r["key"]["label"].as_str().unwrap_or("key-1").to_string();
    let _ = ctx.deps.store.kv_set(&secret_at_key(&provider, &label), &json!(now())).await;
    // The reply never carries any part of the value.
    Ok(json!({ "provider": provider, "label": label, "set": true }))
}

async fn secrets_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = req_str(p, "provider")?.to_string();
    let label = req_str(p, "label")?.to_string();
    super::polymind_accounts::dispatch(ctx, "polymind.keys.remove", p).await.unwrap_or_else(|| Err(RpcError::unavailable("keys are not available")))?;
    let _ = ctx.deps.store.kv_delete(&secret_at_key(&provider, &label)).await;
    Ok(json!({ "provider": provider, "label": label, "removed": true }))
}

async fn secrets_test(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let r = super::polymind_accounts::dispatch(ctx, "polymind.providers.test", p).await.unwrap_or_else(|| Err(RpcError::unavailable("tests are not available")))?;
    Ok(json!({
        "ok": r["ok"],
        "latencyMs": r["latencyMs"],
        "error": r["error"].as_str().map(|e| clip(e, 240)),
        "health": r["provider"]["health"],
    }))
}

// =============================================================== git helpers

#[derive(Debug)]
enum GitErr {
    Missing,
    Failed(String),
}

impl GitErr {
    fn text(&self) -> String {
        match self {
            GitErr::Missing => "git is not installed or not on the PATH".into(),
            GitErr::Failed(s) => s.clone(),
        }
    }
}

async fn git(dir: &Path, args: &[&str]) -> Result<String, GitErr> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    match tokio::time::timeout(Duration::from_secs(40), cmd.output()).await {
        Err(_) => Err(GitErr::Failed("git took too long".into())),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Err(GitErr::Missing),
        Ok(Err(e)) => Err(GitErr::Failed(e.to_string())),
        Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
        Ok(Ok(o)) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
            Err(GitErr::Failed(if err.is_empty() { out } else { clip(&err, 600) }))
        }
    }
}

enum RepoState {
    Git(PathBuf),
    NotGit,
    Unavailable(String),
}

async fn repo_state(path: &Path) -> RepoState {
    if !path.is_dir() {
        return RepoState::Unavailable("The folder does not exist any more.".into());
    }
    match git(path, &["rev-parse", "--show-toplevel"]).await {
        Ok(out) => {
            let root = out.trim();
            if root.is_empty() {
                RepoState::NotGit
            } else {
                RepoState::Git(PathBuf::from(root))
            }
        }
        Err(GitErr::Missing) => RepoState::Unavailable(GitErr::Missing.text()),
        Err(GitErr::Failed(m)) if m.to_ascii_lowercase().contains("not a git repository") => RepoState::NotGit,
        Err(e) => RepoState::Unavailable(e.text()),
    }
}

fn norm_path(p: &str) -> String {
    let s = p.replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) || cfg!(target_os = "macos") {
        s.to_lowercase()
    } else {
        s
    }
}

fn same_path(a: &str, b: &str) -> bool {
    norm_path(a) == norm_path(b)
}

struct RawWorktree {
    path: String,
    head: String,
    branch: Option<String>,
    detached: bool,
    bare: bool,
    locked: Option<String>,
    prunable: Option<String>,
}

fn parse_worktrees(out: &str) -> Vec<RawWorktree> {
    let mut v: Vec<RawWorktree> = Vec::new();
    for line in out.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            v.push(RawWorktree { path: path.to_string(), head: String::new(), branch: None, detached: false, bare: false, locked: None, prunable: None });
            continue;
        }
        let Some(cur) = v.last_mut() else { continue };
        if let Some(h) = line.strip_prefix("HEAD ") {
            cur.head = h.to_string();
        } else if let Some(b) = line.strip_prefix("branch ") {
            cur.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if line == "detached" {
            cur.detached = true;
        } else if line == "bare" {
            cur.bare = true;
        } else if line == "locked" || line.starts_with("locked ") {
            cur.locked = Some(line.strip_prefix("locked").unwrap_or("").trim().to_string());
        } else if line == "prunable" || line.starts_with("prunable ") {
            cur.prunable = Some(line.strip_prefix("prunable").unwrap_or("").trim().to_string());
        }
    }
    v
}

async fn raw_worktrees(root: &Path) -> Result<Vec<RawWorktree>, GitErr> {
    Ok(parse_worktrees(&git(root, &["worktree", "list", "--porcelain"]).await?))
}

fn not_git_error(msg: &str) -> RpcError {
    RpcError::invalid(msg.to_string()).with_detail_code("NOT_GIT")
}

fn git_error(e: GitErr) -> RpcError {
    match e {
        GitErr::Missing => RpcError::invalid(e.text()).with_detail_code("GIT_MISSING"),
        GitErr::Failed(m) => RpcError::invalid(m),
    }
}

async fn project_path(ctx: &Arc<UiCtx>, p: &Value) -> Result<(Option<Project>, PathBuf), RpcError> {
    if let Some(id) = p_str(p, "projectId") {
        let proj = ctx.deps.store.list_projects().await?.into_iter().find(|x| x.id == id).ok_or_else(|| RpcError::invalid(format!("unknown project: {id}")))?;
        let path = proj.path.clone();
        return Ok((Some(proj), path));
    }
    if let Some(r) = p_str(p, "repoRoot").filter(|r| !r.trim().is_empty()) {
        return Ok((None, PathBuf::from(r)));
    }
    Err(RpcError::invalid("projectId required"))
}

/// A registered project's git root, or a clear error for folders that are not git repositories.
async fn project_repo(ctx: &Arc<UiCtx>, p: &Value) -> Result<(Option<Project>, PathBuf), RpcError> {
    let (proj, path) = project_path(ctx, p).await?;
    match repo_state(&path).await {
        RepoState::Git(root) => Ok((proj, root)),
        RepoState::NotGit => Err(not_git_error("This folder is not a git repository, so it has no worktrees. Run `git init` in it first.")),
        RepoState::Unavailable(m) => Err(RpcError::invalid(m).with_detail_code("GIT_UNAVAILABLE")),
    }
}

async fn checkout_options(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let worktree = match project_path(ctx, p).await {
        Ok((_, path)) => matches!(repo_state(&path).await, RepoState::Git(_)),
        Err(_) => false,
    };
    Ok(json!({ "current": true, "worktree": worktree }))
}

fn valid_dir_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

async fn valid_branch_name(root: &Path, name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && !name.starts_with('-') && git(root, &["check-ref-format", "--branch", name]).await.is_ok()
}

// =============================================================== worktrees

async fn worktree_rows(ctx: &Arc<UiCtx>, root: &Path, project: Option<&Project>, sessions: &[SessionMeta], agents: &[AgentProfile]) -> Result<Vec<Value>, GitErr> {
    let raw = raw_worktrees(root).await?;
    let root_s = root.display().to_string();
    let fp = hex16(&norm_path(&root_s));
    // Which worktree does a session belong to: the one with the longest matching path.
    let mut owners: HashMap<usize, Vec<Value>> = HashMap::new();
    for m in sessions.iter().filter(|m| m.kind != SessionKind::SubAgent) {
        let Some(cwd) = m.cwd.as_ref().map(|c| norm_path(&c.display().to_string())) else { continue };
        let best = raw
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                let wp = norm_path(&w.path);
                cwd == wp || cwd.starts_with(&format!("{wp}/"))
            })
            .max_by_key(|(_, w)| w.path.len());
        if let Some((i, _)) = best {
            owners.entry(i).or_default().push(json!({
                "key": ctx.key_of(m, agents),
                "title": m.title,
                "updatedAt": m.updated_at,
                "running": !ctx.active_runs_of(&m.id).is_empty(),
            }));
        }
    }
    let futs = raw.iter().map(|w| async move {
        let wp = PathBuf::from(&w.path);
        if !wp.is_dir() {
            return (None, None);
        }
        let dirty = git(&wp, &["status", "--porcelain"]).await.ok().map(|s| s.lines().count());
        let subject = git(&wp, &["log", "-1", "--format=%s"]).await.ok().map(|s| clip(s.trim(), 120));
        (dirty, subject)
    });
    let extra = futures::future::join_all(futs).await;
    let mut rows = Vec::new();
    for (i, w) in raw.iter().enumerate() {
        if w.bare {
            continue;
        }
        let is_main = i == 0;
        let md = std::fs::metadata(&w.path).ok();
        let created = md.as_ref().and_then(|m| m.created().ok()).map(ms_of).unwrap_or(0);
        let modified = md.as_ref().and_then(|m| m.modified().ok()).map(ms_of).unwrap_or(created);
        let name = Path::new(&w.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| w.path.clone());
        let mut s = owners.remove(&i).unwrap_or_default();
        s.sort_by_key(|v| std::cmp::Reverse(v["updatedAt"].as_i64().unwrap_or(0)));
        rows.push(json!({
            "id": hex16(&format!("{fp}:{}", norm_path(&w.path))),
            "name": name,
            "repoFingerprint": fp,
            "repoRoot": root_s,
            "path": w.path,
            "branch": w.branch.clone().unwrap_or_else(|| if w.detached { "(detached)".into() } else { "(none)".into() }),
            "detached": w.detached,
            "baseRef": "HEAD",
            "ownerKind": "manual",
            "createdAt": created,
            "lastActiveAt": modified,
            "head": w.head.chars().take(8).collect::<String>(),
            "headSubject": extra[i].1,
            "isMain": is_main,
            "missing": !Path::new(&w.path).is_dir(),
            "locked": w.locked.is_some(),
            "lockReason": w.locked.clone().filter(|r| !r.is_empty()),
            "prunable": w.prunable.is_some(),
            "dirtyCount": extra[i].0,
            "projectId": project.map(|p| p.id.clone()),
            "projectName": project.map(|p| p.name.clone()),
            "sessions": s,
        }));
    }
    Ok(rows)
}

async fn worktrees_list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let store = &ctx.deps.store;
    let mut projects = store.list_projects().await?;
    if let Some(id) = p_str(p, "projectId") {
        projects.retain(|x| x.id == id);
    }
    let sessions = store.list_sessions(None, false).await.unwrap_or_default();
    let agents = ctx.load_agents().await;
    let mut seen: Vec<String> = Vec::new();
    let mut worktrees: Vec<Value> = Vec::new();
    let mut out_projects: Vec<Value> = Vec::new();
    let mut git_ok = true;
    for proj in &projects {
        let st = repo_state(&proj.path).await;
        match st {
            RepoState::Git(root) => {
                let root_s = root.display().to_string();
                let dup = seen.iter().any(|s| same_path(s, &root_s));
                let mut count = 0;
                let mut branch = Value::Null;
                if !dup {
                    seen.push(root_s.clone());
                    match worktree_rows(ctx, &root, Some(proj), &sessions, &agents).await {
                        Ok(rows) => {
                            count = rows.len();
                            branch = rows.first().map(|r| r["branch"].clone()).unwrap_or(Value::Null);
                            worktrees.extend(rows);
                        }
                        Err(e) => {
                            out_projects.push(json!({ "id": proj.id, "name": proj.name, "path": proj.path.display().to_string(), "status": "unavailable", "message": e.text() }));
                            continue;
                        }
                    }
                }
                out_projects.push(json!({
                    "id": proj.id, "name": proj.name, "path": proj.path.display().to_string(), "repoRoot": root_s,
                    "status": "git", "worktreeCount": count, "branch": branch, "sharedWith": dup,
                }));
            }
            RepoState::NotGit => out_projects.push(json!({
                "id": proj.id, "name": proj.name, "path": proj.path.display().to_string(), "status": "not_git",
                // A code, not a sentence: the page words it in the language of the UI.
                "code": "not_git",
            })),
            RepoState::Unavailable(m) => {
                if m == GitErr::Missing.text() {
                    git_ok = false;
                }
                let code = if m == GitErr::Missing.text() { "git_missing" } else { "git_failed" };
                out_projects.push(json!({ "id": proj.id, "name": proj.name, "path": proj.path.display().to_string(), "status": "unavailable", "code": code, "message": m }));
            }
        }
    }
    Ok(json!({ "worktrees": worktrees, "projects": out_projects, "gitAvailable": git_ok }))
}

async fn worktrees_branches(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (_, path) = match project_path(ctx, p).await {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let root = match repo_state(&path).await {
        RepoState::Git(r) => r,
        RepoState::NotGit => return Ok(json!({ "branches": [], "repositoryStatus": "not_git", "branchesUnavailable": true })),
        RepoState::Unavailable(m) => return Ok(json!({ "branches": [], "repositoryStatus": "unavailable", "branchesUnavailable": true, "message": m })),
    };
    let refs = git(&root, &["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes"]).await.map_err(git_error)?;
    let used: HashMap<String, String> = raw_worktrees(&root)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|w| w.branch.map(|b| (b, w.path)))
        .collect();
    let mut branches = Vec::new();
    for r in refs.lines() {
        if let Some(n) = r.strip_prefix("refs/heads/") {
            branches.push(json!({ "name": n, "kind": "local", "checkedOutAt": used.get(n) }));
        } else if let Some(n) = r.strip_prefix("refs/remotes/") {
            if !n.ends_with("/HEAD") {
                branches.push(json!({ "name": n, "kind": "remote" }));
            }
        }
    }
    let head = git(&root, &["symbolic-ref", "--short", "-q", "HEAD"]).await.ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut default = git(&root, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"])
        .await
        .ok()
        .map(|s| s.trim().trim_start_matches("origin/").to_string())
        .filter(|s| !s.is_empty());
    if default.is_none() {
        default = ["main", "master"].iter().find(|n| branches.iter().any(|b| b["name"] == **n && b["kind"] == "local")).map(|s| s.to_string());
    }
    let mut out = json!({ "branches": branches, "repositoryStatus": "git", "requiresWorktree": false, "repoRoot": root.display().to_string() });
    if let Some(h) = head {
        out["headBranch"] = json!(h);
    }
    if let Some(d) = default {
        out["defaultBranch"] = json!(d);
    }
    Ok(out)
}

async fn worktrees_create(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (proj, root) = project_repo(ctx, p).await?;
    let name = req_str(p, "name")?;
    if !valid_dir_name(name) {
        return Err(RpcError::invalid("The folder name may only use letters, digits, '-', '_' and '.' (max 64) and must not start with a dot."));
    }
    let existing = p_str(p, "branch").map(str::trim).filter(|b| !b.is_empty());
    let new_branch = p_str(p, "newBranch").map(str::trim).filter(|b| !b.is_empty());
    let base = p_str(p, "baseRef").map(str::trim).filter(|b| !b.is_empty()).unwrap_or("HEAD");
    if existing.is_some() == new_branch.is_some() {
        return Err(RpcError::invalid("Pick either an existing branch to check out or a new branch name."));
    }
    let path: PathBuf = match p_str(p, "path").map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            let c = PathBuf::from(custom);
            if !c.is_absolute() {
                return Err(RpcError::invalid("The worktree folder must be an absolute path."));
            }
            c
        }
        None => {
            let repo_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
            let parent = root.parent().ok_or_else(|| RpcError::invalid("The repository has no parent folder to put worktrees in."))?;
            parent.join(format!("{repo_name}-worktrees")).join(name)
        }
    };
    if path.exists() && std::fs::read_dir(&path).map(|mut d| d.next().is_some()).unwrap_or(true) {
        return Err(RpcError::invalid(format!("{} already exists and is not empty.", path.display())));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| RpcError::invalid(format!("Cannot create {}: {e}", parent.display())))?;
    }
    let path_s = path.display().to_string();
    let used: Vec<RawWorktree> = raw_worktrees(&root).await.map_err(git_error)?;
    if let Some(b) = existing {
        if !valid_branch_name(&root, b).await && !b.contains('/') {
            return Err(RpcError::invalid(format!("'{b}' is not a valid branch name.")));
        }
        if let Some(w) = used.iter().find(|w| w.branch.as_deref() == Some(b)) {
            return Err(RpcError::invalid(format!("Branch '{b}' is already checked out in {}. Pick another branch or create a new one.", w.path)));
        }
        let is_local = git(&root, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{b}")]).await.is_ok();
        if is_local {
            git(&root, &["worktree", "add", "--", &path_s, b]).await.map_err(git_error)?;
        } else {
            // remote branch "origin/x": make a local tracking branch "x"
            let local = b.split_once('/').map(|(_, rest)| rest).unwrap_or(b);
            if !valid_branch_name(&root, local).await {
                return Err(RpcError::invalid(format!("'{b}' is not a known branch.")));
            }
            git(&root, &["worktree", "add", "--track", "-b", local, "--", &path_s, b]).await.map_err(git_error)?;
        }
    } else if let Some(nb) = new_branch {
        if !valid_branch_name(&root, nb).await {
            return Err(RpcError::invalid(format!("'{nb}' is not a valid branch name. Use letters, digits, '-', '_', '.' and '/', without spaces.")));
        }
        if base.starts_with('-') || git(&root, &["rev-parse", "--verify", "--quiet", &format!("{base}^{{commit}}")]).await.is_err() {
            return Err(RpcError::invalid(format!("'{base}' is not a known commit or branch.")));
        }
        git(&root, &["worktree", "add", "-b", nb, "--", &path_s, base]).await.map_err(git_error)?;
    }
    let sessions = ctx.deps.store.list_sessions(None, false).await.unwrap_or_default();
    let agents = ctx.load_agents().await;
    let rows = worktree_rows(ctx, &root, proj.as_ref(), &sessions, &agents).await.map_err(git_error)?;
    let created = rows.into_iter().find(|r| r["path"].as_str().is_some_and(|rp| same_path(rp, &path_s)));
    Ok(json!({ "created": true, "worktree": created, "path": path_s }))
}

async fn worktrees_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (_, root) = project_repo(ctx, p).await?;
    let target = req_str(p, "path")?;
    let force = p_bool(p, "force").unwrap_or(false);
    let raw = raw_worktrees(&root).await.map_err(git_error)?;
    let Some((idx, w)) = raw.iter().enumerate().find(|(_, w)| same_path(&w.path, target)) else {
        return Err(RpcError::invalid("That folder is not a worktree of this repository."));
    };
    if idx == 0 {
        return Err(RpcError::invalid("The main checkout of a repository cannot be removed here."));
    }
    // Refuse while a run works inside it.
    let sessions = ctx.deps.store.list_sessions(None, true).await.unwrap_or_default();
    let wp = norm_path(&w.path);
    for m in &sessions {
        let inside = m.cwd.as_ref().map(|c| norm_path(&c.display().to_string())).is_some_and(|c| c == wp || c.starts_with(&format!("{wp}/")));
        if inside && !ctx.active_runs_of(&m.id).is_empty() {
            return Err(RpcError::invalid(format!("A run in \"{}\" is still working in this worktree. Stop it first.", m.title)).with_detail_code("RUN_ACTIVE"));
        }
    }
    let branch = w.branch.clone();
    let path_s = w.path.clone();
    let missing = !Path::new(&path_s).is_dir();
    if missing {
        git(&root, &["worktree", "prune"]).await.map_err(git_error)?;
    } else if force {
        git(&root, &["worktree", "remove", "--force", "--force", "--", &path_s]).await.map_err(git_error)?;
    } else {
        git(&root, &["worktree", "remove", "--", &path_s]).await.map_err(|e| match e {
            GitErr::Failed(m) if m.contains("modified or untracked") || m.contains("contains modified") => {
                RpcError::invalid("This worktree has uncommitted changes. Removing it would lose them.").with_detail_code("DIRTY")
            }
            GitErr::Failed(m) if m.contains("locked") => RpcError::invalid("This worktree is locked. Unlock it with git first.").with_detail_code("LOCKED"),
            other => git_error(other),
        })?;
    }
    let mut out = json!({ "removed": true, "path": path_s });
    if p_bool(p, "deleteBranch").unwrap_or(false) {
        if let Some(b) = branch.filter(|b| !b.starts_with('-')) {
            match git(&root, &["branch", "-d", "--", &b]).await {
                Ok(_) => out["branchDeleted"] = json!(b),
                Err(e) => out["branchError"] = json!(e.text()),
            }
        }
    }
    Ok(out)
}

async fn worktrees_prune(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (_, root) = project_repo(ctx, p).await?;
    let before = raw_worktrees(&root).await.map_err(git_error)?.len();
    git(&root, &["worktree", "prune"]).await.map_err(git_error)?;
    let after = raw_worktrees(&root).await.map_err(git_error)?.len();
    Ok(json!({ "pruned": before.saturating_sub(after) }))
}

// =============================================================== templates

const KV_TEMPLATES: &str = "polymind/templates/";
const MAX_TEMPLATES: usize = 200;
/// How many per-item problems `templates.import` reports (a huge file does not grow the answer without bound).
const MAX_IMPORT_PROBLEMS: usize = 10;

fn str_field(p: &Value, k: &str, max: usize) -> String {
    p_str(p, k).unwrap_or("").trim().chars().take(max).collect()
}

fn template_from(p: &Value, id: &str, created: i64) -> Result<Value, RpcError> {
    let name = str_field(p, "name", 80);
    let prompt = p_str(p, "prompt").unwrap_or("").trim().chars().take(20_000).collect::<String>();
    if name.is_empty() {
        return Err(RpcError::invalid("A template needs a name.").with_detail_code("name_required"));
    }
    if prompt.is_empty() {
        return Err(RpcError::invalid("A template needs a prompt.").with_detail_code("prompt_required"));
    }
    let model = str_field(p, "model", 200);
    if !model.is_empty() && model != "auto" && parse_target(&model).is_none() {
        return Err(RpcError::invalid("That model is not valid. Use provider/model or leave it empty for automatic.").with_detail_code("bad_model"));
    }
    let mode = match p_str(p, "mode") {
        Some("plan") => "plan",
        _ => "act",
    };
    Ok(json!({
        "id": id,
        "name": name,
        "description": str_field(p, "description", 300),
        "prompt": prompt,
        "model": model,
        "mode": mode,
        "projectId": p_str(p, "projectId").map(str::trim).filter(|s| !s.is_empty()),
        "createdAt": created,
        "updatedAt": now(),
    }))
}

async fn load_templates(ctx: &Arc<UiCtx>) -> Result<Vec<Value>, RpcError> {
    let mut v: Vec<Value> = ctx.deps.store.kv_list(KV_TEMPLATES).await?.into_iter().map(|(_, v)| v).filter(|v| v.is_object()).collect();
    v.sort_by_key(|t| std::cmp::Reverse(t["updatedAt"].as_i64().unwrap_or(0)));
    Ok(v)
}

async fn templates_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let projects: HashMap<String, String> = ctx.deps.store.list_projects().await?.into_iter().map(|p| (p.id, p.name)).collect();
    let mut list = load_templates(ctx).await?;
    for t in list.iter_mut() {
        let pn = t["projectId"].as_str().and_then(|id| projects.get(id)).cloned();
        t["projectName"] = json!(pn);
        // a template whose project was removed still works, just without a project
        if t["projectId"].is_string() && pn.is_none() {
            t["projectMissing"] = json!(true);
        }
    }
    Ok(json!({ "templates": list, "max": MAX_TEMPLATES }))
}

async fn templates_save(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let store = &ctx.deps.store;
    let (id, created, prev) = match p_str(p, "id").map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => {
            let Some(prev) = store.kv_get(&format!("{KV_TEMPLATES}{id}")).await? else {
                return Err(RpcError::invalid("That template no longer exists."));
            };
            (id.to_string(), prev["createdAt"].as_i64().unwrap_or_else(now), Some(prev))
        }
        None => {
            if load_templates(ctx).await?.len() >= MAX_TEMPLATES {
                return Err(RpcError::invalid(format!("At most {MAX_TEMPLATES} templates can be kept. Delete some first.")));
            }
            (new_id(), now(), None)
        }
    };
    let mut t = template_from(p, &id, created)?;
    if let Some(prev) = prev {
        for k in ["lastUsedAt", "useCount"] {
            if !prev[k].is_null() {
                t[k] = prev[k].clone();
            }
        }
    }
    store.kv_set(&format!("{KV_TEMPLATES}{id}"), &t).await?;
    Ok(t)
}

async fn templates_delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "id")?;
    ctx.deps.store.kv_delete(&format!("{KV_TEMPLATES}{id}")).await?;
    Ok(json!({ "id": id, "deleted": true }))
}

async fn templates_used(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "id")?;
    let key = format!("{KV_TEMPLATES}{id}");
    let Some(mut t) = ctx.deps.store.kv_get(&key).await? else { return Err(RpcError::invalid("That template no longer exists.")) };
    t["lastUsedAt"] = json!(now());
    t["useCount"] = json!(t["useCount"].as_u64().unwrap_or(0) + 1);
    ctx.deps.store.kv_set(&key, &t).await?;
    Ok(t)
}

async fn templates_export(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let projects: HashMap<String, String> = ctx.deps.store.list_projects().await?.into_iter().map(|p| (p.id, p.name)).collect();
    let want: HashSet<String> = p_str_list(p, "ids").into_iter().collect();
    let list: Vec<Value> = load_templates(ctx)
        .await?
        .into_iter()
        .filter(|t| want.is_empty() || t["id"].as_str().is_some_and(|i| want.contains(i)))
        .map(|t| {
            let mut m = Map::new();
            for k in ["name", "description", "prompt", "model", "mode"] {
                m.insert(k.into(), t[k].clone());
            }
            if let Some(n) = t["projectId"].as_str().and_then(|id| projects.get(id)) {
                m.insert("project".into(), json!(n));
            }
            Value::Object(m)
        })
        .collect();
    Ok(json!({ "format": "polymind-templates", "version": 1, "templates": list }))
}

async fn templates_import(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let doc: Value = match p.get("json") {
        Some(Value::String(s)) => serde_json::from_str(s).map_err(|_| RpcError::invalid("That is not valid JSON.").with_detail_code("not_json"))?,
        Some(v) if v.is_object() || v.is_array() => v.clone(),
        _ => return Err(RpcError::invalid("json required").with_detail_code("not_json")),
    };
    let items: Vec<Value> = match &doc {
        Value::Array(a) => a.clone(),
        Value::Object(o) => {
            if o.get("format").and_then(Value::as_str).is_some_and(|f| f != "polymind-templates") {
                return Err(RpcError::invalid("This file is not a Polymind template export.").with_detail_code("not_export"));
            }
            o.get("templates").and_then(Value::as_array).cloned().ok_or_else(|| RpcError::invalid("This file has no templates.").with_detail_code("no_templates"))?
        }
        _ => return Err(RpcError::invalid("This file has no templates.").with_detail_code("no_templates")),
    };
    let store = &ctx.deps.store;
    let projects = store.list_projects().await?;
    let existing = load_templates(ctx).await?;
    let mut names: HashSet<String> = existing.iter().filter_map(|t| t["name"].as_str().map(|s| s.to_lowercase())).collect();
    let mut room = MAX_TEMPLATES.saturating_sub(existing.len());
    let (mut imported, mut skipped) = (0usize, 0usize);
    let mut errors: Vec<String> = Vec::new();
    // The same problems as codes (`limit`, `name_required`, `prompt_required`, `bad_model`, `invalid`) with the 1-based
    // position in the file, so the page can word them in the language of the UI; `errors` stays the English text.
    let mut problems: Vec<Value> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if room == 0 {
            skipped += 1;
            if errors.len() < MAX_IMPORT_PROBLEMS {
                errors.push(format!("#{}: the limit of {MAX_TEMPLATES} templates is reached", i + 1));
                problems.push(json!({ "index": i + 1, "code": "limit", "limit": MAX_TEMPLATES }));
            }
            continue;
        }
        // an entry that is not an object (a bare string, a number) cannot be a template; writing fields into it
        // would panic
        if !it.is_object() {
            skipped += 1;
            if errors.len() < MAX_IMPORT_PROBLEMS {
                errors.push(format!("#{}: not a template", i + 1));
                problems.push(json!({ "index": i + 1, "code": "invalid" }));
            }
            continue;
        }
        let mut item = it.clone();
        // projects travel by name
        let pid = it.get("project").and_then(Value::as_str).and_then(|n| projects.iter().find(|p| p.name == n)).map(|p| p.id.clone());
        item["projectId"] = json!(pid);
        let mut name = str_field(&item, "name", 80);
        let base = name.clone();
        let mut n = 2;
        while !name.is_empty() && names.contains(&name.to_lowercase()) {
            name = format!("{} ({n})", clip(&base, 72));
            n += 1;
        }
        item["name"] = json!(name);
        match template_from(&item, &new_id(), now()) {
            Ok(t) => {
                names.insert(name.to_lowercase());
                store.kv_set(&format!("{KV_TEMPLATES}{}", t["id"].as_str().unwrap_or_default()), &t).await?;
                imported += 1;
                room -= 1;
            }
            Err(e) => {
                skipped += 1;
                if errors.len() < MAX_IMPORT_PROBLEMS {
                    errors.push(format!("#{}: {}", i + 1, e.message));
                    let code = e.details.as_ref().and_then(|d| d["code"].as_str()).unwrap_or("invalid");
                    problems.push(json!({ "index": i + 1, "code": code }));
                }
            }
        }
    }
    Ok(json!({ "imported": imported, "skipped": skipped, "errors": errors, "problems": problems }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_worktrees() {
        let out = "worktree /r/main\nHEAD abc123\nbranch refs/heads/main\n\nworktree /r/wt\nHEAD def456\ndetached\nlocked reason\n\nworktree /r/gone\nHEAD 000\nbranch refs/heads/x\nprunable gitdir file points to non-existent location\n";
        let w = parse_worktrees(out);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert!(w[1].detached && w[1].locked.as_deref() == Some("reason"));
        assert!(w[2].prunable.is_some());
    }

    #[test]
    fn dir_names_are_restricted() {
        for ok in ["feat-1", "a.b_c", "X"] {
            assert!(valid_dir_name(ok), "{ok}");
        }
        for bad in ["", ".hidden", "a/b", "a b", "../x", "-x ", &"a".repeat(65)] {
            assert!(!valid_dir_name(bad), "{bad}");
        }
    }

    #[test]
    fn template_validation() {
        assert!(template_from(&json!({ "name": "", "prompt": "x" }), "i", 1).is_err());
        assert!(template_from(&json!({ "name": "n", "prompt": " " }), "i", 1).is_err());
        assert!(template_from(&json!({ "name": "n", "prompt": "p", "model": "zzz" }), "i", 1).is_err());
        let t = template_from(&json!({ "name": "n", "prompt": "p", "model": "groq/llama", "mode": "plan" }), "i", 1).unwrap();
        assert_eq!(t["mode"], "plan");
        let t = template_from(&json!({ "name": "n", "prompt": "p", "mode": "weird" }), "i", 1).unwrap();
        assert_eq!(t["mode"], "act");
    }

    #[test]
    fn paths_compare_loosely() {
        assert!(same_path("/a/b/", "/a/b"));
        assert!(same_path("C:\\x\\y", "c:/x/y") || !cfg!(windows));
    }
}
