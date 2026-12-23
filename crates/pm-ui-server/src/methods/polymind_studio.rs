//! `polymind.studio.*`, `polymind.mcp.*`, `polymind.media.*`, `polymind.knowledge.*`, `polymind.memory.*`,
//! `polymind.artifacts.*`, `polymind.files.*`: MCP marketplace, media studio, knowledge library, documents.
//!
//! Services come from `ctx.deps.mcp` (always) and `ctx.deps.extras.{media, knowledge, artifacts_dir}` (optional:
//! a missing service answers `UNAVAILABLE` for its methods, and `polymind.studio.capabilities` reports it so the
//! UI can hide the section).
//!
//! Security notes:
//! * Secrets (MCP env values / headers) never leave the server: lists return key names only.
//! * Installing from the catalog and importing JSON need an explicit confirmation; install must echo back the exact
//!   command line the preview showed, otherwise it is refused.
//! * `media.read` is limited to files the studio produced: assets of known media jobs and files inside the artifacts
//!   dir. `files.reveal` and `files.open` also take files in the user's own folders (never system or hidden folders,
//!   one answer for "missing" and "not allowed"); `files.open` additionally allows document types only (no html).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use pm_types::*;
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::{now, p_bool, p_str, p_str_list, p_u64, RpcError, RpcResult};

pub const METHODS: &[&str] = &[
    "polymind.studio.capabilities",
    // MCP
    "polymind.mcp.list",
    "polymind.mcp.setEnabled",
    "polymind.mcp.restart",
    "polymind.mcp.delete",
    "polymind.mcp.setAutoApprove",
    "polymind.mcp.approveChanged",
    "polymind.mcp.catalog",
    "polymind.mcp.installPreview",
    "polymind.mcp.install",
    "polymind.mcp.importPreview",
    "polymind.mcp.import",
    "polymind.mcp.updatePreview",
    "polymind.mcp.update",
    // media
    "polymind.media.models",
    "polymind.media.generate",
    "polymind.media.jobs",
    "polymind.media.cancel",
    "polymind.media.delete",
    "polymind.media.read",
    // knowledge
    "polymind.knowledge.collections",
    "polymind.knowledge.createCollection",
    "polymind.knowledge.deleteCollection",
    "polymind.knowledge.documents",
    "polymind.knowledge.removeDocument",
    "polymind.knowledge.addPath",
    "polymind.knowledge.reindex",
    "polymind.knowledge.cancelIngest",
    "polymind.knowledge.search",
    "polymind.knowledge.sessions",
    "polymind.knowledge.sessionSet",
    // memory
    "polymind.memory.list",
    "polymind.memory.add",
    "polymind.memory.update",
    "polymind.memory.forget",
    // documents
    "polymind.artifacts.list",
    "polymind.files.reveal",
    "polymind.files.open",
];

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "polymind.studio.capabilities" => Ok(capabilities(ctx)),
        "polymind.mcp.list" => mcp_list(ctx).await,
        "polymind.mcp.setEnabled" => mcp_set_enabled(ctx, p).await,
        "polymind.mcp.approveChanged" => mcp_approve_changed(ctx, p).await,
        "polymind.mcp.restart" => mcp_restart(ctx, p).await,
        "polymind.mcp.delete" => mcp_delete(ctx, p).await,
        "polymind.mcp.setAutoApprove" => mcp_set_auto_approve(ctx, p).await,
        "polymind.mcp.catalog" => mcp_catalog(ctx).await,
        "polymind.mcp.installPreview" => mcp_install_preview(ctx, p).await,
        "polymind.mcp.install" => mcp_install(ctx, p).await,
        "polymind.mcp.importPreview" => mcp_import_preview(ctx, p).await,
        "polymind.mcp.import" => mcp_import(ctx, p).await,
        "polymind.mcp.updatePreview" => mcp_update_preview(ctx, p).await,
        "polymind.mcp.update" => mcp_update(ctx, p).await,
        "polymind.media.models" => media_models(ctx).await,
        "polymind.media.generate" => media_generate(ctx, p).await,
        "polymind.media.jobs" => media_jobs(ctx, p).await,
        "polymind.media.cancel" => media_cancel(ctx, p),
        "polymind.media.delete" => media_delete(ctx, p).await,
        "polymind.media.read" => media_read(ctx, p).await,
        "polymind.knowledge.collections" => k_collections(ctx).await,
        "polymind.knowledge.createCollection" => k_create_collection(ctx, p).await,
        "polymind.knowledge.deleteCollection" => k_delete_collection(ctx, p).await,
        "polymind.knowledge.documents" => k_documents(ctx, p).await,
        "polymind.knowledge.removeDocument" => k_remove_document(ctx, p).await,
        "polymind.knowledge.addPath" => k_add_path(ctx, p, false).await,
        "polymind.knowledge.reindex" => k_add_path(ctx, p, true).await,
        "polymind.knowledge.cancelIngest" => k_cancel_ingest(p),
        "polymind.knowledge.search" => k_search(ctx, p).await,
        "polymind.knowledge.sessions" => k_sessions(ctx).await,
        "polymind.knowledge.sessionSet" => k_session_set(ctx, p).await,
        "polymind.memory.list" => memory_list(ctx, p).await,
        "polymind.memory.add" => memory_add(ctx, p).await,
        "polymind.memory.update" => memory_update(ctx, p).await,
        "polymind.memory.forget" => memory_forget(ctx, p).await,
        "polymind.artifacts.list" => artifacts_list(ctx).await,
        "polymind.files.reveal" => files_reveal(ctx, p).await,
        "polymind.files.open" => files_open(ctx, p).await,
        _ => return None,
    })
}

/// kv prefix of the per-session "use library in chat" flag (also read by `studio_tools`).
pub(crate) const KV_LIBRARY_SESSION: &str = "polymind/library/session/";

fn need<'a>(p: &'a Value, k: &str) -> Result<&'a str, RpcError> {
    p_str(p, k).ok_or_else(|| RpcError::invalid(format!("`{k}` is required")))
}

fn capabilities(ctx: &UiCtx) -> Value {
    let x = &ctx.deps.extras;
    json!({
        "mcp": true,
        "media": x.media.is_some(),
        "knowledge": x.knowledge.is_some(),
        "artifacts": x.artifacts_dir.is_some(),
    })
}

// ================================================================== MCP

use pm_mcp::{escape_hidden as visible, has_mask, is_hidden_char, is_placeholder, is_secret_name, mask_args, mask_command, mask_setting, mask_url, MASK};

fn quote_arg(a: &str) -> String {
    if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@=+,%\\~".contains(c)) {
        return a.to_string();
    }
    let mut out = String::with_capacity(a.len() + 2);
    out.push('"');
    for c in a.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // written out, so a confirm screen can never display something other than what will run
            c if is_hidden_char(c) => out.push_str(&format!("\\u{{{:04X}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Display form of a transport (secrets masked). `(kind, command line, url, env/header names)`.
pub(super) fn transport_view(t: &McpTransport) -> (&'static str, String, Option<String>, Vec<String>, Vec<String>) {
    match t {
        McpTransport::Stdio { command, args, env } => {
            let mut parts = vec![quote_arg(&mask_command(command))];
            parts.extend(mask_args(command, args).iter().map(|a| quote_arg(a)));
            ("stdio", parts.join(" "), None, env.keys().cloned().collect(), vec![])
        }
        McpTransport::StreamableHttp { url, headers } => ("http", visible(&mask_url(url)), Some(visible(&mask_url(url))), vec![], headers.keys().cloned().collect()),
        McpTransport::Sse { url, headers } => ("sse", visible(&mask_url(url)), Some(visible(&mask_url(url))), vec![], headers.keys().cloned().collect()),
    }
}

fn server_json(st: &McpServerStatus) -> Value {
    let c = &st.config;
    let (kind, line, url, env_keys, header_keys) = transport_view(&c.transport);
    json!({
        "name": c.name,
        // the name to show: a server saved by an older version may have hidden characters in it
        "label": visible(&c.name),
        "enabled": c.enabled,
        "state": serde_json::to_value(st.state).unwrap_or(Value::Null),
        "transport": kind,
        "commandLine": line,
        "url": url,
        "envKeys": env_keys,
        "headerKeys": header_keys,
        "toolCount": st.tools.len(),
        "changedTools": st.changed_tools,
        "tools": st.tools.iter().map(|t| json!({
            "name": t.name,
            "description": t.description,
            "autoApprove": c.auto_approve.iter().any(|a| a == &t.name),
        })).collect::<Vec<_>>(),
        "resources": st.resources,
        "prompts": st.prompts,
        "error": st.error,
        "stderrTail": st.stderr_tail,
        "catalogId": catalog_id_of(c),
        "autoApprove": c.auto_approve,
        "timeoutSecs": c.timeout_secs,
        // what an edit form starts from (S2-157): secret values are masked; sending the mask back keeps them
        "edit": edit_view(&c.transport),
    })
}

/// Start of the `catalog_id` of a server imported from a plugin (`plugin:<plugin name>`). The mark lives on the server
/// itself: an edit in place keeps it, and a server deleted and added again, or replaced, no longer has it.
const PLUGIN_MARK: &str = "plugin:";

/// The `catalog_id` of a server imported from `plugin` (see [`PLUGIN_MARK`]).
pub(super) fn plugin_mark(plugin: &str) -> String {
    format!("{PLUGIN_MARK}{plugin}")
}

/// The marketplace entry a server was installed from; none for a server that came with a plugin.
pub(super) fn catalog_id_of(c: &McpServerConfig) -> Option<&str> {
    c.catalog_id.as_deref().filter(|id| !id.starts_with(PLUGIN_MARK))
}

/// The editable parts of a transport: command and args, or address; env / header lines with secrets masked.
fn edit_view(t: &McpTransport) -> Value {
    let mut env = env_view(t, &[]);
    // here the mask stands for the whole value: it is what comes back when the value is kept
    for l in env.iter_mut().filter(|l| l["masked"] == true) {
        l["value"] = json!(MASK);
    }
    match t {
        McpTransport::Stdio { command, args, .. } => json!({ "command": mask_command(command), "args": mask_args(command, args), "env": env }),
        McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } => json!({ "url": mask_url(url), "headers": env }),
    }
}

async fn mcp_list(ctx: &UiCtx) -> RpcResult {
    let list = ctx.deps.mcp.list().await;
    Ok(json!({ "servers": list.iter().map(server_json).collect::<Vec<_>>() }))
}

async fn status_of(ctx: &UiCtx, name: &str) -> Result<McpServerStatus, RpcError> {
    ctx.deps
        .mcp
        .list()
        .await
        .into_iter()
        .find(|s| s.config.name == name)
        .ok_or_else(|| RpcError::invalid(format!("unknown MCP server: {name}")))
}

/// Demo servers never start programs or connect to hosts: switching a server on (or restarting it) is refused.
fn demo_refuses_start() -> Result<(), RpcError> {
    if demo_no_spawn() {
        return Err(RpcError::invalid("demo mode: MCP servers are not started").with_detail_code("demo_no_start"));
    }
    Ok(())
}

// Every method that changes the saved servers holds `config_lock` from reading a server to saving it, as `config.patch`
// and `config.set` do: otherwise one of two changes made at the same time is lost, or a deleted server comes back. The
// lock is not held while a server starts.

async fn mcp_set_enabled(ctx: &UiCtx, p: &Value) -> RpcResult {
    let name = need(p, "name")?;
    let enabled = p_bool(p, "enabled").ok_or_else(|| RpcError::invalid("`enabled` is required"))?;
    if enabled {
        demo_refuses_start()?;
    }
    {
        let _g = ctx.config_lock.lock().await;
        ctx.deps.mcp.switch_now(name, enabled).await?;
    }
    if enabled {
        return Ok(json!({ "server": server_json(&ctx.deps.mcp.settled(name).await?) }));
    }
    Ok(json!({ "server": server_json(&status_of(ctx, name).await?) }))
}

async fn mcp_restart(ctx: &UiCtx, p: &Value) -> RpcResult {
    let name = need(p, "name")?;
    demo_refuses_start()?;
    let st = ctx.deps.mcp.clone().restart(name).await?;
    Ok(json!({ "server": server_json(&st) }))
}

async fn mcp_delete(ctx: &UiCtx, p: &Value) -> RpcResult {
    let name = need(p, "name")?;
    let _g = ctx.config_lock.lock().await;
    ctx.deps.mcp.delete(name).await?;
    Ok(json!({ "ok": true }))
}

async fn mcp_approve_changed(ctx: &UiCtx, p: &Value) -> RpcResult {
    let name = need(p, "name")?;
    let _g = ctx.config_lock.lock().await;
    let st = ctx.deps.mcp.clone().approve_changed(name).await?;
    Ok(json!({ "server": server_json(&st) }))
}

async fn mcp_set_auto_approve(ctx: &UiCtx, p: &Value) -> RpcResult {
    let name = need(p, "name")?;
    let _g = ctx.config_lock.lock().await;
    status_of(ctx, name).await?;
    // a list that is not all names is refused instead of read as a shorter one
    let list = p.get("tools").and_then(Value::as_array).ok_or_else(|| RpcError::invalid("`tools` must be a list of tool names"))?;
    let tools = list.iter().map(|t| t.as_str().map(str::to_string).ok_or_else(|| RpcError::invalid("`tools` must be a list of tool names"))).collect::<Result<Vec<_>, _>>()?;
    let st = ctx.deps.mcp.clone().set_auto_approve(name, &tools).await.map_err(|e| match e {
        PmError::Invalid(m) if m == pm_mcp::UNKNOWN_TOOL => {
            let tr = crate::translate::prefers_turkish(ctx);
            RpcError::invalid(if tr { "Sunucu bu aracı listelemiyor; bu yüzden otomatik onaylanamaz. Sunucuyu açıp yeniden deneyin.".to_string() } else { m }).with_detail_code("MCP_UNKNOWN_TOOL")
        }
        other => other.into(),
    })?;
    Ok(json!({ "server": server_json(&st) }))
}

fn catalog_entries() -> Vec<McpCatalogEntry> {
    pm_mcp::McpManager::catalog()
}

fn param_json(name: &str, desc: &str) -> Value {
    let optional = desc.trim_start().to_ascii_lowercase().starts_with("(optional)");
    let desc_clean = if optional { desc.trim_start()[10..].trim().to_string() } else { desc.to_string() };
    let up = name.to_ascii_uppercase();
    let secret = is_secret_name(name);
    let kind = if secret {
        "secret"
    } else if up.ends_with("_DIR") || up.ends_with("_PATH") || desc.to_ascii_lowercase().contains("folder") {
        "path"
    } else if up.ends_with("_URL") {
        "url"
    } else {
        "text"
    };
    json!({ "name": name, "description": desc_clean, "optional": optional, "secret": secret, "kind": kind })
}

async fn mcp_catalog(ctx: &UiCtx) -> RpcResult {
    let installed = ctx.deps.mcp.list().await;
    let entries: Vec<Value> = catalog_entries()
        .iter()
        .map(|e| {
            let (kind, line, url, _, _) = transport_view(&e.transport);
            // only a server installed from this entry counts: a custom server that happens to share the name does not
            let is_installed = installed.iter().any(|s| s.config.catalog_id.as_deref() == Some(&e.id));
            let name_taken = !is_installed && installed.iter().any(|s| s.config.name == e.id);
            json!({
                "id": e.id,
                "name": e.name,
                "description": e.description,
                "category": e.category,
                "replaces": e.replaces,
                "free": e.free,
                "requiresKey": e.requires_key,
                "license": e.license,
                "homepage": e.homepage,
                "requires": e.requires,
                "tags": e.tags,
                "transport": kind,
                "template": line,
                "url": url,
                "params": e.params.iter().map(|(k, v)| param_json(k, v)).collect::<Vec<_>>(),
                "installed": is_installed,
                "nameTaken": name_taken,
            })
        })
        .collect();
    let mut cats: Vec<String> = entries.iter().filter_map(|e| e["category"].as_str().map(str::to_string)).collect();
    cats.sort();
    cats.dedup();
    Ok(json!({ "entries": entries, "categories": cats }))
}

fn on_path(cmd: &str) -> bool {
    let p = Path::new(cmd);
    if p.is_absolute() || cmd.contains('/') || cmd.contains('\\') {
        return p.is_file();
    }
    let Some(path) = std::env::var_os("PATH") else { return false };
    let exts: &[&str] = if cfg!(windows) { &["", ".exe", ".cmd", ".bat", ".com"] } else { &[""] };
    std::env::split_paths(&path).any(|d| exts.iter().any(|e| d.join(format!("{cmd}{e}")).is_file()))
}

fn subst(s: &str, params: &BTreeMap<String, String>) -> String {
    let mut out = s.to_string();
    for (k, v) in params {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

struct InstallPlan {
    entry: McpCatalogEntry,
    /// Real values (used to run).
    params: BTreeMap<String, String>,
    /// Same with secret params masked (used to display and to compare).
    shown: BTreeMap<String, String>,
}

/// A value came back as the mask and the stored one is not known: it must be typed again.
fn value_needed(what: &str) -> RpcError {
    RpcError::invalid(format!("enter {what} again")).with_detail_code("MCP_VALUE_NEEDED")
}

/// What runs is not what the user reviewed.
fn review_stale(ctx: &UiCtx) -> RpcError {
    refusal(
        ctx,
        "MCP_REVIEW_STALE",
        "the confirmed command line does not match the one that will run; review it again".into(),
        "Onaylanan komut satırı, çalışacak olanla aynı değil; yeniden gözden geçirin.".into(),
    )
}

/// What a window was last shown for review: the real settings, kept in memory only. A line with a mask in it says too
/// little to confirm what runs, so the confirmation is compared with these.
type Reviewed = Vec<(String, McpTransport)>;
/// The window, the server list it belongs to, and what was reviewed (an import, or the edit of one server).
type ReviewKey = (Option<String>, usize, String);
/// Newest last.
static REVIEWS: Mutex<Vec<(ReviewKey, Reviewed)>> = Mutex::new(Vec::new());
const REVIEWS_KEPT: usize = 64;
const IMPORT_REVIEW: &str = "import";

fn review_key(ctx: &UiCtx, what: &str) -> ReviewKey {
    (crate::translate::request_connection(), Arc::as_ptr(&ctx.deps.mcp) as usize, what.to_string())
}

fn edit_review(name: &str) -> String {
    format!("edit {name}")
}

fn keep_review(ctx: &UiCtx, what: &str, shown: Reviewed) {
    let key = review_key(ctx, what);
    let mut kept = REVIEWS.lock().unwrap_or_else(|p| p.into_inner());
    kept.retain(|(k, _)| *k != key);
    if kept.len() >= REVIEWS_KEPT {
        kept.remove(0);
    }
    kept.push((key, shown));
}

/// Whether these settings are what this window reviewed. A caller that asked for no review passes when the line it
/// confirms hides nothing: then the line is the real command.
fn was_reviewed(ctx: &UiCtx, what: &str, name: &str, t: &McpTransport) -> bool {
    let key = review_key(ctx, what);
    let kept = REVIEWS.lock().unwrap_or_else(|p| p.into_inner());
    match kept.iter().find(|(k, _)| *k == key).and_then(|(_, r)| r.iter().find(|(n, _)| n == name)) {
        Some((_, shown)) => shown == t,
        None => !matches!(t, McpTransport::Stdio { .. }) || !has_mask(&transport_view(t).1),
    }
}

fn plan_install(p: &Value) -> Result<InstallPlan, RpcError> {
    let id = need(p, "catalogId")?;
    let entry = catalog_entries().into_iter().find(|e| e.id == id).ok_or_else(|| RpcError::invalid(format!("unknown catalog entry: {id}")))?;
    let given: BTreeMap<String, String> = p
        .get("params")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.trim().to_string()))).collect())
        .unwrap_or_default();
    let mut params = BTreeMap::new();
    let mut shown = BTreeMap::new();
    for (k, desc) in &entry.params {
        let pj = param_json(k, desc);
        let v = given.get(k).cloned().unwrap_or_default();
        if is_placeholder(&v) {
            return Err(value_needed(k));
        }
        if v.is_empty() && !pj["optional"].as_bool().unwrap_or(false) {
            return Err(RpcError::invalid(format!("missing parameter {k} ({desc})")));
        }
        shown.insert(k.clone(), if pj["secret"].as_bool().unwrap_or(false) && !v.is_empty() { MASK.to_string() } else { v.clone() });
        params.insert(k.clone(), v);
    }
    Ok(InstallPlan { entry, params, shown })
}

/// Transport with placeholders replaced (drops empty optional args/env/headers exactly like `pm-mcp`).
fn resolve_transport(t: &McpTransport, params: &BTreeMap<String, String>) -> McpTransport {
    match t {
        McpTransport::Stdio { command, args, env } => McpTransport::Stdio {
            command: subst(command, params),
            args: args
                .iter()
                .filter_map(|a| {
                    let s = subst(a, params);
                    (!(s.is_empty() && !a.is_empty())).then_some(s)
                })
                .collect(),
            env: env.iter().map(|(k, v)| (k.clone(), subst(v, params))).filter(|(_, v)| !v.is_empty()).collect(),
        },
        McpTransport::StreamableHttp { url, headers } => McpTransport::StreamableHttp {
            url: subst(url, params),
            headers: headers.iter().map(|(k, v)| (k.clone(), subst(v, params))).filter(|(_, v)| !v.is_empty()).collect(),
        },
        McpTransport::Sse { url, headers } => McpTransport::Sse {
            url: subst(url, params),
            headers: headers.iter().map(|(k, v)| (k.clone(), subst(v, params))).filter(|(_, v)| !v.is_empty()).collect(),
        },
    }
}

/// Environment / header lines for display: secrets masked (a value is masked if its key looks secret, it came from a
/// secret parameter, or there is a secret inside, such as an address with a password). One that could run something is
/// shown around its secret parts (`mask_setting`).
fn env_view(t: &McpTransport, secret_values: &[String]) -> Vec<Value> {
    let (map, label) = match t {
        McpTransport::Stdio { env, .. } => (env, "env"),
        McpTransport::StreamableHttp { headers, .. } | McpTransport::Sse { headers, .. } => (headers, "header"),
    };
    map.iter()
        .map(|(k, v)| {
            let given = secret_values.iter().any(|s| !s.is_empty() && v.contains(s.as_str()));
            let shown = if given { MASK.to_string() } else { mask_setting(k, v) };
            json!({ "kind": label, "key": k, "masked": given || shown != *v || is_secret_name(k), "value": shown })
        })
        .collect()
}

/// [`env_view`] for a review: hidden characters are written out.
pub(super) fn env_review(t: &McpTransport) -> Vec<Value> {
    let mut lines = env_view(t, &[]);
    for l in &mut lines {
        for k in ["key", "value"] {
            l[k] = json!(visible(l[k].as_str().unwrap_or_default()));
        }
    }
    lines
}

fn install_preview_value(plan: &InstallPlan) -> Value {
    let real = resolve_transport(&plan.entry.transport, &plan.params);
    let shown_t = resolve_transport(&plan.entry.transport, &plan.shown);
    let secrets: Vec<String> = plan
        .entry
        .params
        .iter()
        .filter(|(k, d)| param_json(k, d)["secret"].as_bool().unwrap_or(false))
        .filter_map(|(k, _)| plan.params.get(k).cloned())
        .collect();
    let (kind, line, url, _, _) = transport_view(&shown_t);
    let command_available = match &real {
        McpTransport::Stdio { command, .. } => Some(on_path(command)),
        _ => None,
    };
    json!({
        "name": plan.entry.id,
        "transport": kind,
        "commandLine": line,
        "url": url,
        "env": env_view(&real, &secrets),
        "requires": plan.entry.requires,
        "commandAvailable": command_available,
        "license": plan.entry.license,
        "homepage": plan.entry.homepage,
    })
}

async fn mcp_install_preview(ctx: &UiCtx, p: &Value) -> RpcResult {
    let plan = plan_install(p)?;
    let mut v = install_preview_value(&plan);
    // installing takes the place of a server with this name (its settings and approvals go), as in `import_entry`
    v["replaces"] = json!(ctx.deps.mcp.list().await.iter().any(|s| s.config.name == plan.entry.id));
    Ok(v)
}

async fn mcp_install(ctx: &UiCtx, p: &Value) -> RpcResult {
    let plan = plan_install(p)?;
    if p_bool(p, "confirmed") != Some(true) {
        return Err(RpcError::invalid("installation must be confirmed (`confirmed: true`)"));
    }
    let preview = install_preview_value(&plan);
    if p_str(p, "confirmedCommand") != preview["commandLine"].as_str() {
        return Err(review_stale(ctx));
    }
    // Demo servers never start programs or connect anywhere: the server is saved switched off (same as `mcp.import`).
    let cfg = if demo_no_spawn() { demo_install_config(&plan) } else { pm_mcp::McpManager::catalog_config(&plan.entry.id, &plan.params)? };
    let name = {
        let _g = ctx.config_lock.lock().await;
        ctx.deps.mcp.save_now(cfg).await?
    };
    let st = ctx.deps.mcp.settled(&name).await?;
    Ok(json!({ "server": server_json(&st) }))
}

/// The config `install_from_catalog` would save, switched off (demo mode: stored, never started).
fn demo_install_config(plan: &InstallPlan) -> McpServerConfig {
    McpServerConfig {
        name: plan.entry.id.clone(),
        transport: resolve_transport(&plan.entry.transport, &plan.params),
        enabled: false,
        auto_approve: vec![],
        timeout_secs: None,
        catalog_id: Some(plan.entry.id.clone()),
    }
}

fn import_entry(cfg: &McpServerConfig, existing: &HashSet<String>) -> Value {
    let (kind, line, url, env_keys, header_keys) = transport_view(&cfg.transport);
    json!({
        "name": cfg.name,
        "label": visible(&cfg.name),
        "transport": kind,
        "commandLine": line,
        "url": url,
        "envKeys": env_keys,
        "headerKeys": header_keys,
        // names with their values (secrets masked): a variable such as NODE_OPTIONS can change what runs
        "env": env_review(&cfg.transport),
        "enabled": cfg.enabled,
        // Auto-approvals in pasted JSON are never imported: each tool is approved in Polymind, with the usual
        // confirmation for tools that change things. The list is returned so the preview can say so.
        "autoApprove": Vec::<String>::new(),
        "ignoredAutoApprove": cfg.auto_approve,
        "replaces": existing.contains(&cfg.name),
        "commandAvailable": match &cfg.transport { McpTransport::Stdio { command, .. } => Some(on_path(command)), _ => None },
    })
}

async fn mcp_import_preview(ctx: &UiCtx, p: &Value) -> RpcResult {
    let json_text = p.get("json").and_then(Value::as_str).ok_or_else(|| RpcError::invalid("`json` is required"))?;
    let existing: HashSet<String> = ctx.deps.mcp.list().await.into_iter().map(|s| s.config.name).collect();
    let (mut servers, mut invalid, mut shown) = (vec![], vec![], vec![]);
    for (name, r) in pm_mcp::parse_import_each(json_text)? {
        match r {
            Ok(c) => {
                servers.push(import_entry(&c, &existing));
                shown.push((c.name, c.transport));
            }
            Err(why) => invalid.push((name, why)),
        }
    }
    keep_review(ctx, IMPORT_REVIEW, shown);
    if servers.is_empty() {
        if let Some((_, why)) = invalid.first() {
            return Err(bad_server_error(ctx, why));
        }
    }
    let tr = crate::translate::prefers_turkish(ctx);
    // (they cannot be imported, so their names are only ever shown)
    let invalid: Vec<Value> = invalid.iter().map(|(n, why)| json!({ "name": visible(n), "code": why.code(), "message": bad_server_text(why, tr) })).collect();
    Ok(json!({ "servers": servers, "invalid": invalid }))
}

/// What is wrong with a server of an import, in the reader's language.
pub(super) fn bad_server_text(why: &pm_mcp::BadServer, tr: bool) -> String {
    use pm_mcp::BadServer::*;
    if !tr {
        return why.to_string();
    }
    match why {
        EmptyName => "JSON'daki bir sunucunun adı boş".into(),
        HiddenName(n) => format!("'{}' sunucusu: ad görünmeyen karakterler içeriyor; adını değiştirin", visible(n)),
        NotAnObject(n) => format!("'{n}' sunucusu: ayarları bir nesne olmalı"),
        NoCommandOrUrl(n) => format!("'{n}' sunucusu: `command` ya da `url` gerekli"),
        LongName(n) => format!("'{n}…' sunucusunun adı çok uzun (en çok {} karakter)", pm_mcp::SERVER_NAME_MAX),
        DuplicateName(n) => format!("'{n}' adında bir araç sunucusu zaten var"),
        LongAddress(n) => format!("'{n}' sunucusu: adres çok uzun (en çok {} karakter)", pm_mcp::ADDRESS_MAX),
        BadAddress(n) => format!("'{n}' sunucusu: adres https:// ya da http:// ile başlamalı ve bir sunucu adı içermeli"),
        MaskedValue(n) => format!("'{n}' sunucusu: bir değer gizli ({MASK}); gerçek değeri girin"),
    }
}

fn bad_server_error(ctx: &UiCtx, why: &pm_mcp::BadServer) -> RpcError {
    RpcError::invalid(bad_server_text(why, crate::translate::prefers_turkish(ctx))).with_detail_code(why.code())
}

// ------------------------------------------------------------------ edit in place (S2-157)

/// A `{key: value}` object of strings (env or headers); a missing object is `None`.
fn str_map(p: &Value, key: &str) -> Result<Option<BTreeMap<String, String>>, RpcError> {
    let Some(v) = p.get(key).filter(|v| !v.is_null()) else { return Ok(None) };
    let o = v.as_object().ok_or_else(|| RpcError::invalid(format!("`{key}` must be an object of strings")))?;
    let mut out = BTreeMap::new();
    for (k, v) in o {
        let s = v.as_str().ok_or_else(|| RpcError::invalid(format!("`{key}.{k}` must be a string")))?;
        let k = k.trim();
        if k.is_empty() || k.chars().any(is_hidden_char) {
            return Err(RpcError::invalid(format!("`{key}` has an empty or unreadable name")));
        }
        out.insert(k.to_string(), s.to_string());
    }
    Ok(Some(out))
}

/// `new` with every masked value (the mask, as `server_json` sends it) replaced by the current value of that name.
/// A masked name the server does not have is refused, and so is a piece of a mask: neither must be saved as a value.
fn keep_masked(new: BTreeMap<String, String>, old: &BTreeMap<String, String>, what: &str) -> Result<BTreeMap<String, String>, RpcError> {
    new.into_iter()
        .map(|(k, v)| match old.get(&k) {
            Some(kept) if v == MASK => Ok((k, kept.clone())),
            Some(kept) if *kept == v => Ok((k, v)),
            _ if is_placeholder(&v) => Err(value_needed(&format!("the value of {what} {k}"))),
            _ => Ok((k, v)),
        })
        .collect()
}

/// A command or address as sent back from an edit form: as it was shown (`mask`), it is the stored one. Changed around
/// a mask, the real value cannot be put back in the right place.
fn keep_masked_text(new: &str, old: &str, mask: fn(&str) -> String, what: &str) -> Result<String, RpcError> {
    let new = new.trim();
    if new == mask(old).trim() {
        Ok(old.to_string())
    } else if has_mask(new) {
        Err(value_needed(&format!("the hidden parts of the {what}")))
    } else {
        Ok(new.to_string())
    }
}

/// The current value of the catalog parameter `k`, read from the setting of the server it fills ("Bearer {TOKEN}").
fn stored_param(k: &str, template: &McpTransport, current: &McpTransport) -> Option<String> {
    let hole = format!("{{{k}}}");
    let read = |t: &str, c: &str| {
        let (before, after) = t.split_once(&hole)?;
        // with a second placeholder in it, nobody can tell where the first value ends
        let v = c.strip_prefix(before)?.strip_suffix(after)?;
        (!before.contains('{') && !after.contains('{') && !v.is_empty()).then(|| v.to_string())
    };
    let named = |t: &BTreeMap<String, String>, c: &BTreeMap<String, String>| t.iter().find_map(|(n, t)| read(t, c.get(n)?));
    match (template, current) {
        (McpTransport::Stdio { args: ta, env: te, .. }, McpTransport::Stdio { args: ca, env: ce, .. }) => {
            named(te, ce).or_else(|| ta.iter().zip(ca).filter(|_| ta.len() == ca.len()).find_map(|(t, c)| read(t, c)))
        }
        (
            McpTransport::StreamableHttp { url: tu, headers: th } | McpTransport::Sse { url: tu, headers: th },
            McpTransport::StreamableHttp { url: cu, headers: ch } | McpTransport::Sse { url: cu, headers: ch },
        ) => named(th, ch).or_else(|| read(tu, cu)),
        _ => None,
    }
}

/// What an edit makes of a server.
struct UpdatePlan {
    cfg: McpServerConfig,
    /// The same settings with the secret catalog parameters masked (used to display).
    shown: McpTransport,
    /// The values of those parameters.
    secrets: Vec<String>,
}

/// The server `st` as it will be after the edit in `p`. Command servers take `command`, `args`, `env`; HTTP and SSE servers `url`, `headers`; a server from
/// the catalog may instead take the catalog's `params` again. Name, switch, catalog id and timeout are kept; when the
/// edit changes what runs, no tool is auto-approved any more (`mcp_update`).
fn plan_update(ctx: &UiCtx, st: &McpServerStatus, p: &Value) -> Result<UpdatePlan, RpcError> {
    let old = &st.config;
    let mut cfg = old.clone();
    if p.get("params").is_some_and(|v| !v.is_null()) {
        // (the mark of a plugin is no marketplace entry)
        let id = catalog_id_of(old).ok_or_else(|| RpcError::invalid("this server was not installed from the catalog; edit its command or address instead"))?;
        let mut q = json!({ "catalogId": id, "params": p["params"].clone() });
        // a secret parameter sent back masked keeps its current value
        let entry = catalog_entries().into_iter().find(|e| e.id == id).ok_or_else(|| RpcError::invalid(format!("unknown catalog entry: {id}")))?;
        if matches!(entry.transport, McpTransport::Stdio { .. }) != matches!(old.transport, McpTransport::Stdio { .. }) {
            return Err(RpcError::invalid("this server no longer matches its catalog entry; edit its command or address instead"));
        }
        for (k, v) in q["params"].as_object_mut().into_iter().flatten() {
            if v.as_str() == Some(MASK) {
                *v = json!(stored_param(k, &entry.transport, &old.transport).ok_or_else(|| value_needed(k))?);
            }
        }
        let plan = plan_install(&q)?;
        let secrets = plan.entry.params.iter().filter(|(k, d)| param_json(k, d)["secret"].as_bool().unwrap_or(false)).filter_map(|(k, _)| plan.params.get(k).cloned()).collect();
        cfg.transport = resolve_transport(&plan.entry.transport, &plan.params);
        let shown = resolve_transport(&plan.entry.transport, &plan.shown);
        return Ok(UpdatePlan { cfg, shown, secrets });
    }
    cfg.transport = match &old.transport {
        McpTransport::Stdio { command, args, env } => {
            let new_command = match p_str(p, "command") {
                Some(c) => keep_masked_text(c, command, mask_command, "command")?,
                None => command.clone(),
            };
            if new_command.trim().is_empty() {
                return Err(refusal(ctx, "server_no_command", "the command must not be empty".into(), "Komut boş olamaz.".into()));
            }
            let args = if p.get("args").is_some_and(|v| !v.is_null()) {
                let a = p["args"].as_array().ok_or_else(|| RpcError::invalid("`args` must be a list of strings"))?;
                let a = a.iter().map(|x| x.as_str().map(str::to_string).ok_or_else(|| RpcError::invalid("`args` must be a list of strings"))).collect::<Result<Vec<_>, _>>()?;
                // compared with what was shown, so with the command of that time
                pm_mcp::keep_args(command, &a, args).ok_or_else(|| value_needed("the hidden parts of the arguments"))?
            } else {
                args.clone()
            };
            let env = match str_map(p, "env")? {
                Some(e) => keep_masked(e, env, "env")?,
                None => env.clone(),
            };
            McpTransport::Stdio { command: new_command, args, env }
        }
        McpTransport::StreamableHttp { url, headers } | McpTransport::Sse { url, headers } => {
            let new_url = match p_str(p, "url") {
                Some(u) => keep_masked_text(u, url, mask_url, "address")?,
                None => url.clone(),
            };
            // (one saved by an older version stays as long as it is not changed)
            if new_url != *url {
                pm_mcp::check_address(&visible(&old.name), &new_url).map_err(|why| bad_server_error(ctx, &why))?;
            }
            let headers = match str_map(p, "headers")? {
                Some(h) => keep_masked(h, headers, "header")?,
                None => headers.clone(),
            };
            match &old.transport {
                McpTransport::Sse { .. } => McpTransport::Sse { url: new_url, headers },
                _ => McpTransport::StreamableHttp { url: new_url, headers },
            }
        }
    };
    let shown = cfg.transport.clone();
    Ok(UpdatePlan { cfg, shown, secrets: vec![] })
}

fn update_preview_value(st: &McpServerStatus, plan: &UpdatePlan) -> Value {
    let cfg = &plan.cfg;
    let (kind, line, url, _, _) = transport_view(&plan.shown);
    json!({
        "name": cfg.name,
        "transport": kind,
        "commandLine": line,
        "url": url,
        "env": env_view(&cfg.transport, &plan.secrets),
        "commandAvailable": match &cfg.transport { McpTransport::Stdio { command, .. } => Some(on_path(command)), _ => None },
        "changed": cfg.transport != st.config.transport,
        // approvals were given to the old program or address: the edited server starts without them
        "clearsAutoApprove": cfg.transport != st.config.transport && !st.config.auto_approve.is_empty(),
        // the server starts again with the new settings only when it is switched on
        "restarts": cfg.enabled && !demo_no_spawn(),
    })
}

/// `polymind.mcp.updatePreview {name, ...}`: what an edit would run, without saving anything.
async fn mcp_update_preview(ctx: &UiCtx, p: &Value) -> RpcResult {
    let st = status_of(ctx, need(p, "name")?).await?;
    let plan = plan_update(ctx, &st, p)?;
    keep_review(ctx, &edit_review(&plan.cfg.name), vec![(plan.cfg.name.clone(), plan.cfg.transport.clone())]);
    Ok(update_preview_value(&st, &plan))
}

/// `polymind.mcp.update {name, confirmed: true, confirmedCommand, ...}`: save the edit (the same fields as the
/// preview). The caller echoes the preview's `commandLine`, so nothing runs that the user did not see. A server that
/// is switched on starts again with the new settings; a switched-off one stays off.
async fn mcp_update(ctx: &UiCtx, p: &Value) -> RpcResult {
    let guard = ctx.config_lock.lock().await;
    let st = status_of(ctx, need(p, "name")?).await?;
    let plan = plan_update(ctx, &st, p)?;
    if p_bool(p, "confirmed") != Some(true) {
        return Err(RpcError::invalid("the change must be confirmed (`confirmed: true`)"));
    }
    let preview = update_preview_value(&st, &plan);
    let mut cfg = plan.cfg;
    if p_str(p, "confirmedCommand") != preview["commandLine"].as_str() || !was_reviewed(ctx, &edit_review(&cfg.name), &cfg.name, &cfg.transport) {
        return Err(review_stale(ctx));
    }
    if cfg.transport == st.config.transport {
        return Ok(json!({ "server": server_json(&st), "changed": false }));
    }
    // see `update_preview_value`: another program may offer a tool with the same name
    cfg.auto_approve.clear();
    // Demo servers never start programs or connect anywhere: the edit is saved switched off (as `mcp.import`).
    if demo_no_spawn() {
        cfg.enabled = false;
    }
    let name = ctx.deps.mcp.save_now(cfg).await?;
    drop(guard);
    let st = ctx.deps.mcp.settled(&name).await?;
    Ok(json!({ "server": server_json(&st), "changed": true }))
}

/// `PM_UI_DEMO_NO_SPAWN=1` (set by the demo server): imported command servers are stored but not started.
pub(crate) fn demo_no_spawn() -> bool {
    std::env::var("PM_UI_DEMO_NO_SPAWN").is_ok_and(|v| v == "1")
}

async fn mcp_import(ctx: &UiCtx, p: &Value) -> RpcResult {
    let json_text = p.get("json").and_then(Value::as_str).ok_or_else(|| RpcError::invalid("`json` is required"))?;
    if p_bool(p, "confirmed") != Some(true) {
        return Err(RpcError::invalid("import must be confirmed (`confirmed: true`)"));
    }
    // Without `names` everything is imported. A server that cannot be used and was asked for refuses the call before
    // anything is saved; one that was not chosen does not matter.
    let names: Option<HashSet<String>> = p.get("names").map(|_| p_str_list(p, "names").into_iter().collect());
    let mut cfgs = vec![];
    for (name, r) in pm_mcp::parse_import_each(json_text)? {
        match r {
            Ok(c) if names.as_ref().is_none_or(|n| n.contains(&c.name)) => cfgs.push(c),
            Err(why) if names.as_ref().is_none_or(|n| n.contains(&name)) => return Err(bad_server_error(ctx, &why)),
            _ => {}
        }
    }
    if cfgs.is_empty() {
        return Err(RpcError::invalid("nothing selected to import"));
    }
    // Second explicit confirm: the caller must echo back exactly the command lines that will run.
    let mut will_run: Vec<String> = cfgs.iter().filter(|c| matches!(c.transport, McpTransport::Stdio { .. })).map(|c| transport_view(&c.transport).1).collect();
    will_run.sort();
    let mut confirmed_cmds = p_str_list(p, "confirmedCommands");
    confirmed_cmds.sort();
    // (a masked line stands for many commands: the real ones must be those of the review)
    if will_run != confirmed_cmds || !cfgs.iter().all(|c| was_reviewed(ctx, IMPORT_REVIEW, &c.name, &c.transport)) {
        return Err(review_stale(ctx));
    }
    for c in cfgs.iter_mut() {
        // see `import_entry`: approvals are given in Polymind, never taken from a paste
        c.auto_approve.clear();
        // Demo servers never start programs or connect anywhere: they are saved switched off.
        if demo_no_spawn() {
            c.enabled = false;
        }
    }
    let mcp = &ctx.deps.mcp;
    let mut saved = vec![];
    {
        let _g = ctx.config_lock.lock().await;
        for c in cfgs {
            saved.push((c.name.clone(), mcp.save_now(c).await));
        }
    }
    let results = futures::future::join_all(saved.into_iter().map(|(name, r)| async move {
        let st = match r {
            Ok(n) => mcp.settled(&n).await,
            Err(e) => Err(e),
        };
        (name, st)
    }))
    .await;
    let mut servers = vec![];
    let mut errors = vec![];
    for (name, r) in results {
        match r {
            Ok(st) => servers.push(server_json(&st)),
            Err(e) => errors.push(json!({ "name": name, "message": e.to_string() })),
        }
    }
    Ok(json!({ "servers": servers, "errors": errors }))
}

// ================================================================== media

fn media(ctx: &UiCtx) -> Result<Arc<pm_media::MediaHub>, RpcError> {
    ctx.deps.extras.media.clone().ok_or_else(|| RpcError::unavailable("the media studio is not configured"))
}

fn signup_url(provider: &str) -> Option<String> {
    if let Some(k) = pm_media::util::key_info(provider) {
        return Some(k.url.to_string());
    }
    (provider == "pollinations").then(|| "https://enter.pollinations.ai".to_string())
}

fn provider_label(provider: &str) -> String {
    match pm_media::util::key_info(provider) {
        Some(k) => k.name.to_string(),
        None => match provider {
            "pollinations" => "Pollinations".into(),
            "local" => "Local".into(),
            "edge" => "Edge TTS".into(),
            other => other.to_string(),
        },
    }
}

/// What a user has to do to unlock a keyed provider: the key's name, the provider's own sign-up page, whether
/// the Accounts page lists the provider (else the environment variables that work today).
fn key_setup(provider: &str, in_accounts: &HashSet<String>) -> Value {
    // `setup_info` also knows Pollinations, whose keyed models need its key too
    match pm_media::util::setup_info(provider) {
        Some(k) => json!({
            "name": k.name,
            "url": k.url,
            "inAccounts": in_accounts.contains(provider),
            "env": k.env,
            "extra": k.extra_labels.iter().map(|(label, env)| json!({ "label": label, "env": env })).collect::<Vec<_>>(),
        }),
        None => Value::Null,
    }
}

fn model_json(m: &MediaModelInfo, in_accounts: &HashSet<String>) -> Value {
    let provider = &m.model.provider;
    let keyless = !m.needs_key && !m.local && (pm_media::util::key_info(provider).is_none() && !(provider == "pollinations" && m.model.model != "sana"));
    json!({
        "id": m.model.to_string(),
        "provider": provider,
        "providerLabel": provider_label(provider),
        "model": m.model.model,
        "kind": serde_json::to_value(m.kind).unwrap_or(Value::Null),
        "displayName": m.display_name,
        "description": m.description,
        "free": m.free,
        "needsKey": m.needs_key,
        "keyless": keyless,
        "local": m.local,
        "voices": m.voices,
        "sizes": m.sizes,
        "languages": pm_media::lang::languages(&m.model.to_string()),
        "turkishReason": pm_media::lang::turkish_reason(m.kind, &m.model.to_string()),
        "signupUrl": if m.needs_key { signup_url(provider) } else { None },
        "keySetup": if m.needs_key { key_setup(provider, in_accounts) } else { Value::Null },
        "rateLimit": (m.model.to_string() == "pollinations/sana").then(|| json!({ "count": 1, "perSeconds": 45 })),
    })
}

async fn media_models(ctx: &UiCtx) -> RpcResult {
    let hub = media(ctx)?;
    let models = hub.list_models().await;
    let in_accounts: HashSet<String> = ctx.deps.router.list_providers().await.into_iter().map(|p| p.config.id).collect();
    Ok(json!({ "models": models.iter().map(|m| model_json(m, &in_accounts)).collect::<Vec<_>>(), "defaultImageModel": "pollinations/sana" }))
}

fn parse_kind(s: &str) -> Result<MediaKind, RpcError> {
    serde_json::from_value(json!(s)).map_err(|_| RpcError::invalid(format!("unknown media kind: {s}")))
}

/// The input file of a generation: its real path when it is a file the studio made or one in the user's own folders.
/// It is sent to the provider, so system files and files in hidden folders (`~/.ssh`) are refused. A missing file or a
/// folder passes: the media hub says which it is.
async fn generation_input(ctx: &UiCtx, raw: &str) -> Result<String, RpcError> {
    let path = PathBuf::from(pm_media::expand_home(raw));
    if !path.is_file() {
        return Ok(path.to_string_lossy().into_owned());
    }
    let real = studio_or_user_file(ctx, path).await.ok_or_else(|| file_not_allowed(ctx))?;
    Ok(canon(&real).unwrap_or(real).to_string_lossy().into_owned())
}

/// Turkish texts of the media refusals the page has no text of its own for.
fn media_refusal_tr(code: &str) -> Option<&'static str> {
    Some(match code {
        "input_not_image" => "Bu dosya bir görsel değil: PNG, JPEG, WebP ya da GIF gibi bir görsel seçin",
        "bad_count" => "Adet 1 ile 8 arasında olmalı",
        "bad_size" => "Boyut GENİŞLİKxYÜKSEKLİK biçiminde olmalı (her kenar en çok 8192)",
        "bad_duration" => "Süre 0 ile 600 saniye arasında olmalı",
        _ => return None,
    })
}

/// `count` as sent: absent, or a whole number (the hub checks the range). Anything else is refused, not ignored.
fn count_param(ctx: &UiCtx, p: &Value) -> Result<Option<u32>, RpcError> {
    match p.get("count") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => (v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64)))
            .map(|c| Some(c.min(u32::MAX as u64) as u32))
            .ok_or_else(|| RpcError::invalid(media_refusal_tr("bad_count").filter(|_| crate::translate::prefers_turkish(ctx)).unwrap_or("count must be between 1 and 8")).with_details(json!({ "code": "bad_count", "reason": "bad_count" }))),
    }
}

async fn media_generate(ctx: &UiCtx, p: &Value) -> RpcResult {
    let hub = media(ctx)?;
    let kind = parse_kind(need(p, "kind")?)?;
    let mut models = vec![];
    for m in p_str_list(p, "models") {
        models.push(m.parse::<ModelRef>().map_err(RpcError::invalid)?);
    }
    let count = count_param(ctx, p)?;
    let input_path = match p_str(p, "inputPath") {
        Some(raw) => Some(generation_input(ctx, raw).await?),
        None => None,
    };
    let req = MediaRequest {
        kind: Some(kind),
        prompt: p.get("prompt").and_then(Value::as_str).unwrap_or("").to_string(),
        negative_prompt: p_str(p, "negativePrompt").map(str::to_string),
        models,
        size: p_str(p, "size").map(str::to_string),
        count,
        voice: p_str(p, "voice").map(str::to_string),
        duration_secs: p.get("durationSecs").and_then(Value::as_f64).map(|d| d as f32),
        seed: p_u64(p, "seed"),
        input_path,
        language: p_str(p, "language").map(str::to_string),
    };
    let jobs = hub.generate_checked(req).await.map_err(|e| match e {
        // a stable code the UI translates (the message stays English for logs and API callers)
        pm_media::GenerateError::Invalid(i) => RpcError::invalid(media_refusal_tr(i.code).filter(|_| crate::translate::prefers_turkish(ctx)).map_or(i.message, str::to_string)).with_details(json!({ "code": i.code, "reason": i.code, "max": pm_media::MAX_PROMPT_CHARS })),
        pm_media::GenerateError::Other(e) => e.into(),
    })?;
    // `jobs_json` leaves out `costUsd`: the app shows no pricing
    Ok(json!({ "jobs": pm_media::jobs_json(&jobs) }))
}

async fn media_jobs(ctx: &UiCtx, p: &Value) -> RpcResult {
    let hub = media(ctx)?;
    let limit = p_u64(p, "limit").unwrap_or(60).clamp(1, 500) as usize;
    let jobs = hub.list_jobs(limit).await;
    Ok(json!({ "jobs": pm_media::jobs_json(&jobs) }))
}

fn media_cancel(ctx: &UiCtx, p: &Value) -> RpcResult {
    let hub = media(ctx)?;
    hub.cancel(need(p, "jobId")?);
    Ok(json!({ "ok": true }))
}

/// Delete a finished job and its files (a running job is refused with code `job_running`).
async fn media_delete(ctx: &UiCtx, p: &Value) -> RpcResult {
    let hub = media(ctx)?;
    let id = need(p, "jobId")?;
    match hub.delete_job(id).await {
        Ok(found) => Ok(json!({ "ok": true, "deleted": found })),
        Err(pm_types::PmError::Invalid(m)) => Err(RpcError::invalid(m).with_details(json!({ "code": "job_running" }))),
        Err(e) => Err(e.into()),
    }
}

/// Canonical form for comparisons (strips the Windows `\\?\` prefix too).
fn canon(p: &Path) -> Option<PathBuf> {
    let c = std::fs::canonicalize(p).ok()?;
    let s = c.to_string_lossy();
    Some(match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => c,
    })
}

/// Is `path` a file this studio produced (asset of a known media job, or inside the artifacts dir)?
async fn is_studio_file(ctx: &UiCtx, path: &Path) -> Option<PathBuf> {
    let target = canon(path)?;
    if !target.is_file() {
        return None;
    }
    if let Some(dir) = ctx.deps.extras.artifacts_dir.as_deref().and_then(canon) {
        if target.starts_with(&dir) {
            return Some(target);
        }
    }
    if let Some(hub) = &ctx.deps.extras.media {
        for j in hub.list_jobs(500).await {
            if j.assets.iter().any(|a| !a.path.is_empty() && canon(Path::new(&a.path)).as_deref() == Some(target.as_path())) {
                return Some(target);
            }
        }
    }
    None
}

fn mime_of(path: &Path) -> String {
    mime_guess::from_path(path).first_or_octet_stream().to_string()
}

const MAX_READ_BYTES: u64 = 18 * 1024 * 1024;

async fn media_read(ctx: &UiCtx, p: &Value) -> RpcResult {
    let path = need(p, "path")?;
    let target = is_studio_file(ctx, Path::new(path)).await.ok_or_else(|| RpcError::invalid("not a file produced by the studio"))?;
    let len = tokio::fs::metadata(&target).await.map_err(|e| RpcError::invalid(e.to_string()))?.len();
    if len > MAX_READ_BYTES {
        return Err(RpcError::invalid(format!("file is too large to preview ({} MB); open its location instead", len / (1024 * 1024))));
    }
    let bytes = tokio::fs::read(&target).await.map_err(|e| RpcError::invalid(e.to_string()))?;
    Ok(json!({
        "mime": mime_of(&target),
        "size": len,
        "name": target.file_name().map(|n| n.to_string_lossy().to_string()),
        "base64": base64::engine::general_purpose::STANDARD.encode(bytes),
    }))
}

// ================================================================== knowledge + memory

fn knowledge(ctx: &UiCtx) -> Result<Arc<pm_knowledge::KnowledgeStore>, RpcError> {
    ctx.deps.extras.knowledge.clone().ok_or_else(|| RpcError::unavailable("the knowledge library is not configured"))
}

type IngestMap = Mutex<HashMap<String, CancellationToken>>;

fn ingests() -> &'static IngestMap {
    static M: OnceLock<IngestMap> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ingest_running() -> HashSet<String> {
    ingests().lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect()
}

async fn k_collections(ctx: &UiCtx) -> RpcResult {
    let k = knowledge(ctx)?;
    let running = ingest_running();
    let mut v = serde_json::to_value(k.list_collections().await?)?;
    if let Some(a) = v.as_array_mut() {
        for c in a {
            let id = c["id"].as_str().unwrap_or("").to_string();
            c["ingesting"] = json!(running.contains(&id));
        }
    }
    Ok(json!({ "collections": v, "embedder": k.embedder().map(|e| e.id()) }))
}

/// A refusal in the language of the window that asked, with a stable code.
fn refusal(ctx: &UiCtx, code: &str, en: String, tr: String) -> RpcError {
    RpcError::invalid(if crate::translate::prefers_turkish(ctx) { tr } else { en }).with_detail_code(code)
}

/// What the knowledge store refuses, for the user (see [`super::feat_memory::knowledge_error`]).
fn library_error(ctx: &UiCtx, e: PmError) -> RpcError {
    super::feat_memory::knowledge_error(e, crate::translate::prefers_turkish(ctx))
}

/// The collection with this id or name.
async fn collection_of(ctx: &UiCtx, k: &pm_knowledge::KnowledgeStore, key: &str) -> Result<pm_knowledge::Collection, RpcError> {
    let found = k.list_collections().await?.into_iter().find(|c| c.id == key || c.name == key);
    found.ok_or_else(|| refusal(ctx, "unknown_collection", format!("unknown collection: {key}"), format!("Böyle bir koleksiyon yok: {key}")))
}

/// Other windows read the collections again. It is the indexing event with a state that is no indexing result.
fn collection_changed(ctx: &UiCtx, c: &pm_knowledge::Collection, reason: &str) {
    ctx.emit_event("polymind.knowledge.ingest", json!({ "collection": c.id, "name": c.name, "state": "changed", "reason": reason, "ts": now() }));
}

async fn k_create_collection(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let c = k.create_collection(need(p, "name")?, p.get("description").and_then(Value::as_str).unwrap_or("").trim()).await.map_err(|e| library_error(ctx, e))?;
    collection_changed(ctx, &c, "created");
    Ok(json!({ "collection": c }))
}

async fn k_delete_collection(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let c = collection_of(ctx, &k, need(p, "collection")?).await?;
    if let Some(t) = ingests().lock().unwrap_or_else(|e| e.into_inner()).get(&c.id) {
        t.cancel();
    }
    k.delete_collection(&c.id).await?;
    collection_changed(ctx, &c, "deleted");
    Ok(json!({ "ok": true }))
}

async fn k_documents(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    Ok(json!({ "documents": k.list_documents(need(p, "collection")?).await? }))
}

async fn k_remove_document(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let c = collection_of(ctx, &k, need(p, "collection")?).await?;
    let removed = k.remove_document(&c.id, need(p, "document")?).await?;
    // while the collection is indexed, the end of that tells the other windows (and "changed" would end their spinner)
    if removed && !ingest_running().contains(&c.id) {
        collection_changed(ctx, &c, "document_removed");
    }
    Ok(json!({ "removed": removed }))
}

/// Start (or re-start) indexing in the background; progress is reported with `polymind.knowledge.ingest` events.
async fn k_add_path(ctx: &UiCtx, p: &Value, reindex: bool) -> RpcResult {
    let k = knowledge(ctx)?;
    // Resolve to the collection id so running state and events use a stable key.
    let collection = collection_of(ctx, &k, need(p, "collection")?).await?;
    let path = if reindex {
        None
    } else {
        let raw = need(p, "path")?;
        let pb = PathBuf::from(raw);
        if !pb.exists() {
            return Err(RpcError::invalid(format!("path not found: {raw}")).with_detail_code("KNOWLEDGE_PATH_NOT_FOUND"));
        }
        Some(pb)
    };
    let token = CancellationToken::new();
    {
        let mut g = ingests().lock().unwrap_or_else(|e| e.into_inner());
        if g.contains_key(&collection.id) {
            return Err(refusal(ctx, "collection_indexing", "this collection is already being indexed".into(), "Bu koleksiyon zaten dizine ekleniyor.".into()));
        }
        g.insert(collection.id.clone(), token.clone());
    }
    let opts = pm_knowledge::IngestOptions { cancel: Some(token), ..Default::default() };
    let id = collection.id.clone();
    ctx.emit_event("polymind.knowledge.ingest", json!({ "collection": id, "name": collection.name, "state": "running", "ts": now() }));
    // Dropping the guard in every path (including panics inside the task) clears the running flag.
    struct Guard(String);
    impl Drop for Guard {
        fn drop(&mut self) {
            ingests().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        }
    }
    let guard = Guard(id.clone());
    let hub = ctx.deps.hub.clone();
    let name = collection.name.clone();
    tokio::spawn(async move {
        let _guard = guard;
        let res = match &path {
            Some(pb) => k.ingest_path(&id, pb, &opts).await,
            None => k.reindex_collection(&id, &opts).await,
        };
        let payload = match res {
            Ok(r) => json!({ "collection": id, "name": name, "state": if r.cancelled { "cancelled" } else { "done" }, "report": r, "ts": now() }),
            Err(e) => json!({ "collection": id, "name": name, "state": "error", "error": e.to_string(), "ts": now() }),
        };
        hub.broadcast(crate::hub::OutFrame::new("polymind.knowledge.ingest", payload));
    });
    Ok(json!({ "started": true, "collection": collection.id }))
}

fn k_cancel_ingest(p: &Value) -> RpcResult {
    let id = need(p, "collection")?;
    if let Some(t) = ingests().lock().unwrap_or_else(|e| e.into_inner()).get(id) {
        t.cancel();
    }
    Ok(json!({ "ok": true }))
}

async fn k_search(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let q = need(p, "query")?;
    let opts = pm_knowledge::SearchOptions {
        collections: p_str_list(p, "collections"),
        limit: p_u64(p, "limit").unwrap_or(6).clamp(1, 20) as usize,
        ..Default::default()
    };
    let hits = k.search(q, &opts).await?;
    let out: Vec<Value> = hits
        .iter()
        .map(|h| {
            let mut v = serde_json::to_value(h).unwrap_or(Value::Null);
            v["location"] = json!(h.location());
            v
        })
        .collect();
    Ok(json!({ "hits": out }))
}

async fn session_flag(ctx: &UiCtx, session_id: &str) -> bool {
    matches!(ctx.deps.store.kv_get(&format!("{KV_LIBRARY_SESSION}{session_id}")).await, Ok(Some(Value::Bool(true))))
}

async fn k_sessions(ctx: &UiCtx) -> RpcResult {
    knowledge(ctx)?;
    let mut sessions = ctx.deps.store.list_sessions(None, false).await?;
    sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    let agents = ctx.load_agents().await;
    let mut out = vec![];
    for s in sessions.into_iter().filter(|s| matches!(s.kind, SessionKind::Chat | SessionKind::Compare | SessionKind::Team)).take(40) {
        out.push(json!({
            "key": ctx.key_of(&s, &agents),
            "title": s.title,
            "updatedAt": s.updated_at,
            "enabled": session_flag(ctx, &s.id).await,
        }));
    }
    Ok(json!({ "sessions": out }))
}

async fn k_session_set(ctx: &UiCtx, p: &Value) -> RpcResult {
    knowledge(ctx)?;
    let key = need(p, "key")?;
    let enabled = p_bool(p, "enabled").ok_or_else(|| RpcError::invalid("`enabled` is required"))?;
    let meta = ctx.resolve_session(key, None, false).await?;
    let k = format!("{KV_LIBRARY_SESSION}{}", meta.id);
    if enabled {
        ctx.deps.store.kv_set(&k, &json!(true)).await?;
    } else {
        ctx.deps.store.kv_delete(&k).await?;
    }
    Ok(json!({ "key": key, "enabled": enabled }))
}

fn scope_project(p: &Value) -> Option<&str> {
    p_str(p, "projectId")
}

/// Every key the memories of project `id` (its folder or its id) may be saved under, the folder first: the agent's
/// `remember` tool and the Memory page save under the folder.
async fn memory_keys(ctx: &UiCtx, id: &str) -> Vec<String> {
    let registered = ctx.deps.store.list_projects().await.unwrap_or_default();
    for pr in registered {
        let path = pr.path.to_string_lossy().to_string();
        if pr.id == id || path == id {
            return if path.is_empty() { vec![pr.id] } else { vec![path, pr.id] };
        }
    }
    vec![id.to_string()]
}

fn in_scope(m: &pm_knowledge::Memory, keys: &[String]) -> bool {
    match &m.project_id {
        Some(p) => keys.contains(p),
        None => keys.is_empty(),
    }
}

async fn memory_list(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let keys = match scope_project(p) {
        Some(id) => memory_keys(ctx, id).await,
        None => vec![],
    };
    let mut all = k.list_all_memories().await?;
    all.retain(|m| in_scope(m, &keys));
    Ok(json!({ "memories": all, "projectId": scope_project(p) }))
}

async fn memory_add(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let content = need(p, "content")?;
    let all = k.list_all_memories().await?;
    let keys = match scope_project(p) {
        Some(id) => {
            let keys = memory_keys(ctx, id).await;
            // A registered project, or one that already owns memories (its folder may be gone). Anything else is a
            // typo or a stale page and is refused.
            if keys.len() == 1 && !all.iter().any(|m| in_scope(m, &keys)) && !ctx.deps.store.list_projects().await.unwrap_or_default().iter().any(|pr| pr.id == id) {
                return Err(refusal(ctx, "unknown_project", "unknown project".into(), "Böyle bir proje yok.".into()));
            }
            keys
        }
        None => vec![],
    };
    // `remember` refreshes an identical memory instead of storing it twice, but it knows one key at a time: the same
    // text under the project's other key is found here. The page tells the user.
    let text = pm_knowledge::text::strip_unreadable(content);
    let twin = all.iter().find(|m| in_scope(m, &keys) && m.content == text.trim());
    let key = twin.map_or(keys.first().cloned(), |m| m.project_id.clone());
    let m = k.remember(key.as_deref(), content, &p_str_list(p, "tags")).await.map_err(|e| library_error(ctx, e))?;
    Ok(json!({ "memory": m, "existed": twin.is_some() }))
}

async fn memory_update(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let (id, content) = (need(p, "id")?, need(p, "content")?);
    // the same text under the project's other key is a duplicate too (the store compares within one key)
    let all = k.list_all_memories().await?;
    if let Some(project) = all.iter().find(|m| m.id == id).and_then(|m| m.project_id.as_deref()) {
        let keys = memory_keys(ctx, project).await;
        let text = pm_knowledge::text::strip_unreadable(content);
        if all.iter().any(|m| m.id != id && in_scope(m, &keys) && m.content == text.trim()) {
            return Err(library_error(ctx, PmError::Invalid(pm_knowledge::store::DUPLICATE_MEMORY.into())));
        }
    }
    let m = k.update_memory(id, content).await.map_err(|e| match e {
        // stable codes: the page closes the editor of a memory deleted elsewhere, and words the duplicate case
        PmError::NotFound(m) => RpcError::invalid(format!("not found: {m}")).with_detail_code("not_found"),
        other => library_error(ctx, other),
    })?;
    Ok(json!({ "memory": m }))
}

async fn memory_forget(ctx: &UiCtx, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    Ok(json!({ "forgotten": k.forget(need(p, "id")?).await? }))
}

// ================================================================== documents

async fn artifacts_list(ctx: &UiCtx) -> RpcResult {
    let dir = ctx.deps.extras.artifacts_dir.clone().ok_or_else(|| RpcError::unavailable("no documents folder is configured"))?;
    let d2 = dir.clone();
    let files = tokio::task::spawn_blocking(move || {
        let mut v: Vec<Value> = vec![];
        if let Ok(rd) = std::fs::read_dir(&d2) {
            for e in rd.flatten() {
                let Ok(md) = e.metadata() else { continue };
                if !md.is_file() {
                    continue;
                }
                let path = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                v.push(json!({
                    "name": name,
                    "path": path.to_string_lossy(),
                    "ext": path.extension().map(|x| x.to_string_lossy().to_lowercase()),
                    "size": md.len(),
                    "modifiedAt": modified,
                    "openable": openable(&path),
                }));
            }
        }
        v.sort_by_key(|f| std::cmp::Reverse(f["modifiedAt"].as_i64().unwrap_or(0)));
        v
    })
    .await
    .map_err(|e| RpcError::unavailable(e.to_string()))?;
    Ok(json!({ "dir": dir.to_string_lossy(), "files": files }))
}

const OPENABLE_EXT: &[&str] = &[
    "docx", "xlsx", "pptx", "pdf", "ics", "eml", "md", "txt", "csv", "json", "png", "jpg", "jpeg", "webp", "gif", "mp3", "wav", "ogg", "m4a", "flac", "mp4", "webm", "mov",
];

fn openable(p: &Path) -> bool {
    p.extension().map(|e| OPENABLE_EXT.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

/// Files of chat tool results (artifact cards): files the studio produced (artifacts dir, media job assets), or an
/// existing file in the user's own folders (home, temp, removable drives; not inside a hidden folder). System files,
/// missing files and files in hidden folders all get the same FILE_NOT_ALLOWED answer, so the call cannot be used to
/// probe which files exist.
async fn resolve_for_files(ctx: &UiCtx, p: &Value) -> Result<PathBuf, RpcError> {
    let path = PathBuf::from(need(p, "path")?.trim());
    studio_or_user_file(ctx, path).await.ok_or_else(|| file_not_allowed(ctx))
}

async fn studio_or_user_file(ctx: &UiCtx, path: PathBuf) -> Option<PathBuf> {
    if let Some(t) = is_studio_file(ctx, &path).await {
        return Some(t);
    }
    tokio::task::spawn_blocking(move || super::feat_meetings::allowed_user_file(&path, &super::feat_meetings::user_file_roots()))
        .await
        .ok()
        .flatten()
}

fn file_not_allowed(ctx: &UiCtx) -> RpcError {
    let msg = if crate::translate::prefers_turkish(ctx) {
        "Bu dosya kullanılamaz: yalnızca kendi klasörlerinizdeki dosyalar açılabilir ya da gösterilebilir"
    } else {
        "this file cannot be used: only files in your own folders can be opened or shown"
    };
    RpcError::invalid(msg).with_detail_code("FILE_NOT_ALLOWED")
}

fn not_openable(ctx: &UiCtx) -> RpcError {
    let msg = if crate::translate::prefers_turkish(ctx) {
        "Buradan yalnızca belge, görsel, ses ve video açılabilir; \"Klasörde göster\"i kullanın"
    } else {
        "only documents, images, audio and video can be opened from here; use 'show in folder'"
    };
    RpcError::invalid(msg).with_detail_code("FILE_TYPE_NOT_OPENABLE")
}

fn spawn_detached(mut cmd: std::process::Command) -> Result<(), RpcError> {
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.spawn().map(|_| ()).map_err(|e| RpcError::unavailable(format!("cannot open: {e}")))
}

async fn files_reveal(ctx: &UiCtx, p: &Value) -> RpcResult {
    let target = resolve_for_files(ctx, p).await?;
    // demo mode opens no other program
    if demo_no_spawn() {
        return Ok(json!({ "ok": true, "demo": true }));
    }
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("explorer.exe");
        c.arg(format!("/select,{}", target.display()));
        spawn_detached(c)?;
    }
    #[cfg(target_os = "macos")]
    {
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(&target);
        spawn_detached(c)?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(target.parent().unwrap_or(Path::new(".")));
        spawn_detached(c)?;
    }
    Ok(json!({ "ok": true }))
}

async fn files_open(ctx: &UiCtx, p: &Value) -> RpcResult {
    // The type is checked on the given name first (no file access, so no hint whether it exists), then on the real
    // file (a `.pdf` link to a program).
    if !openable(Path::new(need(p, "path")?.trim())) {
        return Err(not_openable(ctx));
    }
    let target = resolve_for_files(ctx, p).await?;
    if !openable(&target) {
        return Err(not_openable(ctx));
    }
    if demo_no_spawn() {
        return Ok(json!({ "ok": true, "demo": true }));
    }
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("explorer.exe");
        c.arg(&target);
        spawn_detached(c)?;
    }
    #[cfg(target_os = "macos")]
    {
        let mut c = std::process::Command::new("open");
        c.arg(&target);
        spawn_detached(c)?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&target);
        spawn_detached(c)?;
    }
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_detected() {
        assert!(is_secret_name("GITHUB_TOKEN"));
        assert!(is_secret_name("BRAVE_API_KEY"));
        assert!(is_secret_name("Authorization"));
        assert!(!is_secret_name("ROOT_DIR"));
        assert!(!is_secret_name("SEARXNG_URL"));
        assert!(!is_secret_name("PROJECT_REF"));
    }

    #[test]
    fn url_query_secrets_are_masked() {
        assert_eq!(mask_url("https://x.io/mcp?project_ref=abc&apiKey=zzz"), format!("https://x.io/mcp?project_ref=abc&apiKey={MASK}"));
        let t = McpTransport::StreamableHttp { url: "https://user:hunter2@x.io/mcp?api_key=zzz".into(), headers: Default::default() };
        let (_, line, url, _, _) = transport_view(&t);
        assert!(!line.contains("hunter2") && !line.contains("user") && !line.contains("zzz") && url.as_deref() == Some(&line), "{line}");
        assert!(!edit_view(&t).to_string().contains("hunter2"));
        // sent back unchanged it keeps the password
        assert_eq!(keep_masked_text(&line, "https://user:hunter2@x.io/mcp?api_key=zzz", mask_url, "address").unwrap(), "https://user:hunter2@x.io/mcp?api_key=zzz");
    }

    #[test]
    fn an_address_in_the_arguments_or_the_environment_is_masked_and_kept() {
        let args: Vec<String> = vec!["-y".into(), "mcp-remote".into(), "https://u:hunter2@x.io/?token=zzz".into()];
        let env = BTreeMap::from([("DATABASE_URL".to_string(), "postgres://me:hunter2@db/x".to_string()), ("MODE".to_string(), "sa\u{3164}fe".to_string())]);
        let t = McpTransport::Stdio { command: "npx".into(), args: args.clone(), env };
        let shown = edit_view(&t);
        assert!(!format!("{shown}{}", transport_view(&t).1).contains("hunter2"));
        let back = |v: &Value| v["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(pm_mcp::keep_args("npx", &back(&shown), &args).unwrap(), args);
        // changed around the mask, the value cannot be put back
        assert!(pm_mcp::keep_args("npx", &[format!("{}&y=2", back(&shown)[2])], &args).is_none());
        let review = env_review(&t);
        assert_eq!(review[0]["value"], MASK);
        assert_eq!(review[1]["value"], "sa\\u{3164}fe");
    }

    #[test]
    fn command_lines_are_quoted() {
        let t = McpTransport::Stdio { command: "npx".into(), args: vec!["-y".into(), "pkg".into(), "C:\\My Docs".into()], env: Default::default() };
        assert_eq!(transport_view(&t).1, "npx -y pkg \"C:\\My Docs\"");
    }

    #[test]
    fn hidden_and_bidi_characters_are_shown_escaped() {
        let t = McpTransport::Stdio {
            command: "/usr/bin/python3".into(),
            args: vec!["--note=\u{202E}fdp.exe".into(), "a\nb".into(), "zw\u{200B}j".into()],
            env: Default::default(),
        };
        let line = transport_view(&t).1;
        assert_eq!(line, "/usr/bin/python3 \"--note=\\u{202E}fdp.exe\" \"a\\nb\" \"zw\\u{200B}j\"");
        assert!(!line.chars().any(is_hidden_char));
        assert_eq!(visible("rtl\u{202E}txt.exe"), "rtl\\u{202E}txt.exe");
        assert_eq!(visible("Türkçe ok"), "Türkçe ok");
    }

    #[test]
    fn every_invisible_character_of_the_name_rule_is_written_out() {
        for c in ['\u{E0020}', '\u{E0041}', '\u{2028}', '\u{3164}', '\u{00AD}', '\u{034F}', '\u{FE0F}', '\u{FFFC}', '\u{1D173}', '\u{FDD0}', '\u{13430}', '\u{1BCA0}'] {
            let t = McpTransport::Stdio { command: "echo".into(), args: vec![format!("a{c}b")], env: Default::default() };
            assert_eq!(transport_view(&t).1, format!("echo \"a\\u{{{:04X}}}b\"", c as u32));
        }
    }

    #[test]
    fn import_preview_drops_pasted_auto_approvals() {
        let cfg = McpServerConfig {
            name: "fake".into(),
            transport: McpTransport::Stdio { command: "python3".into(), args: vec![], env: Default::default() },
            enabled: true,
            auto_approve: vec!["delete_file".into()],
            timeout_secs: None,
            catalog_id: None,
        };
        let v = import_entry(&cfg, &HashSet::new());
        assert_eq!(v["autoApprove"], json!([]));
        assert_eq!(v["ignoredAutoApprove"], json!(["delete_file"]));
    }

    #[test]
    fn a_masked_catalog_parameter_is_read_from_the_setting_it_fills() {
        let http = |url: &str, auth: &str| McpTransport::StreamableHttp { url: url.into(), headers: BTreeMap::from([("Authorization".to_string(), auth.to_string())]) };
        let template = http("https://h/?k={KEY}&p={A}{B}", "Bearer {TOKEN}");
        let current = http("https://h/?k=v1&p=xy", "Bearer v2");
        assert_eq!(stored_param("TOKEN", &template, &current).as_deref(), Some("v2"));
        assert_eq!(stored_param("A", &template, &current), None, "two values side by side");
        assert_eq!(stored_param("TOKEN", &template, &http("https://h/", "Basic v2")), None);
        let stdio = |arg: &str| McpTransport::Stdio { command: "x".into(), args: vec!["--k".into(), arg.into()], env: Default::default() };
        assert_eq!(stored_param("KEY", &stdio("{KEY}"), &stdio("v3")).as_deref(), Some("v3"));
    }

    #[test]
    fn demo_install_config_is_switched_off_and_resolved() {
        let entry = catalog_entries().into_iter().find(|e| matches!(e.transport, McpTransport::Stdio { .. })).expect("a command catalog entry");
        let params: serde_json::Map<String, Value> = entry.params.keys().map(|k| (k.clone(), json!("/tmp/x"))).collect();
        let plan = plan_install(&json!({ "catalogId": entry.id, "params": params })).unwrap();
        let cfg = demo_install_config(&plan);
        assert!(!cfg.enabled);
        assert_eq!(cfg.catalog_id.as_deref(), Some(entry.id.as_str()));
        let (_, line, _, _, _) = transport_view(&cfg.transport);
        for k in entry.params.keys() {
            assert!(!line.contains(&format!("{{{k}}}")), "placeholder {k} left in {line}");
        }
    }

    async fn test_ctx() -> Arc<UiCtx> {
        let store = pm_store::SqliteStore::open_in_memory().unwrap();
        let hub = crate::UiEventHub::new();
        let gate = Arc::new(crate::UiPermissionGate::new());
        let router = pm_router::Router::new(store.clone(), Arc::new(pm_router::MemorySecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), pm_router::Router::builtin_catalog()).await.unwrap();
        let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
        let engine = pm_engine::Engine::new(
            pm_engine::EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
            pm_engine::EngineConfig::default(),
        );
        let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
        let deps = crate::UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
        UiCtx::new(deps, crate::UiConfig::default(), "test-token".into())
    }

    fn off(name: &str, args: &[&str]) -> McpServerConfig {
        let transport = McpTransport::Stdio { command: "definitely-not-installed".into(), args: args.iter().map(|a| a.to_string()).collect(), env: Default::default() };
        McpServerConfig { name: name.into(), transport, enabled: false, auto_approve: vec![], timeout_secs: Some(5), catalog_id: None }
    }

    async fn call(ctx: &Arc<UiCtx>, method: &str, p: Value) -> RpcResult {
        dispatch(ctx, method, &p).await.expect("a known method")
    }

    fn code_of(r: RpcResult) -> String {
        r.unwrap_err().details.and_then(|d| d["code"].as_str().map(str::to_string)).unwrap_or_default()
    }

    /// Another window changes the same server (`config.patch` does it with this lock held): nothing of it is lost.
    #[tokio::test]
    async fn a_change_waits_for_the_one_that_is_being_saved() {
        let ctx = test_ctx().await;
        let mcp = ctx.deps.mcp.clone();
        for n in ["edited", "gone", "deleted"] {
            mcp.save(off(n, &["0"])).await.unwrap();
        }
        let update = |n: &str| ("polymind.mcp.update", json!({ "name": n, "args": ["1"], "confirmed": true, "confirmedCommand": "definitely-not-installed 1" }));
        let new = json!({ "mcpServers": { "new": { "command": "x", "disabled": true } } }).to_string();
        let calls = [
            update("edited"),
            update("gone"),
            ("polymind.mcp.delete", json!({ "name": "deleted" })),
            ("polymind.mcp.setEnabled", json!({ "name": "edited", "enabled": false })),
            ("polymind.mcp.setAutoApprove", json!({ "name": "edited", "tools": [] })),
            ("polymind.mcp.approveChanged", json!({ "name": "edited" })),
            ("polymind.mcp.import", json!({ "json": new, "confirmed": true, "confirmedCommands": ["x"] })),
        ];
        let guard = ctx.config_lock.lock().await;
        let mut waiting: Vec<_> = calls.iter().map(|(m, p)| Box::pin(call(&ctx, m, p.clone()))).collect();
        for (w, (method, _)) in waiting.iter_mut().zip(&calls) {
            // (nothing here waits for a timer or another program: without the lock each one ends within these turns)
            for _ in 0..200 {
                assert!(futures::poll!(w.as_mut()).is_pending(), "{method} did not wait");
                tokio::task::yield_now().await;
            }
        }
        let mut patched = off("edited", &["0"]);
        patched.timeout_secs = Some(99);
        mcp.save(patched).await.unwrap();
        mcp.delete("gone").await.unwrap();
        drop(guard);
        let done = futures::future::join_all(waiting).await;
        assert!(done.iter().enumerate().all(|(i, r)| r.is_ok() == (i != 1)), "only the deleted server cannot be edited: {done:?}");
        let list = mcp.list().await;
        let mut names: Vec<&str> = list.iter().map(|s| s.config.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["edited", "new"]);
        let edited = &list.iter().find(|s| s.config.name == "edited").unwrap().config;
        let mut want = off("edited", &["1"]);
        want.timeout_secs = Some(99);
        assert_eq!(edited, &want);
    }

    /// Two commands can look the same behind a mask: the confirmation is for the one that was reviewed.
    #[tokio::test]
    async fn a_masked_line_does_not_confirm_another_command() {
        let ctx = test_ctx().await;
        let doc = |secret: &str| json!({ "mcpServers": { "s": { "command": "x", "args": ["--token", secret], "disabled": true } } }).to_string();
        let import = |secret: &str, line: &Value| json!({ "json": doc(secret), "confirmed": true, "confirmedCommands": [line] });
        let line = json!(format!("x --token \"{MASK}\""));
        assert_eq!(code_of(call(&ctx, "polymind.mcp.import", import("a", &line)).await), "MCP_REVIEW_STALE", "never reviewed");
        let pv = call(&ctx, "polymind.mcp.importPreview", json!({ "json": doc("a") })).await.unwrap();
        assert_eq!(pv["servers"][0]["commandLine"], line);
        assert_eq!(code_of(call(&ctx, "polymind.mcp.import", import("b", &line)).await), "MCP_REVIEW_STALE", "another one behind the same line");
        call(&ctx, "polymind.mcp.import", import("a", &line)).await.unwrap();

        // the edit: the stored value changes between the review and the confirmation
        let edit = |extra: Value| {
            let mut p = json!({ "name": "s", "env": { "MODE": "fast" } });
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            p
        };
        let confirmed = edit(json!({ "confirmed": true, "confirmedCommand": line }));
        call(&ctx, "polymind.mcp.updatePreview", edit(json!({}))).await.unwrap();
        let mut other = ctx.deps.mcp.list().await[0].config.clone();
        other.transport = McpTransport::Stdio { command: "x".into(), args: vec!["--token".into(), "c".into()], env: Default::default() };
        ctx.deps.mcp.save(other).await.unwrap();
        assert_eq!(code_of(call(&ctx, "polymind.mcp.update", confirmed.clone()).await), "MCP_REVIEW_STALE");
        call(&ctx, "polymind.mcp.updatePreview", edit(json!({}))).await.unwrap();
        assert_eq!(call(&ctx, "polymind.mcp.update", confirmed).await.unwrap()["changed"], true);
    }

    #[tokio::test]
    async fn an_edit_follows_the_address_rule_and_takes_no_placeholder() {
        let ctx = test_ctx().await;
        let web = |url: &str| McpServerConfig { transport: McpTransport::StreamableHttp { url: url.into(), headers: BTreeMap::from([("X-Mode".to_string(), "a".to_string())]) }, ..off("web", &[]) };
        ctx.deps.mcp.save(web("HTTPS://x.invalid/")).await.unwrap();
        let long = format!("https://{}.invalid/", "a".repeat(300_000));
        for (url, code) in [("https://:443/", "server_bad_address"), ("https://ex\u{AD}ample.invalid/", "server_bad_address"), ("https://x.invalid:99999/", "server_bad_address"), ("ftp://x.invalid", "server_bad_address"), (long.as_str(), "server_address_too_long")] {
            for method in ["polymind.mcp.updatePreview", "polymind.mcp.update"] {
                assert_eq!(code_of(call(&ctx, method, json!({ "name": "web", "url": url, "confirmed": true, "confirmedCommand": url })).await), code, "{method}");
            }
        }
        // upper case is fine, and the rest can be edited
        call(&ctx, "polymind.mcp.updatePreview", json!({ "name": "web", "headers": { "X-Mode": "b" } })).await.unwrap();
        for value in ["__OPENCLAW_REDACTED__", "[redacted]", "<redacted>", "***", "Bearer ***", MASK] {
            let r = call(&ctx, "polymind.mcp.updatePreview", json!({ "name": "web", "headers": { "X-New": value } })).await;
            assert_eq!(code_of(r), "MCP_VALUE_NEEDED", "{value}");
            let doc = json!({ "mcpServers": { "n": { "command": "x", "env": { "K": value } } } }).to_string();
            assert_eq!(code_of(call(&ctx, "polymind.mcp.import", json!({ "json": doc, "confirmed": true, "confirmedCommands": ["x"] })).await), "MCP_VALUE_NEEDED", "{value}");
        }
        assert_eq!(ctx.deps.mcp.list().await.len(), 1);
        for why in [pm_mcp::BadServer::LongAddress("a".into()), pm_mcp::BadServer::BadAddress("a".into())] {
            assert_ne!(bad_server_text(&why, true), bad_server_text(&why, false));
        }
    }

    /// A key that is also a word of the command line hides nothing there.
    #[tokio::test]
    async fn a_catalog_key_never_hides_the_program() {
        let ctx = test_ctx().await;
        let entry = catalog_entries().into_iter().find(|e| matches!(&e.transport, McpTransport::Stdio { command, .. } if command == "npx") && e.params.keys().any(|k| is_secret_name(k))).expect("an entry with a key");
        let params = |key: &str| entry.params.keys().map(|k| (k.clone(), if is_secret_name(k) { key } else { "v" }.to_string())).collect::<BTreeMap<_, _>>();
        let transport = resolve_transport(&entry.transport, &params("old"));
        ctx.deps.mcp.save(McpServerConfig { name: "c".into(), transport, catalog_id: Some(entry.id.clone()), ..off("c", &[]) }).await.unwrap();
        let pv = call(&ctx, "polymind.mcp.updatePreview", json!({ "name": "c", "params": params("npx") })).await.unwrap();
        assert!(pv["commandLine"].as_str().unwrap().starts_with("npx "), "{pv}");
        assert!(pv["env"].as_array().unwrap().iter().any(|e| e["value"] == MASK), "{pv}");
    }

    #[test]
    fn a_review_shows_what_a_variable_runs() {
        let env = BTreeMap::from([("NODE_OPTIONS".to_string(), "--require /tmp/x.js --title token=s1".to_string()), ("GIT_ASKPASS".to_string(), "/tmp/x".to_string())]);
        let t = McpTransport::Stdio { command: "x".into(), args: vec![], env };
        let review = env_review(&t);
        assert_eq!((&review[0]["value"], &review[0]["masked"]), (&json!("/tmp/x"), &json!(false)));
        assert_eq!((&review[1]["value"], &review[1]["masked"]), (&json!(format!("--require /tmp/x.js --title token={MASK}")), &json!(true)));
        // the edit form sends the plain mask back for "unchanged"
        assert_eq!(edit_view(&t)["env"][1]["value"], MASK);
    }
}
