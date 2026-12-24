//! Coding-agent features: folder projects, Plan/Act, auto-approve, checkpoints, sub-chats, model compare, mentions.
//!
//! Polymind-only methods (`polymind.*`):
//! * `polymind.projects.pickFolder`  native folder dialog hook (always `{unsupported:true}` in the browser; the
//!   Tauri shell can later answer `{path}` here without any UI change)
//! * `polymind.projects.recent`      recently opened folders
//! * `polymind.mode.get|set`         Plan/Act + the separate plan model
//! * `polymind.autoApprove.get|set`  Cline-style auto-approve matrix, global or per session
//! * `polymind.checkpoints.list|diff|restore`
//! * `polymind.compare.start|get`    one prompt to 2..4 models, rendered as columns
//!
//! OpenClaw methods the stock UI already has a surface for, served from here because they have no other home:
//! * `fs.listDir`        folder browser of the Projects page / new-chat folder picker
//! * `sessions.fork`     "branch from this message" (becomes a Polymind sub-chat)
//! * `users.mentionable` the composer `@` menu, fed with agents and model aliases

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pm_types::*;
use serde_json::{json, Map, Value};

use crate::convert::{parse_target, target_to_string};
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::send::{send_message, SendRequest};
use crate::wire::*;
use super::feat_access::roles::{KV_ASSIGN, KV_ROLES};
use super::sessions::{folder_param, forget_chat, lock_parent, lock_rules, only_fields, project_param, say, set_rules_from, RulesFrom, KV_RULES_FROM};

pub const METHODS: &[&str] = &[
    "polymind.projects.pickFolder",
    "polymind.projects.recent",
    "polymind.mode.get",
    "polymind.mode.set",
    "polymind.autoApprove.get",
    "polymind.autoApprove.set",
    "polymind.autoApprove.revokeGrant",
    "polymind.checkpoints.list",
    "polymind.checkpoints.diff",
    "polymind.checkpoints.restore",
    "polymind.compare.start",
    "polymind.compare.get",
    // OpenClaw names handled here (see module docs).
    "fs.listDir",
    "sessions.fork",
    "users.mentionable",
];

/// Does this module serve `method`? Used by the core router for the non-`polymind.` names above.
pub fn handles(method: &str) -> bool {
    METHODS.contains(&method)
}

async fn projects_pick_folder(ctx: &Arc<UiCtx>) -> RpcResult {
    let Some(picker) = ctx.deps.extras.folder_picker.clone() else {
        return Ok(json!({ "unsupported": true }));
    };
    match picker.pick_folder().await {
        Ok(Some(path)) => Ok(json!({ "path": path.to_string_lossy() })),
        Ok(None) => Ok(json!({ "cancelled": true })),
        Err(e) => Err(RpcError::unavailable(format!("folder dialog failed: {e}"))),
    }
}

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "polymind.projects.pickFolder" => projects_pick_folder(ctx).await,
        "polymind.projects.recent" => projects_recent(ctx).await,
        "polymind.mode.get" => mode_get(ctx, p).await,
        "polymind.mode.set" => mode_set(ctx, p).await,
        "polymind.autoApprove.get" => auto_approve_get(ctx, p).await,
        "polymind.autoApprove.set" => auto_approve_set(ctx, p).await,
        "polymind.autoApprove.revokeGrant" => auto_approve_revoke(ctx, p).await,
        "polymind.checkpoints.list" => checkpoints_list(ctx, p).await,
        "polymind.checkpoints.diff" => checkpoints_diff(ctx, p).await,
        "polymind.checkpoints.restore" => checkpoints_restore(ctx, p).await,
        "polymind.compare.start" => compare_start(ctx, p).await,
        "polymind.compare.get" => compare_get(ctx, p).await,
        "fs.listDir" => fs_list_dir(p).await,
        "sessions.fork" => sessions_fork(ctx, p).await,
        "users.mentionable" => users_mentionable(ctx, p).await,
        _ => return None,
    })
}

// ------------------------------------------------------------------ helpers

async fn session_of(ctx: &Arc<UiCtx>, p: &Value) -> Result<SessionMeta, RpcError> {
    let key = p_str(p, "sessionKey").or_else(|| p_str(p, "key")).ok_or_else(|| RpcError::invalid("sessionKey required"))?;
    ctx.resolve_session(key, p_str(p, "agentId"), false).await
}

fn mode_wire(m: AgentMode) -> &'static str {
    match m {
        AgentMode::Plan => "plan",
        AgentMode::Act => "act",
    }
}

fn is_busy(ctx: &UiCtx, session_id: &str) -> bool {
    ctx.deps.engine.active_runs().iter().any(|(_, s)| s == session_id) || !ctx.active_runs_of(session_id).is_empty()
}

/// Windows `\\?\C:\x` -> `C:\x`.
fn clean_path(p: &Path) -> String {
    let s = p.display().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => s,
    }
}

fn excerpt(s: &str, max: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        one
    } else {
        let t: String = one.chars().take(max).collect();
        format!("{t}…")
    }
}

// ----------------------------------------------------------------- projects

async fn projects_recent(ctx: &Arc<UiCtx>) -> RpcResult {
    let mut projects = ctx.deps.store.list_projects().await?;
    projects.sort_by_key(|p| std::cmp::Reverse(p.last_opened_at.unwrap_or(p.created_at)));
    let folders: Vec<Value> = projects
        .iter()
        .take(12)
        .map(|p| {
            json!({
                "projectId": p.id,
                "name": p.name,
                "path": clean_path(&p.path),
                "exists": p.path.is_dir(),
                "lastOpenedAt": p.last_opened_at.unwrap_or(p.created_at),
            })
        })
        .collect();
    Ok(json!({ "folders": folders }))
}

#[cfg(windows)]
fn is_hidden(meta: &std::fs::Metadata, name: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    name.starts_with('.') || meta.file_attributes() & 0x2 != 0
}

#[cfg(not(windows))]
fn is_hidden(_meta: &std::fs::Metadata, name: &str) -> bool {
    name.starts_with('.')
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

const MAX_DIR_ENTRIES: usize = 2000;
const MAX_DIR_SCAN: usize = 200_000;

/// Directory-only listing for the folder picker. Local loopback + token only; no file contents are exposed.
async fn fs_list_dir(p: &Value) -> RpcResult {
    let requested = p_str(p, "path").map(str::to_string);
    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let home = home_dir();
        let target = match requested.as_deref() {
            None | Some("~") => home.clone(),
            Some(r) => match r.strip_prefix("~/").or_else(|| r.strip_prefix("~\\")) {
                Some(rest) => home.join(rest),
                None => PathBuf::from(r),
            },
        };
        // a relative path would be read against the server's own working folder
        if !target.is_absolute() {
            return Err("path must be absolute".into());
        }
        // "ENOENT:" / "ENOTDIR:" is what the new-chat folder check recognises as a missing folder
        let canon = std::fs::canonicalize(&target).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("ENOENT: cannot open folder: {e}"),
            _ => format!("cannot open folder: {e}"),
        })?;
        if !canon.is_dir() {
            return Err("ENOTDIR: not a directory".into());
        }
        let mut entries: Vec<(String, PathBuf, bool)> = Vec::new();
        let rd = std::fs::read_dir(&canon).map_err(|e| format!("cannot read folder: {e}"))?;
        // The caps count folders (a folder with many files must still list all its subfolders) plus a bound on
        // the raw entries read, so a huge folder cannot stall the picker.
        let mut truncated = false;
        for (n, ent) in rd.flatten().enumerate() {
            if n >= MAX_DIR_SCAN || entries.len() >= MAX_DIR_ENTRIES {
                truncated = true;
                break;
            }
            let Ok(meta) = ent.metadata() else { continue };
            let is_dir = meta.is_dir() || (meta.file_type().is_symlink() && ent.path().is_dir());
            if !is_dir {
                continue;
            }
            let name = ent.file_name().to_string_lossy().into_owned();
            let hidden = is_hidden(&meta, &name);
            entries.push((name, ent.path(), hidden));
        }
        entries.sort_by_key(|(n, _, _)| n.to_lowercase());
        let list: Vec<Value> = entries
            .into_iter()
            .map(|(name, path, hidden)| {
                let mut v = json!({ "name": name, "path": clean_path(&path) });
                if hidden {
                    v["hidden"] = json!(true);
                }
                v
            })
            .collect();
        let mut v = json!({ "path": clean_path(&canon), "home": clean_path(&home), "entries": list });
        if truncated {
            v["truncated"] = json!(true);
        }
        if let Some(parent) = canon.parent() {
            v["parent"] = json!(clean_path(parent));
        }
        Ok(v)
    })
    .await
    .map_err(|e| RpcError::invalid(e.to_string()))?;
    out.map_err(RpcError::invalid)
}

// -------------------------------------------------------------------- mode

fn mode_payload(meta: &SessionMeta, default_plan: Option<&RouteTarget>) -> Value {
    json!({
        "mode": mode_wire(meta.mode),
        "model": target_to_string(&meta.target),
        "planModel": meta.plan_target.as_ref().map(target_to_string),
        "defaultPlanModel": default_plan.map(target_to_string),
        "projectId": meta.project_id,
        "cwd": meta.cwd.as_deref().map(clean_path),
    })
}

async fn mode_get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let meta = session_of(ctx, p).await?;
    Ok(mode_payload(&meta, ctx.deps.engine.config().default_plan_target.as_ref()))
}

async fn mode_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let mut meta = session_of(ctx, p).await?;
    // Validate everything before changing anything: a bad plan model must not leave the mode half-applied.
    // A value of the wrong type is refused: it must not pass for "leave as it is" or "clear".
    let tr = crate::translate::prefers_turkish(ctx);
    let mode = match p.get("mode") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim() == "plan" => Some(AgentMode::Plan),
        Some(Value::String(s)) if s.trim() == "act" => Some(AgentMode::Act),
        Some(other) => {
            let shown = excerpt(&other.as_str().map(str::to_string).unwrap_or_else(|| other.to_string()), 80);
            let msg = if tr { format!("geçersiz mod: {shown} (plan | act)") } else { format!("invalid mode: {shown} (plan | act)") };
            return Err(RpcError::invalid(msg).with_detail_code("bad_mode"));
        }
    };
    let plan_target = match p.get("planModel") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(other) => {
            let target = other.as_str().and_then(|s| resolve_model_target(ctx, s)).ok_or_else(|| {
                let shown = excerpt(&other.as_str().map(str::to_string).unwrap_or_else(|| other.to_string()), 80);
                let msg = if tr {
                    format!("bilinmeyen model: {shown} (sağlayıcı/model ya da bir @takma ad yazın)")
                } else {
                    format!("unknown model: {shown} (use provider/model or an @alias)")
                };
                RpcError::invalid(msg).with_detail_code("unknown_model")
            })?;
            // a model nobody lists would only fail on the next message
            super::polymind_accounts::check_target_known(ctx, &target, "planModel").await?;
            Some(Some(target))
        }
    };
    if let Some(mode) = mode {
        ctx.deps.engine.set_mode(&meta.id, mode).await?;
        meta = ctx.deps.store.get_session(&meta.id).await?.unwrap_or(meta);
    }
    if let Some(target) = plan_target {
        (meta, ()) = ctx
            .deps
            .engine
            .update_session(&meta.id, move |m| {
                m.plan_target = target;
                m.updated_at = now();
            })
            .await?;
    }
    ctx.emit_session_changed(&meta, "patch").await;
    Ok(mode_payload(&meta, ctx.deps.engine.config().default_plan_target.as_ref()))
}

/// `provider/model`, `@alias`, `auto`, `preset/<slug>`.
fn resolve_model_target(ctx: &UiCtx, raw: &str) -> Option<RouteTarget> {
    let raw = raw.trim();
    if let Some(h) = raw.strip_prefix('@') {
        return ctx.deps.engine.config().aliases.iter().find(|a| a.handle.trim_start_matches('@').eq_ignore_ascii_case(h)).map(|a| a.target.clone());
    }
    parse_target(raw).or_else(|| {
        ctx.deps.engine.config().aliases.iter().find(|a| a.handle.trim_start_matches('@').eq_ignore_ascii_case(raw)).map(|a| a.target.clone())
    })
}

// ------------------------------------------------------------ auto-approve

const AA_BOOL_KEYS: &[&str] = &[
    "readProject", "readAll", "editProject", "editAll", "executeSafe", "executeAll", "browser", "network", "mcp", "notify", "yolo",
];

/// What the panel offers as "safe defaults": reads inside the project only; edits, commands, browser, network
/// and MCP all ask. (The pm-types default additionally auto-approves `network`.)
fn safe_defaults() -> AutoApprove {
    AutoApprove { read_project: true, network: false, ..AutoApprove::default() }
}

fn aa_value(a: &AutoApprove) -> Value {
    serde_json::to_value(a).unwrap_or(Value::Null)
}

fn aa_payload(scope: &str, global: &AutoApprove, session: Option<&AutoApprove>) -> Value {
    let effective = session.unwrap_or(global);
    json!({
        "scope": scope,
        "global": aa_value(global),
        "session": session.map(aa_value),
        "effective": aa_value(effective),
        "safeDefaults": aa_value(&safe_defaults()),
        "builtinDefaults": aa_value(&AutoApprove::default()),
    })
}

/// "tool|Risk|scope" -> display parts.
fn grant_json(key: &str) -> Value {
    let mut parts = key.splitn(3, '|');
    let tool = parts.next().unwrap_or("");
    let _risk = parts.next();
    let scope = parts.next().unwrap_or("");
    let label = if scope.is_empty() { tool.to_string() } else { format!("{tool}: {scope}") };
    json!({ "key": key, "tool": tool, "label": label })
}

async fn auto_approve_revoke(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let meta = session_of(ctx, p).await?;
    let key = p_str(p, "key").ok_or_else(|| RpcError::invalid("key required"))?;
    let removed = ctx.deps.engine.revoke_session_grant(&meta.id, key).await;
    let grants: Vec<Value> = ctx.deps.engine.session_grants(&meta.id).await.iter().map(|k| grant_json(k)).collect();
    Ok(json!({ "ok": true, "removed": removed, "sessionGrants": grants }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AaScope {
    Session,
    Global,
}

/// Which rules a call means: the named `scope`, else the chat's when a chat is named (`sessionKey`, or `key`). `None`
/// when it names neither. A chat that is named with a blank or a value that is no text is refused, and so is a field
/// this call does not have (`sessionkey`): neither may pass for "every chat".
fn aa_scope(ctx: &UiCtx, p: &Value, fields: &[&str]) -> Result<Option<AaScope>, RpcError> {
    only_fields(ctx, p, fields)?;
    if let (Some(a), Some(b)) = (p_str(p, "sessionKey"), p_str(p, "key")) {
        if a != b {
            let msg = say(ctx, "sessionKey and key name different chats.", "sessionKey ve key farklı sohbetleri gösteriyor.");
            return Err(RpcError::invalid(msg).with_detail_code("bad_session_key"));
        }
    }
    match p.get("scope") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if s.trim() == "session" => return Ok(Some(AaScope::Session)),
        Some(Value::String(s)) if s.trim() == "global" => return Ok(Some(AaScope::Global)),
        Some(other) => {
            let shown = excerpt(&other.as_str().map(str::to_string).unwrap_or_else(|| other.to_string()), 80);
            let msg = say(ctx, &format!("invalid scope: {shown} (session | global)"), &format!("geçersiz kapsam: {shown} (session | global)"));
            return Err(RpcError::invalid(msg).with_detail_code("bad_scope"));
        }
    }
    let mut scope = None;
    for k in ["sessionKey", "key"] {
        if p.get(k).is_some() {
            if p_str(p, k).is_none() {
                let msg = say(
                    ctx,
                    &format!("{k} must name a chat. To change the rules of every chat, send scope \"global\"."),
                    &format!("{k} bir sohbeti göstermeli. Tüm sohbetlerin kurallarını değiştirmek için scope \"global\" gönderin."),
                );
                return Err(RpcError::invalid(msg).with_detail_code("bad_session_key"));
            }
            scope = Some(AaScope::Session);
        }
    }
    Ok(scope)
}

async fn auto_approve_get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let global = ctx.deps.engine.config().auto_approve;
    // a panel that names a chat gets both scopes, whichever it shows
    if aa_scope(ctx, p, &["scope", "sessionKey", "key", "agentId"])? == Some(AaScope::Session) || p_str(p, "sessionKey").is_some() {
        let meta = session_of(ctx, p).await?;
        let mut v = aa_payload("session", &global, meta.auto_approve.as_ref());
        v["sessionGrants"] = json!(ctx.deps.engine.session_grants(&meta.id).await.iter().map(|k| grant_json(k)).collect::<Vec<_>>());
        return Ok(v);
    }
    Ok(aa_payload("global", &global, None))
}

/// Most MCP tools the allowlist holds, and the longest name (characters).
const MAX_ALLOWLIST: usize = 2000;
const MAX_ALLOWLIST_NAME: usize = 256;

/// The names of the tools the saved tool servers list right now, as a run knows them (`mcp__<server>__<tool>`).
pub(crate) fn listed_tools(ctx: &UiCtx) -> Vec<String> {
    ToolRegistry::list(&*ctx.deps.mcp).iter().map(|t| t.spec().name).collect()
}

/// The MCP allowlist decides what runs without asking: a bounded list of plain names, nothing hidden in them. As with the
/// approvals of one server (`McpManager::set_auto_approve`), only a tool a server lists right now (`listed`) can be added,
/// so that somebody has seen it; a name that is in the list already (`had`) may stay.
pub(crate) fn check_allowlist(v: &Value, had: &[String], listed: &[String], tr: bool) -> Result<(), RpcError> {
    let bad = |m: String| RpcError::invalid(m).with_detail_code("bad_allowlist");
    let names: Option<Vec<&str>> = v.as_array().and_then(|a| a.iter().map(Value::as_str).collect());
    let names = names.ok_or_else(|| bad("mcpToolAllowlist must be a list of strings".into()))?;
    if names.len() > MAX_ALLOWLIST {
        return Err(bad(format!("mcpToolAllowlist can hold at most {MAX_ALLOWLIST} tools")));
    }
    if names.iter().any(|n| n.chars().count() > MAX_ALLOWLIST_NAME || pm_remote_proto::names::valid_name(n, MAX_ALLOWLIST_NAME).is_none()) {
        return Err(bad(format!("a tool name in mcpToolAllowlist has nothing visible, is longer than {MAX_ALLOWLIST_NAME} characters or has invisible characters")));
    }
    if names.iter().any(|n| !had.iter().chain(listed).any(|k| k == n)) {
        return Err(super::polymind_studio::unknown_tool(tr));
    }
    Ok(())
}

/// Takes the names that `gone` picks out of every `mcpToolAllowlist` inside `v`. Returns them.
fn strip_allowlists(v: &mut Value, gone: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut out = vec![];
    match v {
        Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                match v {
                    Value::Array(list) if k == "mcpToolAllowlist" => list.retain(|n| match n.as_str().filter(|n| gone(n)) {
                        Some(n) => {
                            out.push(n.to_string());
                            false
                        }
                        None => true,
                    }),
                    v => out.extend(strip_allowlists(v, gone)),
                }
            }
        }
        Value::Array(a) => out.extend(a.iter_mut().flat_map(|v| strip_allowlists(v, gone))),
        _ => {}
    }
    out
}

/// Whether [`forget_tool_approvals`] would take something away for `server`: anything outside the server itself that lets one
/// of its tools run without asking, or that could put such a rule back (a role nobody has).
pub(crate) async fn has_tool_approvals(ctx: &UiCtx, server: &str) -> Result<bool, RpcError> {
    let of = |n: &str| pm_mcp::is_tool_of(server, n);
    let store = &ctx.deps.store;
    for k in [KV_ROLES, KV_ASSIGN] {
        if store.kv_get(k).await?.is_some_and(|mut v| !strip_allowlists(&mut v, &of).is_empty()) {
            return Ok(true);
        }
    }
    Ok(ctx.deps.engine.config().auto_approve.mcp_tool_allowlist.iter().any(|n| of(n))
        || ctx.deps.engine.standing_grants().await.iter().any(|g| of(&g.tool))
        || store.list_sessions(None, true).await?.iter().filter_map(|s| s.auto_approve.as_ref()).any(|a| a.mcp_tool_allowlist.iter().any(|n| of(n))))
}

/// These tool servers are new, renamed, deleted or run something else: nothing the user allowed for a tool of the server
/// that had the name before counts any more. The server's own approvals are part of its entry; this takes the rest of what
/// a run looks at before it asks (`authorize` in `pm_engine`): the "Always allow" grants of every chat, and the names in
/// the lists of the global rules, of every chat and of every role that could put them back.
///
/// Every way to change a tool server calls this, before the new program can start. Call with `config_lock` held. Returns
/// those of `servers` that lost something. An error means that something may be left: the change must not go on. With the
/// code `approvals_not_removed` nothing was taken away at all.
pub(crate) async fn forget_tool_approvals(ctx: &UiCtx, servers: &[String]) -> Result<Vec<String>, RpcError> {
    let gone = |name: &str| servers.iter().any(|s| pm_mcp::is_tool_of(s, name));
    let (engine, store) = (&ctx.deps.engine, &ctx.deps.store);
    if servers.is_empty() {
        return Ok(vec![]);
    }
    let mut lost: Vec<String> = vec![];
    // From here on no chat gets a copy of the rules of another one, and none gets a role: each has its rules before this
    // and is cleaned below, or after it.
    let rules = lock_rules(ctx).await;

    // everything is read first: what cannot be read changes nothing
    let mut cfg = engine.config();
    let settings = store.kv_get(KV_SETTINGS).await?;
    let mut documents = vec![];
    for k in [KV_ROLES, KV_ASSIGN] {
        if let Some(mut v) = store.kv_get(k).await? {
            let names = strip_allowlists(&mut v, &gone);
            if !names.is_empty() {
                documents.push((k, v));
                lost.extend(names);
            }
        }
    }
    let notes = store.kv_list(KV_RULES_FROM).await?;
    let all = store.list_sessions(None, true).await?;

    // the grants, those of the running engine and any that are only in the store
    let grants = engine.revoke_session_grants(|g| gone(&g.tool)).await.map_err(|e| {
        tracing::warn!("tool approvals could not be removed: {e}");
        RpcError::unavailable(say(ctx, "The tool approvals of this server could not be removed, so it was not changed.", "Bu sunucunun araç onayları kaldırılamadığı için sunucu değiştirilmedi.")).with_detail_code("approvals_not_removed")
    })?;
    lost.extend(grants.iter().map(|g| g.tool.clone()));

    // the global rules
    let list = &mut cfg.auto_approve.mcp_tool_allowlist;
    let of_global: Vec<String> = list.iter().filter(|n| gone(n)).cloned().collect();
    let global = !of_global.is_empty();
    if global {
        list.retain(|n| !gone(n));
        lost.extend(of_global);
        let mut settings = match settings {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        settings.insert("autoApprove".into(), aa_value(&cfg.auto_approve));
        store.kv_set(KV_SETTINGS, &Value::Object(settings)).await?;
        engine.update_config(cfg);
    }
    for (k, v) in documents {
        store.kv_set(k, &v).await?;
    }

    // the rules of the chats, together with the note of what a role wrote there: a chat whose rules are not those of the
    // note would count as changed by the user
    let mut chats = vec![];
    for (k, mut v) in notes {
        if !strip_allowlists(&mut v, &gone).is_empty() {
            store.kv_set(&k, &v).await?;
        }
    }
    for s in all {
        let names: Vec<String> = s.auto_approve.iter().flat_map(|a| &a.mcp_tool_allowlist).filter(|n| gone(n)).cloned().collect();
        if names.is_empty() {
            continue;
        }
        let change = |m: &mut SessionMeta| {
            if let Some(a) = &mut m.auto_approve {
                a.mcp_tool_allowlist.retain(|n| !gone(n));
            }
        };
        match engine.update_session(&s.id, change).await {
            Ok((meta, ())) => chats.push(meta),
            // deleted meanwhile
            Err(PmError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }
        lost.extend(names);
    }
    drop(rules);

    if global {
        ctx.emit_event("config.changed", json!({ "reason": "autoApprove" }));
    }
    for meta in &chats {
        ctx.emit_session_changed(meta, "patch").await;
    }
    if !grants.is_empty() {
        ctx.emit_event(crate::changes::GRANTS_CHANGED, json!({ "reason": "mcp-server", "ts": now() }));
    }
    Ok(servers.iter().filter(|s| lost.iter().any(|n| pm_mcp::is_tool_of(s, n))).cloned().collect())
}

/// Overlay the recognised keys of `patch` on `base`. Booleans only (plus the MCP allowlist, see [`check_allowlist`]).
fn apply_aa_patch(base: &AutoApprove, patch: &Value, listed: &[String], tr: bool) -> Result<AutoApprove, RpcError> {
    let obj = patch.as_object().ok_or_else(|| RpcError::invalid("patch must be an object"))?;
    let mut cur = match aa_value(base) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    for (k, v) in obj {
        if AA_BOOL_KEYS.contains(&k.as_str()) {
            if !v.is_boolean() {
                return Err(RpcError::invalid(format!("{k} must be a boolean")));
            }
            cur.insert(k.clone(), v.clone());
        } else if k == "mcpToolAllowlist" {
            check_allowlist(v, &base.mcp_tool_allowlist, listed, tr)?;
            cur.insert(k.clone(), v.clone());
        } else {
            return Err(RpcError::invalid(format!("unknown auto-approve setting: {k}")));
        }
    }
    serde_json::from_value(Value::Object(cur)).map_err(RpcError::from)
}

async fn auto_approve_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let scope = aa_scope(ctx, p, &["scope", "sessionKey", "key", "agentId", "patch", "reset", "acknowledgeYolo"])?.ok_or_else(|| {
        let msg = say(
            ctx,
            "Name a chat with sessionKey, or send scope \"global\" to change the rules of every chat.",
            "sessionKey ile bir sohbet belirtin ya da tüm sohbetlerin kurallarını değiştirmek için scope \"global\" gönderin.",
        );
        RpcError::invalid(msg).with_detail_code("scope_required")
    })?;
    // "true" as text is no yes: it must not pass for "not given"
    if let Some(k) = ["reset", "acknowledgeYolo"].into_iter().find(|k| p.get(*k).is_some_and(|v| !v.is_null() && !v.is_boolean())) {
        let msg = say(ctx, &format!("{k} must be true or false"), &format!("{k} true ya da false olmalı"));
        return Err(RpcError::invalid(msg).with_detail_code(super::feat_channels::WRONG_TYPE));
    }
    let reset = p_bool(p, "reset").unwrap_or(false);
    let patch = match p.get("patch") {
        Some(patch) => patch.clone(),
        None if reset => Value::Object(Map::new()),
        None => {
            let msg = say(ctx, "Nothing to change: send patch or reset.", "Değiştirilecek bir şey yok: patch ya da reset gönderin.");
            return Err(RpcError::invalid(msg).with_detail_code("nothing_to_change"));
        }
    };
    let enabling_yolo = patch.get("yolo").and_then(Value::as_bool) == Some(true);
    if enabling_yolo && p_bool(p, "acknowledgeYolo") != Some(true) {
        let msg = say(
            ctx,
            "YOLO approves every action including dangerous ones; set acknowledgeYolo:true to confirm",
            "YOLO, tehlikeli olanlar dahil her işlemi onaylar; onaylamak için acknowledgeYolo:true gönderin",
        );
        return Err(RpcError::invalid(msg).with_detail_code("YOLO_NOT_ACKNOWLEDGED"));
    }
    let tr = crate::translate::prefers_turkish(ctx);
    match scope {
        AaScope::Session => {
            let id = session_of(ctx, p).await?.id;
            // A change of a tool server holds this from taking its approvals away until it is saved. The tools, the global
            // rules and the chat are read under it, or a name of the old server could come back after that.
            let _g = ctx.config_lock.lock().await;
            let listed = listed_tools(ctx);
            let meta = ctx.deps.store.get_session(&id).await?.ok_or_else(|| crate::ctx::session_not_found(&id))?;
            let global = ctx.deps.engine.config().auto_approve;
            // checked before the note about who chose the rules is written: a refused patch changes nothing
            apply_aa_patch(meta.auto_approve.as_ref().unwrap_or(&global), &patch, &listed, tr)?;
            let no_change = !reset && patch.as_object().is_some_and(Map::is_empty);
            // A chat that gets rules of its own starts from the global ones, but never takes YOLO along: that is only
            // stored on a chat when it was asked for and acknowledged there.
            let start = AutoApprove { yolo: false, ..global.clone() };
            let _rules = lock_rules(ctx).await;
            // Also for a reset: that the chat follows the global rules is the user's choice, no role comes back by itself.
            if !no_change {
                set_rules_from(ctx, &id, Some(&RulesFrom::User)).await?;
            }
            // the patch goes onto what is stored now: another window may have changed a switch since this one read them
            let (meta, changed) = ctx
                .deps
                .engine
                .update_session(&id, |m| {
                    if no_change {
                        return Ok(());
                    }
                    m.auto_approve = if reset { None } else { Some(apply_aa_patch(m.auto_approve.as_ref().unwrap_or(&start), &patch, &listed, tr)?) };
                    m.updated_at = now();
                    Ok::<(), RpcError>(())
                })
                .await?;
            changed?;
            drop(_rules);
            drop(_g);
            ctx.emit_session_changed(&meta, "patch").await;
            Ok(aa_payload("session", &global, meta.auto_approve.as_ref()))
        }
        AaScope::Global => {
            let _g = ctx.config_lock.lock().await;
            let listed = listed_tools(ctx);
            let mut cfg = ctx.deps.engine.config();
            cfg.auto_approve = if reset { safe_defaults() } else { apply_aa_patch(&cfg.auto_approve, &patch, &listed, tr)? };
            // before the change: a global role must not take away what the user chooses here
            if reset || patch.as_object().is_some_and(|o| !o.is_empty()) {
                super::feat_access::roles::note_global_choice(ctx).await?;
            }
            ctx.deps.engine.update_config(cfg.clone());
            let mut settings = match ctx.deps.store.kv_get(KV_SETTINGS).await? {
                Some(Value::Object(m)) => m,
                _ => Map::new(),
            };
            settings.insert("autoApprove".into(), aa_value(&cfg.auto_approve));
            ctx.deps.store.kv_set(KV_SETTINGS, &Value::Object(settings)).await?;
            ctx.emit_event("config.changed", json!({ "reason": "autoApprove" }));
            Ok(aa_payload("global", &cfg.auto_approve, None))
        }
    }
}

// -------------------------------------------------------------- checkpoints

/// Added/removed lines of a unified diff. Only lines inside a hunk count, so a removed line whose text starts with
/// "--" (or an added "++" line) is counted, while the `---`/`+++` file headers are not.
fn count_changes(diff: &str) -> (u32, u32) {
    let (mut add, mut del) = (0u32, 0u32);
    let mut in_hunk = false;
    for l in diff.lines() {
        if l.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        if l.starts_with("diff ") {
            in_hunk = false;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if l.starts_with('+') {
            add += 1;
        } else if l.starts_with('-') {
            del += 1;
        }
    }
    (add, del)
}

fn status_wire(s: FileChangeStatus) -> &'static str {
    match s {
        FileChangeStatus::Added => "added",
        FileChangeStatus::Modified => "modified",
        FileChangeStatus::Deleted => "deleted",
    }
}

async fn find_checkpoint(ctx: &Arc<UiCtx>, session_id: &str, id: &str) -> Result<Checkpoint, RpcError> {
    ctx.deps
        .store
        .list_checkpoints(session_id)
        .await?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| RpcError::invalid(format!("checkpoint not found: {id}")))
}

async fn checkpoints_list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let meta = session_of(ctx, p).await?;
    let enabled = ctx.deps.engine.config().checkpoints_enabled;
    let available = ctx.deps.extras.checkpointer.is_some() && meta.cwd.is_some();
    let mut cps = ctx.deps.store.list_checkpoints(&meta.id).await?;
    cps.sort_by_key(|c| c.created_at);
    let msgs = ctx.deps.store.list_messages(&meta.id).await?;
    let items: Vec<Value> = cps
        .iter()
        .enumerate()
        .map(|(n, c)| {
            let idx = msgs.iter().position(|m| m.id == c.message_id);
            let prompt = idx.and_then(|i| msgs[..=i].iter().rev().find(|m| m.role == Role::User)).map(|m| excerpt(&m.text(), 140));
            let assistant = idx.map(|i| excerpt(&msgs[i].text(), 140)).filter(|s| !s.is_empty());
            json!({
                "id": c.id,
                "number": n + 1,
                "commit": c.commit,
                "messageId": c.message_id,
                "messageIndex": idx,
                "messageExcerpt": assistant,
                "promptExcerpt": prompt,
                "createdAt": c.created_at,
                "filesChanged": c.files_changed,
                "label": c.label,
            })
        })
        .collect();
    let reason = if !available {
        Some(if meta.cwd.is_none() { "no_project" } else { "no_checkpointer" })
    } else if !enabled {
        Some("disabled")
    } else {
        None
    };
    Ok(json!({
        "sessionKey": ctx.key_for_id(&meta.id).await,
        "available": available,
        "enabled": enabled,
        "unavailableReason": reason,
        "cwd": meta.cwd.as_deref().map(clean_path),
        "busy": is_busy(ctx, &meta.id),
        "checkpoints": items,
    }))
}

async fn checkpoints_diff(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let meta = session_of(ctx, p).await?;
    let id = p_str(p, "checkpointId").ok_or_else(|| RpcError::invalid("checkpointId required"))?;
    let cp = find_checkpoint(ctx, &meta.id, id).await?;
    let (Some(cpr), Some(cwd)) = (&ctx.deps.extras.checkpointer, &meta.cwd) else {
        return Err(RpcError::invalid("checkpoints are not available for this session"));
    };
    let diff = cpr.diff(cwd, &cp).await?;
    let (mut add_total, mut del_total) = (0u32, 0u32);
    let files: Vec<Value> = diff
        .files
        .iter()
        .map(|f| {
            let (a, d) = count_changes(&f.diff);
            add_total += a;
            del_total += d;
            json!({ "path": f.path, "status": status_wire(f.status), "diff": f.diff, "additions": a, "deletions": d })
        })
        .collect();
    Ok(json!({ "checkpointId": cp.id, "files": files, "additions": add_total, "deletions": del_total }))
}

async fn checkpoints_restore(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let meta = session_of(ctx, p).await?;
    let id = p_str(p, "checkpointId").ok_or_else(|| RpcError::invalid("checkpointId required"))?;
    let mode = match p_str(p, "mode").unwrap_or("files_and_task") {
        "files" => RestoreMode::Files,
        "task" => RestoreMode::Task,
        "files_and_task" => RestoreMode::FilesAndTask,
        other => return Err(RpcError::invalid(format!("invalid restore mode: {other} (files | task | files_and_task)"))),
    };
    if is_busy(ctx, &meta.id) {
        return Err(RpcError::invalid("a run is active in this session; stop it before restoring a checkpoint").with_detail_code("SESSION_BUSY"));
    }
    ctx.deps.engine.restore_checkpoint(id, &meta.id, mode).await?;
    let meta = ctx.deps.store.get_session(&meta.id).await?.unwrap_or(meta);
    if matches!(mode, RestoreMode::Task | RestoreMode::FilesAndTask) {
        // The transcript changed under the UI: rotate the wire session id so it reloads the history.
        ctx.bump_epoch(&meta.id).await;
        crate::ctx::lk(&ctx.seq).remove(&meta.id);
        crate::ctx::lk(&ctx.status).remove(&meta.id);
        ctx.emit_session_changed(&meta, "rewind").await;
    }
    Ok(json!({ "ok": true, "mode": p_str(p, "mode").unwrap_or("files_and_task"), "checkpointId": id }))
}

// ---------------------------------------------------------------- sub-chat

/// Title of a new fork of `parent`, in the user's language: "X (fork)", then "X (fork 2)", "X (fork 3)" for later
/// forks, so they can be told apart. The number counts all forks of one chat family (forks of forks too) and goes on
/// from the highest one, so a deleted fork's number is not given to a second chat. A fork of a fork does not stack the
/// suffix.
pub(crate) async fn fork_title(ctx: &UiCtx, parent: &SessionMeta) -> String {
    let tr = crate::translate::prefers_turkish(ctx);
    let word = if tr { "çatal" } else { "fork" };
    let base = fork_base(&parent.title, tr);
    let all = ctx.deps.store.list_sessions(None, true).await.unwrap_or_default();
    match next_fork_number(&all, parent) {
        1 => format!("{base} ({word})"),
        n => format!("{base} ({word} {n})"),
    }
}

/// The name a fork of a chat called `title` starts with. A chat nobody has named is stored as "New chat" and shown in the
/// language of the window: its fork has that name in the same language as the word "fork".
fn fork_base(title: &str, turkish: bool) -> String {
    let base = strip_fork_suffix(title);
    let is_fork = base.len() < title.trim_end().len();
    // "Yeni sohbet" alone is a name somebody typed
    let unnamed = base == UNNAMED || (is_fork && crate::ctx::seeded_title(UNNAMED, true).as_deref() == Some(base));
    let base = if unnamed { UNNAMED } else { base };
    crate::ctx::seeded_title(base, turkish).unwrap_or_else(|| base.to_string())
}

/// What the engine calls a chat without a name.
const UNNAMED: &str = "New chat";

/// The chat at the top of `id`'s parent chain. Cycle-safe.
fn family_root<'a>(parents: &std::collections::HashMap<&'a str, Option<&'a str>>, id: &'a str) -> &'a str {
    let mut cur = id;
    for _ in 0..parents.len() {
        match parents.get(cur).copied().flatten().filter(|p| parents.contains_key(p)) {
            Some(p) => cur = p,
            None => break,
        }
    }
    cur
}

fn next_fork_number(all: &[SessionMeta], parent: &SessionMeta) -> u32 {
    let mut parents: std::collections::HashMap<&str, Option<&str>> = all.iter().map(|s| (s.id.as_str(), s.parent_id.as_deref())).collect();
    parents.entry(parent.id.as_str()).or_insert(parent.parent_id.as_deref());
    let root = family_root(&parents, &parent.id);
    // in one language, or the forks made in an English and in a Turkish window would be counted apart
    let base = fork_base(&parent.title, false);
    std::iter::once(parent)
        .chain(all)
        .filter(|s| fork_base(&s.title, false) == base && family_root(&parents, &s.id) == root)
        .filter_map(|s| fork_number(&s.title))
        .max()
        .map_or(1, |n| n.saturating_add(1))
}

/// "X (fork)" -> 1, "X (fork 2)" -> 2, "X" -> None.
fn fork_number(title: &str) -> Option<u32> {
    let suffix = &title.trim_end()[strip_fork_suffix(title).len()..];
    let digits: String = suffix.chars().filter(char::is_ascii_digit).collect();
    (!suffix.is_empty()).then(|| digits.parse().unwrap_or(1))
}

/// "X (fork)", "X (fork 2)", "X (çatal 3)" -> "X".
pub(crate) fn strip_fork_suffix(title: &str) -> &str {
    let t = title.trim_end();
    let Some(inner) = t.strip_suffix(')') else { return t };
    for word in [" (fork", " (çatal"] {
        if let Some(pos) = inner.rfind(word) {
            let rest = &inner[pos + word.len()..];
            if rest.is_empty() || rest.strip_prefix(' ').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
                return &t[..pos];
            }
        }
    }
    t
}

/// Held while a fork is numbered and made (also by `sessions.create` with a fork): two at the same moment would get the
/// same number.
pub(crate) static FORKS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn sessions_fork(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "sessionKey").ok_or_else(|| RpcError::invalid("sessionKey required"))?;
    let meta = ctx.resolve_session(key, p_str(p, "agentId"), false).await?;
    let entry = p_str(p, "entryId").ok_or_else(|| RpcError::invalid("entryId required"))?;
    // tool results of one message are exposed as "<id>:<n>"
    let entry = entry.split(':').next().unwrap_or(entry);
    let _forking = FORKS.lock().await;
    // Read again inside the lock: while this waited the chat may have been renamed (the numbers go by the name) or
    // deleted. Held until the fork is announced, so a delete of the parent announces the fork's end after its start.
    let (meta, _parent_lock) = lock_parent(ctx, &meta.id, key).await?;
    let msgs = ctx.deps.store.list_messages(&meta.id).await?;
    let idx = msgs.iter().position(|m| m.id == entry).ok_or_else(|| RpcError::invalid(format!("message not found: {entry}")))?;
    // computed before the fork exists (it counts the earlier forks of this chat)
    let wanted = fork_title(ctx, &meta).await;
    // the fork is made with the rules that count at that moment
    super::feat_access::roles::settle_new_children(ctx);
    let (child, editor_text) = if msgs[idx].role == Role::User {
        // Like OpenClaw: fork *before* the user message and hand its text back for editing.
        let child = if idx == 0 {
            ctx.deps
                .engine
                .create_session(pm_engine::CreateSessionArgs {
                    parent_id: Some(meta.id.clone()),
                    parent_message_id: Some(entry.to_string()),
                    title: Some(wanted.clone()),
                    kind: Some(SessionKind::SubChat),
                    agent_profile_id: meta.agent_profile_id.clone(),
                    compare_models: meta.compare_models.clone(),
                    ..Default::default()
                })
                .await?
        } else {
            ctx.deps.engine.fork(&meta.id, &msgs[idx - 1].id).await?
        };
        (child, Some(msgs[idx].text()))
    } else {
        (ctx.deps.engine.fork(&meta.id, &msgs[idx].id).await?, None)
    };
    // The engine names a fork "X (fork)" in English: give it the title in the user's language, numbered. Always: a
    // rename since `wanted` was made would leave the engine's name without a number.
    let (child, ()) = ctx.deps.engine.update_session(&child.id, move |m| m.title = wanted).await?;
    let child = ctx.deps.store.get_session(&child.id).await?.unwrap_or(child);
    ctx.emit_session_changed(&child, "created").await;
    let agents = ctx.load_agents().await;
    let mut out = json!({ "sessionKey": ctx.key_of(&child, &agents) });
    if let Some(t) = editor_text.filter(|t| !t.is_empty()) {
        out["editorText"] = json!(t);
    }
    Ok(out)
}

// ----------------------------------------------------------------- compare

const MAX_COMPARE_MODELS: usize = 4;

/// The title of a comparison by the shared name rule: the given one, else a title from the prompt. `None` when neither
/// has anything to see or the prompt shows a sign of a secret; the engine then names it like any new chat.
fn compare_title(given: Option<&str>, prompt: &str) -> Option<String> {
    use super::sessions::clean_label;
    let shown = |t: String| Some(t).filter(|t| !t.is_empty());
    given.and_then(|t| shown(clean_label(t))).or_else(|| pm_engine::safe_title(prompt))
}

async fn compare_start(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let prompt = p_str(p, "prompt").ok_or_else(|| RpcError::invalid("prompt required"))?.to_string();
    let raw = p_str_list(p, "models");
    if raw.len() < 2 || raw.len() > MAX_COMPARE_MODELS {
        return Err(RpcError::invalid(format!("pick 2 to {MAX_COMPARE_MODELS} models to compare")));
    }
    let mut models: Vec<ModelRef> = Vec::new();
    for r in &raw {
        match resolve_model_target(ctx, r) {
            Some(RouteTarget::Model { model, .. }) => {
                if !models.contains(&model) {
                    models.push(model);
                }
            }
            _ => return Err(RpcError::invalid(format!("'{r}' is not a concrete model (use provider/model or a model @alias)"))),
        }
    }
    if models.len() < 2 {
        return Err(RpcError::invalid("pick at least 2 different models"));
    }
    let project_id = project_param(ctx, p).await?;
    if let Some(k) = ["cwd", "workspaceDir"].into_iter().find(|k| p.get(*k).is_some_and(|v| !v.is_null() && !v.is_string())) {
        let msg = say(ctx, &format!("{k} has a value of the wrong type"), &format!("{k} türü yanlış bir değer içeriyor"));
        return Err(RpcError::invalid(msg).with_detail_code(super::feat_channels::WRONG_TYPE));
    }
    let cwd = folder_param(ctx, p).await?;
    let meta = ctx
        .deps
        .engine
        .create_session(pm_engine::CreateSessionArgs {
            project_id,
            cwd,
            title: compare_title(p_str(p, "title"), &prompt),
            kind: Some(SessionKind::Compare),
            compare_models: models,
            ..Default::default()
        })
        .await?;
    super::feat_access::roles::apply_to_new_session(ctx, &meta.id).await;
    let meta = ctx.deps.store.get_session(&meta.id).await?.unwrap_or(meta);
    let run_id = new_id();
    let req = SendRequest { run_id: run_id.clone(), message: prompt, attachments: vec![], queue_mode: None, require_idle: false, mentions: vec![] };
    if let Err(e) = send_message(ctx, &meta, req, false).await {
        // nothing was started: do not leave an empty compare chat in the list
        if let Err(de) = ctx.deps.store.delete_session(&meta.id).await {
            tracing::warn!("could not remove the unused compare chat {}: {de}", meta.id);
        }
        forget_chat(ctx, &meta.id).await;
        return Err(e);
    }
    ctx.emit_session_changed(&meta, "created").await;
    let agents = ctx.load_agents().await;
    Ok(json!({ "sessionKey": ctx.key_of(&meta, &agents), "sessionId": meta.id, "runId": run_id }))
}

async fn compare_get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let meta = session_of(ctx, p).await?;
    if meta.kind != SessionKind::Compare {
        return Err(RpcError::invalid("not a compare session"));
    }
    let msgs = ctx.deps.store.list_messages(&meta.id).await?;
    let last_user = msgs.iter().rposition(|m| m.role == Role::User);
    let prompt = last_user.map(|i| msgs[i].text()).unwrap_or_default();
    let answers: &[Message] = last_user.map(|i| &msgs[i + 1..]).unwrap_or(&[]);
    let running = is_busy(ctx, &meta.id);
    let (_, _, last_err) = ctx.session_status_of(&meta.id);
    let columns: Vec<Value> = meta
        .compare_models
        .iter()
        .map(|m| {
            let label = m.to_string();
            let mine: Vec<&Message> =
                answers.iter().filter(|a| a.role == Role::Assistant && (a.agent.as_deref() == Some(label.as_str()) || a.model.as_ref() == Some(m))).collect();
            let used = mine.last().and_then(|a| a.model.as_ref()).filter(|u| *u != m).map(|u| u.to_string());
            let text = mine.iter().map(|a| a.text()).collect::<Vec<_>>().join("\n\n");
            let status = if !mine.is_empty() {
                "done"
            } else if running {
                "running"
            } else {
                "failed"
            };
            json!({ "model": m.to_string(), "provider": m.provider, "modelId": m.model, "status": status, "text": text, "usedModel": used, "createdAt": mine.last().map(|a| a.created_at) })
        })
        .collect();
    let agents = ctx.load_agents().await;
    Ok(json!({
        "sessionKey": ctx.key_of(&meta, &agents),
        "title": meta.title,
        "prompt": prompt,
        "running": running,
        "error": if running { None } else { last_err },
        "columns": columns,
    }))
}

// ---------------------------------------------------------------- mentions

/// `@` menu entries: agent profiles and model aliases (the engine parses `@handle` from the text itself).
async fn users_mentionable(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    const MAX: usize = 50;
    let query = super::users::name_key(p_str(p, "query").unwrap_or(""));
    let only = p_str(p, "profileId");
    let agents = ctx.deps.store.list_agents().await?;
    let mut entries: Vec<(String, String)> = Vec::new(); // (profileId, handle)
    for a in &agents {
        let h = a.handle.trim_start_matches('@').to_string();
        if !h.is_empty() {
            entries.push((format!("agent:{h}"), h));
        }
    }
    for a in ctx.deps.engine.config().aliases {
        let h = a.handle.trim_start_matches('@').to_string();
        if !h.is_empty() && !entries.iter().any(|(_, e)| e.eq_ignore_ascii_case(&h)) {
            entries.push((format!("model:{h}"), h));
        }
    }
    if let Some(id) = only {
        entries.retain(|(pid, _)| pid == id);
    } else if !query.is_empty() {
        entries.retain(|(_, h)| super::users::name_key(h).contains(&query));
        entries.sort_by_key(|(_, h)| !super::users::name_key(h).starts_with(&query));
    }
    let truncated = entries.len() > MAX;
    let users: Vec<Value> = entries.into_iter().take(MAX).map(|(pid, h)| json!({ "profileId": pid, "displayName": h, "online": false })).collect();
    Ok(json!({ "users": users, "truncated": truncated }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fork_suffixes_are_recognised() {
        assert_eq!(strip_fork_suffix("Plan (fork)"), "Plan");
        assert_eq!(strip_fork_suffix("Plan (fork 3)"), "Plan");
        assert_eq!(strip_fork_suffix("Plan (çatal 2)"), "Plan");
        assert_eq!(strip_fork_suffix("Plan (forked)"), "Plan (forked)");
        assert_eq!(strip_fork_suffix("Plan (fork x)"), "Plan (fork x)");
        assert_eq!(strip_fork_suffix("Plan"), "Plan");
    }

    #[test]
    fn a_fork_of_an_unnamed_chat_is_in_one_language() {
        for title in ["New chat", "New chat (fork)", "New chat (çatal 2)", "Yeni sohbet (çatal)"] {
            assert_eq!((fork_base(title, false).as_str(), fork_base(title, true).as_str()), ("New chat", "Yeni sohbet"), "{title}");
        }
        // names somebody gave stay
        for title in ["Plan", "Yeni sohbet", "New chat plan"] {
            assert_eq!((fork_base(title, false).as_str(), fork_base(title, true).as_str()), (title, title));
        }
    }

    #[test]
    fn forks_of_forks_get_their_own_number() {
        let chat = |id: &str, parent: Option<&str>, title: &str| {
            let v = json!({
                "id": id, "parentId": parent, "title": title, "kind": SessionKind::SubChat, "target": RouteTarget::Auto { tags: vec![] },
                "createdAt": 1, "updatedAt": 1,
            });
            serde_json::from_value::<SessionMeta>(v).unwrap()
        };
        let p = chat("p", None, "Plan");
        assert_eq!(next_fork_number(std::slice::from_ref(&p), &p), 1);
        let f1 = chat("f1", Some("p"), "Plan (fork)");
        let other = chat("o", None, "Plan (fork 9)");
        let all = vec![p.clone(), f1.clone(), other];
        assert_eq!(next_fork_number(&all, &f1), 2, "a fork of a fork is not a second \"Plan (fork)\"");
        assert_eq!(next_fork_number(&all, &p), 2, "a chat of another family does not count");
        // the first fork was deleted, the third is still there
        let all = vec![p.clone(), chat("f3", Some("p"), "Plan (çatal 3)")];
        assert_eq!(next_fork_number(&all, &p), 4);
        // an unnamed chat: the forks of an English and a Turkish window are one row of numbers
        let n = chat("n", None, "New chat");
        let all = vec![n.clone(), chat("n1", Some("n"), "New chat (fork)"), chat("n2", Some("n"), "Yeni sohbet (çatal 2)")];
        assert_eq!(next_fork_number(&all, &n), 3);
        assert_eq!(next_fork_number(&all, &all[2]), 3);
        // a broken parent chain (a cycle) ends
        let (a, b) = (chat("a", Some("b"), "X"), chat("b", Some("a"), "X"));
        assert!(next_fork_number(&[a.clone(), b], &a) >= 1);
    }

    #[test]
    fn diff_counts_ignore_headers_but_not_dash_lines() {
        let d = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n keep\n---- old rule\n+++ new rule\n-gone\n+added\n";
        assert_eq!(count_changes(d), (2, 2));
        let two = format!("{d}diff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n");
        assert_eq!(count_changes(&two), (3, 3));
        assert_eq!(count_changes(""), (0, 0));
    }

    #[test]
    fn excerpt_collapses_whitespace_and_cuts_on_chars() {
        assert_eq!(excerpt("  a\n\tb  c ", 10), "a b c");
        assert_eq!(excerpt("çğüşöıİ", 3), "çğü…");
    }

    #[test]
    fn compare_titles_have_no_hidden_characters() {
        assert_eq!(compare_title(Some("\u{202E}Hız\u{200B} testi"), "p").as_deref(), Some("Hız testi"));
        assert_eq!(compare_title(None, "Which\u{2066} is\nbest?").as_deref(), Some("Which is best?"));
        // nothing to see in the given title: the prompt names it
        assert_eq!(compare_title(Some("\u{200B}\u{3164}"), "Which is best?").as_deref(), Some("Which is best?"));
        assert_eq!(compare_title(Some("\u{200B}"), "\u{2060}"), None);
        // a prompt that names a secret gives no title
        assert_eq!(compare_title(None, "ŞİFREM: kedibalık yardım et"), None);
    }

    #[test]
    fn saved_auto_approve_parses_back_at_start_up() {
        // what `polymind.autoApprove.set` (global) stores is what start-up restores
        let mut aa = safe_defaults();
        aa.edit_project = true;
        aa.mcp_tool_allowlist = vec!["srv__tool".into()];
        let mut saved = Map::new();
        saved.insert("autoApprove".into(), aa_value(&aa));
        let (cfg, n) = super::super::config::settings_onto(pm_engine::EngineConfig::default(), &saved);
        assert_eq!(n, 1);
        assert_eq!(aa_value(&cfg.auto_approve), aa_value(&aa));
    }

    #[test]
    fn aa_patch_rejects_unknown_and_wrong_types() {
        let base = safe_defaults();
        let known = ["srv__tool".to_string()];
        let apply = |v: Value| apply_aa_patch(&base, &v, &known, false);
        assert!(apply(json!({ "readAll": true })).unwrap().read_all);
        assert!(apply(json!({ "readAll": "yes" })).is_err());
        assert!(apply(json!({ "nope": true })).is_err());
        assert!(apply(json!({ "mcpToolAllowlist": [1] })).is_err());
        assert!(apply(json!([])).is_err());
        // the MCP allowlist decides what runs without asking: bounded, no hidden characters
        let list = |v: Value| apply(json!({ "mcpToolAllowlist": v }));
        assert_eq!(list(json!(["srv__tool"])).unwrap().mcp_tool_allowlist, vec!["srv__tool".to_string()]);
        assert!(list(json!(vec!["t"; MAX_ALLOWLIST + 1])).is_err());
        assert!(list(json!(["x".repeat(MAX_ALLOWLIST_NAME + 1)])).is_err());
        for bad in ["", " ", "srv__\u{202E}loot", "a\nb", "\u{301}", " \u{301}\u{301} "] {
            assert!(list(json!([bad])).is_err(), "{bad:?}");
        }
    }

    /// Only a tool a server lists right now can be added to the list of tools that never ask; one that is in it may stay.
    #[test]
    fn a_tool_nobody_lists_is_not_put_on_the_allowlist() {
        let names = |l: &[&str]| l.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let (had, listed) = (names(&["mcp__old__t"]), names(&["mcp__run__a"]));
        for fine in [json!([]), json!(["mcp__run__a"]), json!(["mcp__old__t", "mcp__run__a"])] {
            check_allowlist(&fine, &had, &listed, false).unwrap();
        }
        for bad in ["mcp__ghost__nobody_saw", "mcp__run__b", "mcp__run__", "a", "bash"] {
            let e = |tr| check_allowlist(&json!(["mcp__run__a", bad]), &had, &listed, tr).unwrap_err();
            assert_eq!(e(false).details.unwrap()["code"], "MCP_UNKNOWN_TOOL", "{bad}");
            assert_ne!(e(false).message, e(true).message);
        }
    }

    /// Everything outside a server's entry that lets its tools run unasked goes with the server; the rest stays.
    #[tokio::test]
    async fn tool_approvals_are_forgotten_in_every_place() {
        let ctx = super::super::polymind_studio::tests::test_ctx().await;
        let (store, engine) = (&ctx.deps.store, &ctx.deps.engine);
        let aa = |l: &[&str]| AutoApprove { edit_project: true, mcp_tool_allowlist: l.iter().map(|n| n.to_string()).collect(), ..AutoApprove::default() };
        let (full, left) = (aa(&["mcp__my_run__a", "mcp__other__a"]), aa(&["mcp__other__a"]));
        engine.update_config(pm_engine::EngineConfig { auto_approve: full.clone(), ..engine.config() });
        for (id, rules, archived) in [("c1", Some(&full), false), ("c2", None, false), ("c3", Some(&full), true)] {
            let mut meta: SessionMeta = engine.create_session(pm_engine::CreateSessionArgs::default()).await.unwrap();
            (meta.id, meta.auto_approve, meta.archived) = (id.into(), rules.cloned(), archived);
            store.upsert_session(&meta).await.unwrap();
            for tool in ["mcp__my_run__a", "mcp__other__a", "bash"] {
                store.put_session_grant(&SessionGrant { session_id: id.into(), grant_key: format!("{tool}|Mcp|"), tool: tool.into(), approval_id: None, created_at: 1 }).await.unwrap();
            }
        }
        set_rules_from(&ctx, "c1", Some(&RulesFrom::Role(full.clone(), true))).await.unwrap();
        store.kv_set(KV_ROLES, &json!({ "r": { "id": "r", "name": "R", "autoApprove": aa_value(&full), "tools": ["mcp__my_run__a"] } })).await.unwrap();
        store.kv_set(KV_ASSIGN, &json!({ "global": { "roleId": "r", "previous": aa_value(&full) } })).await.unwrap();

        assert!(has_tool_approvals(&ctx, "my run").await.unwrap() && !has_tool_approvals(&ctx, "run").await.unwrap());
        assert_eq!(forget_tool_approvals(&ctx, &["run".into()]).await.unwrap(), Vec::<String>::new());
        assert_eq!(engine.standing_grants().await.len(), 9);
        assert_eq!(forget_tool_approvals(&ctx, &["x".into(), "my run".into()]).await.unwrap(), ["my run"]);

        assert!(!has_tool_approvals(&ctx, "my run").await.unwrap());
        // QA18 C 2: a role nobody has counts, saving the server would change it
        let roles = store.kv_get(KV_ROLES).await.unwrap();
        store.kv_set(KV_ROLES, &json!({ "x": { "autoApprove": { "mcpToolAllowlist": ["mcp__my_run__z"] } } })).await.unwrap();
        assert!(has_tool_approvals(&ctx, "my run").await.unwrap() && !has_tool_approvals(&ctx, "run").await.unwrap());
        store.kv_set(KV_ROLES, &roles.unwrap()).await.unwrap();
        assert_eq!(engine.config().auto_approve, left);
        assert_eq!(store.kv_get(KV_SETTINGS).await.unwrap().unwrap()["autoApprove"], aa_value(&left));
        for (id, rules) in [("c1", Some(&left)), ("c2", None), ("c3", Some(&left))] {
            assert_eq!(store.get_session(id).await.unwrap().unwrap().auto_approve.as_ref(), rules, "{id}");
            assert_eq!(engine.session_grants(id).await, ["bash|Mcp|", "mcp__other__a|Mcp|"]);
        }
        assert_eq!(store.list_session_grants().await.unwrap().len(), 6);
        // what a role wrote is still what the role wrote
        let note = store.kv_get(&format!("{KV_RULES_FROM}c1")).await.unwrap().unwrap();
        assert_eq!(super::super::sessions::parse_rules_from(&note), Some(RulesFrom::Role(left.clone(), true)));
        let role = store.kv_get(KV_ROLES).await.unwrap().unwrap();
        assert_eq!((&role["r"]["autoApprove"], &role["r"]["tools"]), (&aa_value(&left), &json!(["mcp__my_run__a"])));
        assert_eq!(store.kv_get(KV_ASSIGN).await.unwrap().unwrap()["global"]["previous"], aa_value(&left));
    }

    /// QA18 A 2: a tool is being added to a chat while its server changes. It is looked up after the change, not before.
    #[tokio::test]
    async fn a_tool_of_the_old_server_is_not_added_to_a_chat_meanwhile() {
        let ctx = super::super::polymind_studio::tests::test_ctx().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let router = ctx.deps.router.clone();
        tokio::spawn(async move { axum::serve(listener, pm_mcp::polymind_mcp_service(router)).await });
        let transport = McpTransport::StreamableHttp { url, headers: Default::default() };
        ctx.deps.mcp.save(McpServerConfig { name: "live".into(), transport, enabled: true, auto_approve: vec![], timeout_secs: Some(20), catalog_id: None }).await.unwrap();
        let tool = listed_tools(&ctx).into_iter().find(|t| pm_mcp::is_tool_of("live", t)).expect("the server lists its tools");
        let chat = ctx.deps.engine.create_session(pm_engine::CreateSessionArgs::default()).await.unwrap().id;
        let p = json!({ "sessionKey": chat, "patch": { "mcpToolAllowlist": [tool] } });

        let change = ctx.config_lock.lock().await;
        let mut set = Box::pin(auto_approve_set(&ctx, &p));
        // it gets as far as it can before the change is done
        assert!(futures::poll!(set.as_mut()).is_pending());
        forget_tool_approvals(&ctx, &["live".into()]).await.unwrap();
        ctx.deps.mcp.delete("live").await.unwrap();
        drop(change);
        assert_eq!(set.await.unwrap_err().details.unwrap()["code"], "MCP_UNKNOWN_TOOL");
        assert_eq!(ctx.deps.store.get_session(&chat).await.unwrap().unwrap().auto_approve, None);
        assert_eq!(ctx.deps.store.kv_get(&format!("{KV_RULES_FROM}{chat}")).await.unwrap(), None, "nothing was changed");
    }
}
