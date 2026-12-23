//! `config.*`: a virtual OpenClaw config document over Polymind settings (spec 5.4).
//!
//! Sections: `agents.defaults.*` (default model), `mcp.servers.*` (MCP manager), `polymind.*`
//! (routing prefs, auto-approve, aliases, checkpoints, global instructions). Secrets (MCP env/headers)
//! are redacted with the OpenClaw sentinel and restored on write.

use std::collections::BTreeMap;
use std::sync::Arc;

use pm_engine::EngineConfig;
use pm_types::*;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::polymind_accounts::{check_providers_known, default_param, prefs_from};
use crate::convert::*;
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::wire::*;

pub const REDACTED: &str = "__OPENCLAW_REDACTED__";

/// Global instructions go into every prompt; this is far above any sensible text and stops a pasted file from
/// eating the whole context window.
const GLOBAL_INSTRUCTIONS_MAX: usize = 100_000;

/// Interface preferences the UI keeps in the config document under `ui.prefs` (language, theme, layout, ...).
const KV_UI_PREFS: &str = "polymind/ui-prefs";

/// The virtual document (unredacted) with its hash.
pub struct ConfigDoc {
    pub doc: Value,
    pub hash: String,
}

// ------------------------------------------------------------ canonical + hash

fn canonical(v: &Value) -> String {
    fn sort(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let sorted: BTreeMap<&String, Value> = m.iter().map(|(k, v)| (k, sort(v))).collect();
                Value::Object(sorted.into_iter().map(|(k, v)| (k.clone(), v)).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sort).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&sort(v)).unwrap_or_default()
}

pub(crate) fn hash_of(v: &Value) -> String {
    let mut h = Sha256::new();
    h.update(canonical(v).as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------ doc <-> engine

fn mcp_entry(st: &McpServerStatus) -> Value {
    let c = &st.config;
    let mut e = Map::new();
    e.insert("enabled".into(), json!(c.enabled));
    match &c.transport {
        McpTransport::Stdio { command, args, env } => {
            e.insert("transport".into(), json!("stdio"));
            e.insert("command".into(), json!(command));
            e.insert("args".into(), json!(args));
            e.insert("env".into(), json!(env));
        }
        McpTransport::StreamableHttp { url, headers } => {
            e.insert("transport".into(), json!("streamable-http"));
            e.insert("url".into(), json!(url));
            e.insert("headers".into(), json!(headers));
        }
        McpTransport::Sse { url, headers } => {
            e.insert("transport".into(), json!("sse"));
            e.insert("url".into(), json!(url));
            e.insert("headers".into(), json!(headers));
        }
    }
    if !c.auto_approve.is_empty() {
        e.insert("autoApprove".into(), json!(c.auto_approve));
    }
    if let Some(t) = c.timeout_secs {
        e.insert("timeoutSecs".into(), json!(t));
    }
    Value::Object(e)
}

fn str_map(v: Option<&Value>) -> BTreeMap<String, String> {
    v.and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn mcp_from_entry(name: &str, e: &Value, old: Option<&McpServerConfig>) -> Result<McpServerConfig, String> {
    let transport_name = e.get("transport").and_then(Value::as_str).unwrap_or(if e.get("url").is_some() { "streamable-http" } else { "stdio" });
    let transport = match transport_name {
        "stdio" => {
            let command = e.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("command required for stdio servers")?;
            McpTransport::Stdio {
                command: command.to_string(),
                args: e.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
                env: str_map(e.get("env")),
            }
        }
        "streamable-http" | "sse" => {
            let url = e.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("url required for http servers")?.to_string();
            let headers = str_map(e.get("headers"));
            if transport_name == "sse" {
                McpTransport::Sse { url, headers }
            } else {
                McpTransport::StreamableHttp { url, headers }
            }
        }
        other => return Err(format!("unknown transport '{other}'")),
    };
    Ok(McpServerConfig {
        name: name.to_string(),
        transport,
        enabled: e.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        auto_approve: e.get("autoApprove").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_else(|| old.map(|o| o.auto_approve.clone()).unwrap_or_default()),
        timeout_secs: e.get("timeoutSecs").and_then(Value::as_u64).or(old.and_then(|o| o.timeout_secs)),
        catalog_id: old.and_then(|o| o.catalog_id.clone()),
    })
}

fn aliases_value(a: &[ModelAlias]) -> Value {
    Value::Object(a.iter().map(|x| (x.handle.clone(), json!(target_to_string(&x.target)))).collect())
}

/// `polymind.aliases` (handle -> target string) back to aliases. An entry whose string still names the alias' current
/// target keeps that target as is (its fallbacks are not shown in the document).
fn aliases_from_doc(v: &Value, current: &[ModelAlias]) -> Result<Vec<ModelAlias>, RpcError> {
    let obj = v.as_object().ok_or_else(|| issue("polymind.aliases", "expected an object handle -> model"))?;
    let mut list: Vec<ModelAlias> = Vec::new();
    for (h, t) in obj {
        let path = format!("polymind.aliases.{h}");
        let handle = h.trim().trim_start_matches('@').to_ascii_lowercase();
        if handle.is_empty() || handle.len() > 32 || !handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(issue(&path, "alias handles may only use letters, digits, '-' and '_'"));
        }
        if list.iter().any(|a| a.handle == handle) {
            return Err(issue(&path, format!("duplicate alias @{handle}")));
        }
        let s = t.as_str().ok_or_else(|| issue(&path, "expected a string"))?;
        let target = match current.iter().find(|a| a.handle == handle && target_to_string(&a.target) == s.trim()) {
            Some(a) => a.target.clone(),
            None => parse_target(s).ok_or_else(|| issue(&path, format!("'{s}' is not provider/model")))?,
        };
        list.push(ModelAlias { handle, target });
    }
    Ok(list)
}

/// The engine settings the config document, the model picker and the routing page persist (`KV_SETTINGS`).
pub(crate) const PERSISTED_ENGINE_KEYS: &[&str] = &["defaultTarget", "defaultPlanTarget", "routing", "autoApprove", "aliases", "globalInstructions", "checkpointsEnabled", "maxTurns"];

/// Put the saved engine settings back into the running engine. Call once at start-up, before the first chat:
/// without it the default model, routing, aliases, auto-approve, global instructions and checkpoints the user chose
/// are lost on every restart. A value that no longer parses is skipped (the built-in default stays). Returns how many
/// settings were applied.
pub(crate) async fn restore_saved_settings(ctx: &UiCtx) -> usize {
    let saved = match ctx.deps.store.kv_get(KV_SETTINGS).await {
        Ok(Some(Value::Object(m))) => m,
        _ => return 0,
    };
    let _g = ctx.config_lock.lock().await;
    let (cfg, n) = settings_onto(ctx.deps.engine.config(), &saved);
    if n > 0 {
        ctx.deps.engine.update_config(cfg);
    }
    n
}

/// Overlay the saved settings on `cfg`, one key at a time.
pub(crate) fn settings_onto(cfg: EngineConfig, saved: &Map<String, Value>) -> (EngineConfig, usize) {
    let Ok(Value::Object(mut base)) = serde_json::to_value(&cfg) else { return (cfg, 0) };
    let mut n = 0;
    for k in PERSISTED_ENGINE_KEYS {
        let Some(v) = saved.get(*k) else { continue };
        let mut trial = base.clone();
        trial.insert((*k).to_string(), v.clone());
        match serde_json::from_value::<EngineConfig>(Value::Object(trial.clone())) {
            Ok(c) if *k != "maxTurns" || (1..=1000).contains(&c.max_turns) => {
                base = trial;
                n += 1;
            }
            _ => tracing::warn!("ignoring saved setting '{k}': it no longer matches the current format"),
        }
    }
    match serde_json::from_value::<EngineConfig>(Value::Object(base)) {
        Ok(c) => (c, n),
        Err(_) => (cfg, 0),
    }
}

pub async fn build_doc(ctx: &UiCtx) -> ConfigDoc {
    let cfg = ctx.deps.engine.config();
    let mcp = ctx.deps.mcp.list().await;
    let profiles = ctx.load_agents().await;
    let mut servers = Map::new();
    for st in &mcp {
        servers.insert(st.config.name.clone(), mcp_entry(st));
    }
    let mut defaults = json!({ "model": { "primary": target_to_string(&cfg.default_target), "fallbacks": target_fallbacks(&cfg.default_target) } });
    if let Some(p) = &cfg.default_plan_target {
        defaults["planModel"] = json!(target_to_string(p));
    }
    let entries: Map<String, Value> = profiles
        .iter()
        .map(|a| {
            (
                sanitize_agent_id(&a.handle),
                json!({ "name": a.name, "description": a.description, "model": target_to_string(&a.target), "builtin": a.builtin }),
            )
        })
        .collect();
    let ui_prefs = match ctx.deps.store.kv_get(KV_UI_PREFS).await {
        Ok(Some(v @ Value::Object(_))) => v,
        _ => json!({}),
    };
    let doc = json!({
        "ui": { "prefs": ui_prefs },
        "agents": { "defaults": defaults, "entries": entries },
        "mcp": { "servers": servers },
        "polymind": {
            "routing": serde_json::to_value(&cfg.routing).unwrap_or(Value::Null),
            "autoApprove": serde_json::to_value(&cfg.auto_approve).unwrap_or(Value::Null),
            "aliases": aliases_value(&cfg.aliases),
            "checkpointsEnabled": cfg.checkpoints_enabled,
            "globalInstructions": cfg.global_instructions,
            "maxTurns": cfg.max_turns,
        },
    });
    let hash = hash_of(&doc);
    ConfigDoc { doc, hash }
}

// ------------------------------------------------------------------ redaction

pub(crate) fn redact(doc: &Value) -> Value {
    let mut d = doc.clone();
    if let Some(servers) = d.pointer_mut("/mcp/servers").and_then(Value::as_object_mut) {
        for (_, s) in servers.iter_mut() {
            for k in ["env", "headers"] {
                if let Some(m) = s.get_mut(k).and_then(Value::as_object_mut) {
                    for (_, v) in m.iter_mut() {
                        *v = json!(REDACTED);
                    }
                }
            }
        }
    }
    d
}

fn is_sentinel(v: &Value) -> bool {
    matches!(v.as_str(), Some(s) if s == REDACTED || s == "***" || s == "[redacted]" || s == "<redacted>")
}

/// Put the real secret back wherever the UI echoed the sentinel.
pub(crate) fn restore_redacted(new: &mut Value, old: &Value) {
    let Some(servers) = new.pointer_mut("/mcp/servers").and_then(Value::as_object_mut) else { return };
    for (name, s) in servers.iter_mut() {
        for k in ["env", "headers"] {
            let Some(m) = s.get_mut(k).and_then(Value::as_object_mut) else { continue };
            for (key, v) in m.iter_mut() {
                if is_sentinel(v) {
                    if let Some(prev) = old.pointer(&format!("/mcp/servers/{}/{k}/{}", ptr_esc(name), ptr_esc(key))) {
                        *v = prev.clone();
                    }
                }
            }
            // A sentinel with no saved secret behind it (renamed server or key) must never be stored as the value.
            m.retain(|_, v| !is_sentinel(v));
        }
    }
}

fn ptr_esc(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

// ------------------------------------------------------------------ merge patch

/// RFC 7396 merge patch; arrays of objects carrying an `id` merge by id unless the path is in `replace`.
pub(crate) fn merge_patch(target: &mut Value, patch: &Value, path: &str, replace: &[String]) {
    match patch {
        Value::Object(pm) => {
            if !target.is_object() {
                *target = Value::Object(Map::new());
            }
            let tm = target.as_object_mut().expect("object");
            for (k, v) in pm {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                if v.is_null() {
                    tm.remove(k);
                } else {
                    let slot = tm.entry(k.clone()).or_insert(Value::Null);
                    merge_patch(slot, v, &p, replace);
                }
            }
        }
        Value::Array(pa) if !replace.iter().any(|r| r == path) && target.is_array() && pa.iter().all(|x| x.get("id").is_some()) && !pa.is_empty() => {
            let ta = target.as_array_mut().expect("array");
            for item in pa {
                let id = item.get("id").cloned();
                match ta.iter_mut().find(|t| t.get("id") == id.as_ref()) {
                    Some(t) => merge_patch(t, item, path, replace),
                    None => ta.push(item.clone()),
                }
            }
        }
        other => *target = other.clone(),
    }
}

/// Dotted paths that differ (stops at depth 4 or at non-objects).
pub(crate) fn changed_paths(old: &Value, new: &Value) -> Vec<String> {
    fn walk(path: &str, depth: usize, a: &Value, b: &Value, out: &mut Vec<String>) {
        if a == b {
            return;
        }
        match (a, b) {
            (Value::Object(x), Value::Object(y)) if depth < 4 => {
                let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
                keys.sort();
                keys.dedup();
                for k in keys {
                    let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                    walk(&p, depth + 1, x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), out);
                }
            }
            _ => out.push(path.to_string()),
        }
    }
    let mut out = Vec::new();
    walk("", 0, old, new, &mut out);
    out
}

// ------------------------------------------------------------------ apply

fn issue(path: &str, message: impl Into<String>) -> RpcError {
    let m: String = message.into();
    RpcError::invalid(format!("invalid config: {path}: {m}")).with_details(json!({ "issues": [{ "path": path, "message": m }] }))
}

/// Validate `new` and apply the differences to Polymind. Returns the changed paths.
async fn apply(ctx: &Arc<UiCtx>, old: &Value, new: &Value) -> Result<Vec<String>, RpcError> {
    let paths = changed_paths(old, new);
    if paths.is_empty() {
        return Ok(paths);
    }
    if !new.is_object() {
        return Err(issue("", "config must be an object"));
    }
    // A section or setting nobody reads would be "saved" without an effect.
    for (at, known) in [("", &["ui", "agents", "mcp", "polymind", "$schema"][..]), ("/polymind", &["routing", "autoApprove", "aliases", "checkpointsEnabled", "globalInstructions", "maxTurns"][..])] {
        if let Some(k) = new.pointer(at).and_then(Value::as_object).and_then(|m| m.keys().find(|k| !known.contains(&k.as_str()))) {
            let shown: String = k.chars().take(80).collect();
            return Err(issue(&format!("{at}/{shown}").trim_start_matches('/').replace('/', "."), "unknown setting"));
        }
    }
    if old.pointer("/agents/entries") != new.pointer("/agents/entries") {
        return Err(issue("agents.entries", "agent profiles are managed in Polymind (Agents), not through the config document"));
    }
    let mut cfg: EngineConfig = ctx.deps.engine.config();
    // Only sections that changed are parsed back: the document shows some values in a lossy string form (an alias'
    // fallbacks, a plan model's fallbacks), so re-reading an untouched section would silently drop them.
    let differs = |ptr: &str| old.pointer(ptr) != new.pointer(ptr);

    if let Some(m) = new.pointer("/agents/defaults/model").filter(|_| differs("/agents/defaults/model")) {
        let (primary, fallbacks) = match m {
            Value::String(s) => (Some(s.clone()), vec![]),
            Value::Object(o) => (o.get("primary").and_then(Value::as_str).map(str::to_string), o.get("fallbacks").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()),
            _ => return Err(issue("agents.defaults.model", "expected string or {primary,fallbacks}")),
        };
        if let Some(p) = primary {
            // "polymind/auto" keeps the kind of Auto that is set (or the free one of a fresh install)
            let mut t = default_param(&json!(p), "model", Some(&cfg.default_target)).map_err(|_| issue("agents.defaults.model.primary", format!("'{p}' is not provider/model")))?;
            if let RouteTarget::Model { fallbacks: fb, .. } = &mut t {
                *fb = fallbacks.iter().filter_map(|f| f.parse::<ModelRef>().ok()).collect();
            }
            cfg.default_target = t;
        }
    }
    if differs("/agents/defaults/planModel") {
        cfg.default_plan_target = match new.pointer("/agents/defaults/planModel") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(Value::String(s)) => Some(default_param(&json!(s), "planModel", cfg.default_plan_target.as_ref()).map_err(|_| issue("agents.defaults.planModel", format!("'{s}' is not provider/model")))?),
            Some(_) => return Err(issue("agents.defaults.planModel", "expected a string")),
        };
    }
    if let Some(pm) = new.get("polymind") {
        let field = |k: &str| pm.get(k).filter(|_| differs(&format!("/polymind/{k}")));
        if let Some(v) = field("routing") {
            // the same rules as the Routing page: ids are normalised, unknown providers refused
            let prefs = prefs_from(v)?;
            check_providers_known(ctx, &prefs, Some(&cfg.routing)).await?;
            cfg.routing = prefs;
        }
        if let Some(v) = field("autoApprove") {
            cfg.auto_approve = serde_json::from_value(v.clone()).map_err(|e| issue("polymind.autoApprove", e.to_string()))?;
        }
        if let Some(v) = field("aliases") {
            cfg.aliases = aliases_from_doc(v, &cfg.aliases)?;
        }
        if let Some(b) = field("checkpointsEnabled") {
            cfg.checkpoints_enabled = b.as_bool().ok_or_else(|| issue("polymind.checkpointsEnabled", "expected boolean"))?;
        }
        if let Some(s) = field("globalInstructions") {
            let s = s.as_str().ok_or_else(|| issue("polymind.globalInstructions", "expected string"))?;
            if s.chars().count() > GLOBAL_INSTRUCTIONS_MAX {
                return Err(issue("polymind.globalInstructions", format!("too long ({GLOBAL_INSTRUCTIONS_MAX} characters at most)")));
            }
            cfg.global_instructions = s.to_string();
        }
        if let Some(n) = field("maxTurns") {
            cfg.max_turns = n.as_u64().filter(|n| (1..=1000).contains(n)).ok_or_else(|| issue("polymind.maxTurns", "expected 1..1000"))? as u32;
        }
    }

    // MCP servers: validate everything first, then apply.
    let existing = ctx.deps.mcp.list().await;
    let empty = Map::new();
    let new_servers = new.pointer("/mcp/servers").and_then(Value::as_object).unwrap_or(&empty);
    let old_servers = old.pointer("/mcp/servers").and_then(Value::as_object).unwrap_or(&empty);
    let mut to_save: Vec<McpServerConfig> = Vec::new();
    let mut toggles: Vec<(String, bool)> = Vec::new();
    for (name, entry) in new_servers {
        if old_servers.get(name) == Some(entry) {
            continue;
        }
        let prev = existing.iter().find(|s| &s.config.name == name).map(|s| &s.config);
        let cfg_new = mcp_from_entry(name, entry, prev).map_err(|m| issue(&format!("mcp.servers.{name}"), m))?;
        match prev {
            Some(p) if p.transport == cfg_new.transport && p.auto_approve == cfg_new.auto_approve && p.timeout_secs == cfg_new.timeout_secs => {
                toggles.push((name.clone(), cfg_new.enabled));
            }
            _ => to_save.push(cfg_new),
        }
    }
    let removed: Vec<String> = old_servers.keys().filter(|k| !new_servers.contains_key(*k)).cloned().collect();

    if old.pointer("/ui/prefs") != new.pointer("/ui/prefs") {
        let prefs = match new.pointer("/ui/prefs") {
            Some(v @ Value::Object(_)) => v.clone(),
            _ => json!({}),
        };
        ctx.deps.store.kv_set(KV_UI_PREFS, &prefs).await?;
    }
    // commit: engine config + persisted settings
    ctx.deps.engine.update_config(cfg.clone());
    let mut settings = match ctx.deps.store.kv_get(KV_SETTINGS).await? {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    if let Ok(Value::Object(c)) = serde_json::to_value(&cfg) {
        for &k in PERSISTED_ENGINE_KEYS {
            if let Some(v) = c.get(k) {
                settings.insert(k.to_string(), v.clone());
            }
        }
    }
    ctx.deps.store.kv_set(KV_SETTINGS, &Value::Object(settings)).await?;

    for name in removed {
        ctx.deps.mcp.delete(&name).await?;
    }
    for (name, enabled) in toggles {
        ctx.deps.mcp.set_enabled(&name, enabled).await?;
    }
    for c in to_save {
        let mcp = ctx.deps.mcp.clone();
        let c2 = ctx.clone();
        tokio::spawn(async move {
            if let Err(e) = mcp.save(c).await {
                tracing::warn!("saving MCP server failed: {e}");
            }
            c2.emit_event("config.changed", json!({ "path": "", "changedPaths": ["mcp"], "hash": Value::Null, "ts": now() }));
        });
    }
    Ok(paths)
}

fn config_path(ctx: &UiCtx) -> String {
    ctx.cfg.data_dir.as_ref().map(|d| d.join("config.json").display().to_string()).unwrap_or_else(|| "polymind-config.json".into())
}

fn snapshot(ctx: &UiCtx, d: &ConfigDoc) -> Value {
    let red = redact(&d.doc);
    json!({
        "path": config_path(ctx),
        "exists": true,
        "raw": serde_json::to_string_pretty(&red).unwrap_or_default(),
        "parsed": red,
        "sourceConfig": red,
        "resolved": red,
        "runtimeConfig": red,
        "config": red,
        "valid": true,
        "hash": d.hash,
        "configRevisionHash": d.hash,
        "appliedConfigHash": d.hash,
        "issues": [],
        "warnings": [],
        "legacyIssues": [],
    })
}

pub(crate) async fn get(ctx: &Arc<UiCtx>) -> RpcResult {
    let d = build_doc(ctx).await;
    Ok(snapshot(ctx, &d))
}

fn check_hash(p: &Value, current: &str, require: bool) -> Result<(), RpcError> {
    match p_str(p, "baseHash") {
        None if require => Err(RpcError::invalid("config base hash required; re-run config.get and retry")),
        Some(h) if h != current => Err(RpcError::invalid("config changed since last load; re-run config.get and retry")),
        _ => Ok(()),
    }
}

fn parse_raw(p: &Value) -> Result<Value, RpcError> {
    let raw = p.get("raw").and_then(Value::as_str).ok_or_else(|| RpcError::invalid("raw required"))?;
    serde_json::from_str::<Value>(raw)
        .or_else(|_| json5::from_str::<Value>(raw))
        .map_err(|e| RpcError::invalid(format!("invalid config: could not parse raw: {e}")))
}

async fn commit(ctx: &Arc<UiCtx>, old: &ConfigDoc, new: Value, summary: bool) -> RpcResult {
    let changed = apply(ctx, &old.doc, &new).await?;
    let fresh = build_doc(ctx).await;
    if !changed.is_empty() {
        ctx.emit_event("config.changed", json!({ "path": config_path(ctx), "changedPaths": changed, "hash": fresh.hash, "ts": now() }));
    }
    let mut out = json!({ "ok": true, "path": config_path(ctx), "hash": fresh.hash });
    if changed.is_empty() {
        out["noop"] = json!(true);
        out["changedPaths"] = json!([]);
    }
    if !summary {
        out["config"] = redact(&fresh.doc);
    }
    Ok(out)
}

/// Does this change turn YOLO (approve everything, dangerous actions included) on?
fn yolo_turned_on(old: &Value, new: &Value) -> bool {
    let on = |d: &Value| d.pointer("/polymind/autoApprove/yolo").and_then(Value::as_bool) == Some(true);
    !on(old) && on(new)
}

/// Turning YOLO on through the config document needs the same explicit acknowledgement as
/// `polymind.coding.autoApprove.set` (`acknowledgeYolo: true`); without it nothing is applied.
fn check_yolo_ack(p: &Value, old: &Value, new: &Value) -> Result<(), RpcError> {
    if yolo_turned_on(old, new) && p_bool(p, "acknowledgeYolo") != Some(true) {
        return Err(RpcError::invalid("YOLO approves every action including dangerous ones; set acknowledgeYolo:true to confirm")
            .with_detail_code("YOLO_NOT_ACKNOWLEDGED"));
    }
    Ok(())
}

pub(crate) async fn set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let _g = ctx.config_lock.lock().await;
    let cur = build_doc(ctx).await;
    check_hash(p, &cur.hash, true)?;
    let mut new = parse_raw(p)?;
    restore_redacted(&mut new, &cur.doc);
    check_yolo_ack(p, &cur.doc, &new)?;
    commit(ctx, &cur, new, false).await
}

pub(crate) async fn patch(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let _g = ctx.config_lock.lock().await;
    let cur = build_doc(ctx).await;
    check_hash(p, &cur.hash, false)?;
    let patch = parse_raw(p)?;
    if !patch.is_object() {
        return Err(RpcError::invalid("config.patch raw must be a JSON object"));
    }
    let replace = p_str_list(p, "replacePaths");
    let mut new = cur.doc.clone();
    merge_patch(&mut new, &patch, "", &replace);
    restore_redacted(&mut new, &cur.doc);
    check_yolo_ack(p, &cur.doc, &new)?;
    commit(ctx, &cur, new, p_str(p, "response") == Some("summary")).await
}

pub(crate) fn schema() -> RpcResult {
    Ok(config_schema())
}

pub(crate) fn config_schema() -> Value {
    let string_list = json!({ "type": "array", "items": { "type": "string" } });
    let string_map = json!({ "type": "object", "additionalProperties": { "type": ["string", "number", "boolean"] } });
    json!({
        "schema": {
            "type": "object",
            "properties": {
                "agents": {
                    "type": "object",
                    "title": "Agents",
                    "properties": {
                        "defaults": {
                            "type": "object",
                            "properties": {
                                "model": {
                                    "type": "object",
                                    "title": "Default model",
                                    "properties": {
                                        "primary": { "type": "string", "title": "Primary model", "description": "provider/model, polymind/auto or preset/<slug>" },
                                        "fallbacks": { "type": "array", "items": { "type": "string" }, "title": "Fallback models" },
                                    },
                                },
                                "planModel": { "type": "string", "title": "Plan mode model", "description": "Optional separate model for Plan mode" },
                            },
                        },
                        "entries": { "type": "object", "additionalProperties": { "type": "object" } },
                    },
                },
                "mcp": {
                    "type": "object",
                    "title": "MCP",
                    "properties": {
                        "servers": {
                            "type": "object",
                            "additionalProperties": {
                                "type": "object",
                                "properties": {
                                    "enabled": { "type": "boolean" },
                                    "transport": { "enum": ["stdio", "sse", "streamable-http"] },
                                    "command": { "type": "string" },
                                    "args": string_list.clone(),
                                    "env": string_map.clone(),
                                    "url": { "type": "string" },
                                    "headers": string_map,
                                    "autoApprove": string_list.clone(),
                                    "timeoutSecs": { "type": "integer" },
                                },
                            },
                        },
                    },
                },
                "polymind": {
                    "type": "object",
                    "title": "Polymind",
                    "properties": {
                        "routing": {
                            "type": "object",
                            "title": "Routing",
                            "properties": {
                                "sort": { "enum": ["free_first", "price", "throughput", "latency", "quality"], "default": "free_first" },
                                "order": string_list.clone(),
                                "only": string_list.clone(),
                                "ignore": string_list.clone(),
                                "allowFallbacks": { "type": "boolean", "default": true },
                                "requireCapabilities": { "type": "boolean", "default": true },
                                "maxPriceInput": { "type": "number" },
                                "maxPriceOutput": { "type": "number" },
                                "freeOnly": { "type": "boolean", "default": false },
                            },
                        },
                        "autoApprove": {
                            "type": "object",
                            "title": "Auto-approve",
                            "properties": {
                                "readProject": { "type": "boolean" },
                                "readAll": { "type": "boolean" },
                                "editProject": { "type": "boolean" },
                                "editAll": { "type": "boolean" },
                                "executeSafe": { "type": "boolean" },
                                "executeAll": { "type": "boolean" },
                                "browser": { "type": "boolean" },
                                "network": { "type": "boolean" },
                                "mcp": { "type": "boolean" },
                                "mcpToolAllowlist": string_list,
                                "notify": { "type": "boolean" },
                                "yolo": { "type": "boolean" },
                            },
                        },
                        "aliases": { "type": "object", "additionalProperties": { "type": "string" }, "title": "@mention aliases" },
                        "checkpointsEnabled": { "type": "boolean", "default": true },
                        "globalInstructions": { "type": "string" },
                        "maxTurns": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    },
                },
            },
        },
        "uiHints": {
            "agents": { "label": "Agents", "group": "Models", "order": 10 },
            "agents.defaults.model.primary": { "label": "Default model", "group": "Models", "order": 10, "placeholder": "polymind/auto", "help": "Used for new chats. polymind/auto routes to the best free model." },
            "agents.defaults.model.fallbacks": { "label": "Fallback models", "order": 11 },
            "agents.defaults.planModel": { "label": "Plan mode model", "order": 12, "advanced": true },
            "mcp.servers.*.env.*": { "label": "Value", "sensitive": true },
            "mcp.servers.*.headers.*": { "label": "Value", "sensitive": true },
            "polymind": { "label": "Polymind", "group": "Polymind", "order": 20 },
            "polymind.routing": { "label": "Routing", "help": "OpenRouter-style provider routing for auto/fallback requests." },
            "polymind.routing.sort": { "label": "Sort candidates by", "order": 1 },
            "polymind.routing.freeOnly": { "label": "Only free models", "order": 2 },
            "polymind.autoApprove": { "label": "Auto-approve", "help": "Which tool calls run without asking." },
            "polymind.autoApprove.yolo": { "label": "Approve everything (YOLO)", "advanced": true },
            "polymind.aliases": { "label": "@mention aliases", "help": "e.g. claude -> anthropic/claude-sonnet-4-5", "advanced": true },
            "polymind.checkpointsEnabled": { "label": "Checkpoints", "help": "Snapshot the project after every edit so you can restore it." },
            "polymind.globalInstructions": { "label": "Global instructions", "multiline": true },
            "polymind.maxTurns": { "label": "Max agent turns per run", "advanced": true },
        },
        "version": env!("CARGO_PKG_VERSION"),
        "generatedAt": "2026-12-21T00:00:00Z",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_yolo_on_needs_the_acknowledgement() {
        let off = json!({ "polymind": { "autoApprove": { "yolo": false } } });
        let on = json!({ "polymind": { "autoApprove": { "yolo": true } } });
        let e = check_yolo_ack(&json!({}), &off, &on).unwrap_err();
        assert_eq!(e.details.unwrap()["code"], "YOLO_NOT_ACKNOWLEDGED");
        assert!(check_yolo_ack(&json!({ "acknowledgeYolo": true }), &off, &on).is_ok());
        // already on, or turning it off, needs nothing
        assert!(check_yolo_ack(&json!({}), &on, &on).is_ok());
        assert!(check_yolo_ack(&json!({}), &on, &off).is_ok());
        assert!(check_yolo_ack(&json!({}), &json!({}), &json!({ "polymind": {} })).is_ok());
    }

    #[test]
    fn merge_patch_semantics() {
        let mut t = json!({"a":{"b":1,"c":2},"arr":[1,2],"items":[{"id":"x","v":1}]});
        merge_patch(&mut t, &json!({"a":{"b":null,"d":3},"arr":[9],"items":[{"id":"x","w":2},{"id":"y"}]}), "", &[]);
        assert_eq!(t["a"], json!({"c":2,"d":3}));
        assert_eq!(t["arr"], json!([9]));
        assert_eq!(t["items"], json!([{"id":"x","v":1,"w":2},{"id":"y"}]));
        let mut r = json!({"items":[{"id":"x"}]});
        merge_patch(&mut r, &json!({"items":[{"id":"z"}]}), "", &["items".to_string()]);
        assert_eq!(r["items"], json!([{"id":"z"}]));
    }

    #[test]
    fn redaction_roundtrip() {
        let doc = json!({"mcp":{"servers":{"s/1":{"env":{"K":"secret"},"headers":{"A":"b"}}}}});
        let red = redact(&doc);
        assert_eq!(red["mcp"]["servers"]["s/1"]["env"]["K"], REDACTED);
        let mut echoed = red.clone();
        echoed["mcp"]["servers"]["s/1"]["env"]["NEW"] = json!("plain");
        restore_redacted(&mut echoed, &doc);
        assert_eq!(echoed["mcp"]["servers"]["s/1"]["env"]["K"], "secret");
        assert_eq!(echoed["mcp"]["servers"]["s/1"]["headers"]["A"], "b");
        assert_eq!(echoed["mcp"]["servers"]["s/1"]["env"]["NEW"], "plain");
    }

    #[test]
    fn echoed_sentinel_without_a_saved_secret_is_dropped() {
        let old = json!({"mcp":{"servers":{"a":{"env":{"K":"secret"}}}}});
        // the UI renamed the server: there is no saved value behind the sentinel any more
        let mut new = json!({"mcp":{"servers":{"b":{"env":{"K":REDACTED,"P":"plain"}}}}});
        restore_redacted(&mut new, &old);
        assert_eq!(new["mcp"]["servers"]["b"]["env"], json!({"P":"plain"}));
    }

    #[test]
    fn saved_settings_are_restored_key_by_key() {
        let saved = json!({
            "defaultTarget": {"type":"model","model":"groq/llama-3","fallbacks":["ovh/gpt-oss-120b"]},
            "globalInstructions": "Be brief",
            "checkpointsEnabled": false,
            "maxTurns": 0,
            "routing": "not an object",
            "unrelated": 5,
        });
        let saved = saved.as_object().unwrap();
        let (cfg, n) = settings_onto(EngineConfig::default(), saved);
        assert_eq!(n, 3, "bad routing and an out-of-range maxTurns are skipped");
        assert_eq!(cfg.global_instructions, "Be brief");
        assert!(!cfg.checkpoints_enabled);
        assert_eq!(cfg.max_turns, 60);
        match &cfg.default_target {
            RouteTarget::Model { model, fallbacks } => {
                assert_eq!(model.to_string(), "groq/llama-3");
                assert_eq!(fallbacks.len(), 1);
            }
            other => panic!("unexpected {other:?}"),
        }
        let (_, n) = settings_onto(EngineConfig::default(), &Map::new());
        assert_eq!(n, 0);
    }

    #[test]
    fn settings_written_by_other_pages_restore_too() {
        // `polymind.coding.autoApprove.set` stores the serde form of AutoApprove; the access and labs pages keep their
        // own keys in the same record. Those must neither break the restore nor be applied as engine settings.
        let aa = AutoApprove { edit_project: true, mcp_tool_allowlist: vec!["mcp__fs__read".into()], ..AutoApprove::default() };
        let mut saved = Map::new();
        saved.insert("autoApprove".into(), serde_json::to_value(&aa).unwrap());
        saved.insert("aliases".into(), json!([{ "handle": "fast", "target": { "type": "model", "model": "groq/llama-3", "fallbacks": [] } }]));
        saved.insert("labs".into(), json!({ "anything": true }));
        saved.insert("roles".into(), json!(["x"]));
        let (cfg, n) = settings_onto(EngineConfig::default(), &saved);
        assert_eq!(n, 2);
        assert_eq!(cfg.auto_approve, aa);
        assert_eq!(cfg.aliases.len(), 1);
        assert_eq!(cfg.aliases[0].handle, "fast");
        // a partial (older) autoApprove keeps the conservative defaults for the missing toggles
        let mut old = Map::new();
        old.insert("autoApprove".into(), json!({ "readProject": true, "yolo": false }));
        let (cfg, n) = settings_onto(EngineConfig::default(), &old);
        assert_eq!(n, 1);
        assert!(!cfg.auto_approve.execute_all);
    }

    #[test]
    fn every_persisted_key_is_an_engine_setting() {
        let v = serde_json::to_value(EngineConfig::default()).unwrap();
        for k in PERSISTED_ENGINE_KEYS {
            assert!(v.get(*k).is_some(), "'{k}' is not an EngineConfig field: it would never be saved or restored");
        }
    }

    #[test]
    fn aliases_keep_their_fallbacks_and_handles_are_checked() {
        let model: ModelRef = "anthropic/claude-x".parse().unwrap();
        let fb: ModelRef = "openai/gpt-x".parse().unwrap();
        let cur = vec![ModelAlias { handle: "claude".into(), target: RouteTarget::Model { model, fallbacks: vec![fb] } }];
        let out = aliases_from_doc(&json!({"claude":"anthropic/claude-x","@Fast":"groq/llama"}), &cur).unwrap();
        let get = |h: &str| out.iter().find(|a| a.handle == h).unwrap_or_else(|| panic!("{h} missing"));
        assert!(matches!(&get("claude").target, RouteTarget::Model { fallbacks, .. } if fallbacks.len() == 1), "unchanged alias keeps fallbacks");
        assert!(matches!(&get("fast").target, RouteTarget::Model { .. }), "'@Fast' is stored as 'fast'");
        let changed = aliases_from_doc(&json!({"claude":"anthropic/claude-y"}), &cur).unwrap();
        assert!(matches!(&changed[0].target, RouteTarget::Model { fallbacks, .. } if fallbacks.is_empty()));
        assert!(aliases_from_doc(&json!({"bad handle":"a/b"}), &[]).is_err());
        assert!(aliases_from_doc(&json!({"x":"a/b","@X":"a/c"}), &[]).is_err(), "duplicate after normalising");
    }

    #[test]
    fn hash_is_order_independent_and_changes() {
        let a = json!({"x":1,"y":{"b":1,"a":2}});
        let b = json!({"y":{"a":2,"b":1},"x":1});
        assert_eq!(hash_of(&a), hash_of(&b));
        assert_ne!(hash_of(&a), hash_of(&json!({"x":2})));
        assert_eq!(hash_of(&a).len(), 64);
    }

    #[test]
    fn changed_paths_lists_leaves() {
        let p = changed_paths(&json!({"a":{"b":1,"c":2}}), &json!({"a":{"b":1,"c":3},"d":1}));
        assert_eq!(p, vec!["a.c".to_string(), "d".to_string()]);
    }

    #[test]
    fn mcp_entry_roundtrip() {
        let e = json!({"transport":"stdio","command":"npx","args":["-y","x"],"env":{"A":"1"},"enabled":false});
        let c = mcp_from_entry("srv", &e, None).unwrap();
        assert!(!c.enabled);
        assert!(matches!(&c.transport, McpTransport::Stdio { command, .. } if command == "npx"));
        assert!(mcp_from_entry("bad", &json!({"transport":"stdio"}), None).is_err());
        assert!(mcp_from_entry("bad", &json!({"transport":"carrier-pigeon"}), None).is_err());
    }

    #[test]
    fn schema_has_polymind_section() {
        let s = config_schema();
        assert!(s["schema"]["properties"]["polymind"]["properties"]["routing"].is_object());
        assert!(s["uiHints"]["mcp.servers.*.env.*"]["sensitive"].as_bool().unwrap());
    }
}
