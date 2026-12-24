//! `config.*`: a virtual OpenClaw config document over Polymind settings (spec 5.4).
//!
//! Sections: `agents.defaults.*` (default model), `mcp.servers.*` (MCP manager), `polymind.*`
//! (routing prefs, auto-approve, aliases, checkpoints, global instructions). Secrets (MCP env/headers)
//! are redacted with the OpenClaw sentinel and restored on write; the secret parts of an MCP address or argument are
//! masked the way the MCP page masks them. A hidden value that cannot be restored is refused, never saved or dropped.
//! Nobody reviews a tool server that is written here, so one that is new or runs something else is saved switched off
//! (`notices` in the answer say so), and its tools are approved by the rules of `polymind.mcp.setAutoApprove`. A server
//! that does not say `enabled` stays as it is. A document that is refused saves nothing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use pm_engine::EngineConfig;
use pm_mcp::TIMEOUT_MAX;
use pm_types::*;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::polymind_accounts::{check_aliases_known, check_providers_known, check_target_known, default_param, fallback_refs, first_default, read_prefs};
use crate::convert::*;
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::wire::*;

pub const REDACTED: &str = "__OPENCLAW_REDACTED__";

/// Global instructions go into every prompt; this is far above any sensible text and stops a pasted file from
/// eating the whole context window.
const GLOBAL_INSTRUCTIONS_MAX: usize = 100_000;

/// How long an answer waits for the MCP servers it saved to start. A start that takes longer goes on in the background.
const SERVER_START_WAIT: Duration = Duration::from_secs(2);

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
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// How the server of a document entry is reached.
fn transport_name(e: &Value) -> &str {
    e.get("transport").and_then(Value::as_str).unwrap_or(if e.get("url").is_some() { "streamable-http" } else { "stdio" })
}

/// The settings `e` gives anew (they are not in the saved entry `was`) that a server of its kind does not use: a command for
/// one that has an address, an address for one that runs a command.
fn ignored_settings(e: &Value, was: Option<&Value>) -> Vec<&'static str> {
    let unused: &[&'static str] = if transport_name(e) == "stdio" { &["url", "headers"] } else { &["command", "args", "env"] };
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    let given = |k: &&&str| e.get(**k).is_some_and(|v| !empty(v) && was.and_then(|w| w.get(**k)) != Some(v));
    unused.iter().filter(given).copied().collect()
}

/// The server config behind a document entry. An error names the setting it is about (empty: the whole entry). What an
/// older version saved stays valid as long as it is not changed. Without `enabled` a saved server stays as it is; a new
/// one is saved switched off in any case ([`server_change`]).
fn mcp_from_entry(tr: bool, name: &str, e: &Value, old: Option<&McpServerConfig>) -> Result<McpServerConfig, (&'static str, String)> {
    for k in ["env", "headers"] {
        let unreadable = |k: &String| k.trim().is_empty() || pm_remote_proto::names::has_hidden(k);
        if e.get(k).and_then(Value::as_object).is_some_and(|m| m.keys().any(unreadable)) {
            return Err((k, say(tr, "a name in it is empty or has invisible characters", "içindeki bir ad boş ya da görünmeyen karakter içeriyor")));
        }
    }
    let transport_name = transport_name(e);
    let transport = match transport_name {
        "stdio" => {
            let command = e.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| ("command", say(tr, "command required for stdio servers", "stdio sunucuları için komut gerekli")))?;
            McpTransport::Stdio {
                command: command.to_string(),
                args: e.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
                env: str_map(e.get("env")),
            }
        }
        "streamable-http" | "sse" => {
            let url = e.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| ("url", say(tr, "url required for http servers", "http sunucuları için adres gerekli")))?.to_string();
            let saved = old.and_then(|o| match &o.transport {
                McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } => Some(url),
                McpTransport::Stdio { .. } => None,
            });
            if saved != Some(&url) && pm_mcp::check_address(name, &url).is_err() {
                return Err(("url", say(tr, "the address must start with https:// or http://, name a host and not be overly long", "adres https:// ya da http:// ile başlamalı, bir sunucu adı içermeli ve aşırı uzun olmamalı")));
            }
            let headers = str_map(e.get("headers"));
            if transport_name == "sse" {
                McpTransport::Sse { url, headers }
            } else {
                McpTransport::StreamableHttp { url, headers }
            }
        }
        other => return Err(("transport", say(tr, format!("unknown transport '{}'", brief(other)), format!("bilinmeyen bağlantı türü '{}'", brief(other))))),
    };
    let timeout_secs = match e.get("timeoutSecs").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => match v.as_u64() {
            Some(t) if (1..=TIMEOUT_MAX).contains(&t) || old.and_then(|o| o.timeout_secs) == Some(t) => Some(t),
            _ => return Err(("timeoutSecs", say(tr, format!("expected 1..{TIMEOUT_MAX}"), format!("1 ile {TIMEOUT_MAX} arasında olmalı")))),
        },
    };
    Ok(McpServerConfig {
        name: name.to_string(),
        transport,
        enabled: e.get("enabled").and_then(Value::as_bool).unwrap_or(old.is_none_or(|o| o.enabled)),
        auto_approve: {
            let mut seen = std::collections::HashSet::new();
            let names = e.get("autoApprove").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
            names.filter(|n| seen.insert(*n)).map(str::to_string).collect()
        },
        // the document shows both whenever they are set, so a missing one was taken out
        timeout_secs,
        catalog_id: old.and_then(|o| o.catalog_id.clone()),
    })
}

fn aliases_value(a: &[ModelAlias]) -> Value {
    Value::Object(a.iter().map(|x| (x.handle.clone(), json!(target_to_string(&x.target)))).collect())
}

/// `polymind.aliases` (handle -> target string) back to aliases. An entry whose string still names the alias' current
/// target keeps that target as is (its fallbacks are not shown in the document).
fn aliases_from_doc(tr: bool, v: &Value, current: &[ModelAlias]) -> Result<Vec<ModelAlias>, RpcError> {
    let obj = v.as_object().ok_or_else(|| issue(tr, "polymind.aliases", say(tr, "expected an object handle -> model", "takma ad -> model biçiminde bir nesne olmalı")))?;
    let mut list: Vec<ModelAlias> = Vec::new();
    for (h, t) in obj {
        let path = format!("polymind.aliases.{h}");
        let handle = h.trim().trim_start_matches('@').to_ascii_lowercase();
        if handle.is_empty() || handle.len() > 32 || !handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(issue(tr, &path, say(tr, "alias handles may only use letters, digits, '-' and '_'", "takma adlarda yalnızca harf (a-z), rakam, '-' ve '_' kullanılabilir")));
        }
        if list.iter().any(|a| a.handle == handle) {
            return Err(issue(tr, &path, say(tr, format!("duplicate alias @{handle}"), format!("@{handle} takma adı iki kez var"))));
        }
        let s = t.as_str().ok_or_else(|| issue(tr, &path, expected(tr, &["string"])))?;
        let target = match current.iter().find(|a| a.handle == handle && target_to_string(&a.target) == s.trim()) {
            Some(a) => a.target.clone(),
            None => parse_target(s).ok_or_else(|| issue(tr, &path, not_a_model(tr, s)))?,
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
    for (_, s) in d.pointer_mut("/mcp/servers").and_then(Value::as_object_mut).into_iter().flatten() {
        redact_server(s);
    }
    d
}

fn redact_server(s: &mut Value) {
    for k in ["env", "headers"] {
        for (_, v) in s.get_mut(k).and_then(Value::as_object_mut).into_iter().flatten() {
            *v = json!(REDACTED);
        }
    }
    // (the arguments first: how they are shown depends on the command)
    if let Some(args) = args_of(s) {
        s["args"] = json!(pm_mcp::shown_args(command_of(s), &args));
    }
    for (k, mask) in MASKED_TEXTS {
        if let Some(shown) = s.get(k).and_then(Value::as_str).map(mask) {
            s[k] = json!(shown);
        }
    }
}

type Mask = fn(&str) -> String;

/// The settings of a server that may hold a secret inside their text, and how they are shown.
const MASKED_TEXTS: [(&str, Mask); 2] = [("url", pm_mcp::mask_url), ("command", pm_mcp::mask_command)];

fn command_of(s: &Value) -> &str {
    s.get("command").and_then(Value::as_str).unwrap_or_default()
}

/// The arguments of a server entry; `None` when there are none or one is not a text (`apply` refuses that).
fn args_of(s: &Value) -> Option<Vec<String>> {
    s.get("args")?.as_array()?.iter().map(|a| a.as_str().map(str::to_string)).collect()
}

/// Whether a variable or header stands for the hidden value, in any way it is written.
fn is_sentinel(v: &Value) -> bool {
    v.as_str().is_some_and(pm_mcp::is_placeholder)
}

/// Put the real secret back wherever the UI echoed the sentinel or a mask. One without a clear saved value behind it
/// stays as it is, and `apply` refuses it ([`has_unknown_secret`]).
pub(crate) fn restore_redacted(new: &mut Value, old: &Value) {
    let none = Map::new();
    let saved = old.pointer("/mcp/servers").and_then(Value::as_object).unwrap_or(&none);
    let Some(servers) = new.pointer_mut("/mcp/servers").and_then(Value::as_object_mut) else { return };
    let gone: Vec<&Value> = saved.iter().filter(|(k, _)| !servers.contains_key(*k)).map(|(_, v)| v).collect();
    for (name, s) in servers.iter_mut() {
        if let Some(prev) = saved.get(name).or_else(|| renamed_from(s, &gone)) {
            restore_server(s, prev);
        }
    }
}

/// The removed server that `s` is under a new name: it runs the same thing, with every value as it was shown. `None`
/// when several fit and their hidden values differ.
fn renamed_from<'a>(s: &Value, gone: &[&'a Value]) -> Option<&'a Value> {
    const RUNS: [&str; 6] = ["transport", "command", "args", "url", "env", "headers"];
    let same = |a: &Value, b: &Value| RUNS.iter().all(|k| a.get(k) == b.get(k));
    let mut fits = gone.iter().filter(|o| {
        let mut shown = (**o).clone();
        redact_server(&mut shown);
        same(&shown, s)
    });
    let first = *fits.next()?;
    fits.all(|o| same(o, first)).then_some(first)
}

fn restore_server(s: &mut Value, prev: &Value) {
    for k in ["env", "headers"] {
        for (key, v) in s.get_mut(k).and_then(Value::as_object_mut).into_iter().flatten() {
            if is_sentinel(v) {
                if let Some(p) = prev.get(k).and_then(|m| m.get(key)) {
                    *v = p.clone();
                }
            }
        }
    }
    // An address or command sent back as it was shown is the saved one. (One changed around the mask is refused in
    // `apply`: the real value cannot be put back in the right place.)
    for (k, mask) in MASKED_TEXTS {
        if let (Some(now), Some(p)) = (s.get(k).and_then(Value::as_str), prev.get(k).and_then(Value::as_str)) {
            if now == mask(p) {
                s[k] = json!(p);
            }
        }
    }
    // (left as they are when it is not certain which saved argument a mask stands for)
    if let Some(args) = args_of(s).zip(args_of(prev)).and_then(|(new, old)| pm_mcp::kept_args(command_of(prev), &new, &old)) {
        s["args"] = json!(args);
    }
}

/// Does a changed text of this server hold a mask or sentinel instead of the real value? It must never be saved as the
/// value, nor dropped without a word (a renamed server or variable, an address changed around its password).
fn has_unknown_secret(s: &Value, prev: Option<&Value>) -> bool {
    let masked = |v: &Value| v.as_str().is_some_and(|t| pm_mcp::has_mask(t) || t.contains(REDACTED));
    let old = |k: &str| prev.and_then(|p| p.get(k));
    let text = ["url", "command"].iter().any(|k| s.get(k).is_some_and(|v| masked(v) && old(k) != Some(v)));
    let old_args = old("args").and_then(Value::as_array);
    let arg = s.get("args").and_then(Value::as_array).into_iter().flatten().any(|a| masked(a) && !old_args.is_some_and(|o| o.contains(a)));
    let value = ["env", "headers"].iter().any(|k| {
        let m = s.get(k).and_then(Value::as_object);
        m.into_iter().flatten().any(|(key, v)| (masked(v) || is_sentinel(v)) && old(k).and_then(|o| o.get(key)) != Some(v))
    });
    // `--token ***`, `?token=***`
    let blank = |s: &Value| {
        let url = s.get("url").and_then(Value::as_str).is_some_and(pm_mcp::address_has_placeholder);
        url || args_of(s).is_some_and(|a| pm_mcp::args_have_placeholder(&a))
    };
    text || arg || value || (blank(s) && !prev.is_some_and(blank))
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

fn say(tr: bool, en: impl Into<String>, turkish: impl Into<String>) -> String {
    if tr { turkish.into() } else { en.into() }
}

/// A text of the user inside a message: hidden characters written out, long ones cut.
fn brief(s: &str) -> String {
    let shown: String = s.chars().take(80).map(|c| if pm_remote_proto::names::is_hidden_char(c) { format!("\\u{{{:04X}}}", c as u32) } else { c.to_string() }).collect();
    if s.chars().nth(80).is_some() { shown + "…" } else { shown }
}

fn issue(tr: bool, path: &str, message: impl Into<String>) -> RpcError {
    let m: String = message.into();
    let path: String = path.chars().take(200).collect::<String>();
    let path = path.split('.').map(|p| if p.chars().any(pm_remote_proto::names::is_hidden_char) { brief(p) } else { p.to_string() }).collect::<Vec<_>>().join(".");
    RpcError::invalid(format!("{}: {path}: {m}", say(tr, "invalid config", "geçersiz yapılandırma")))
        .with_details(json!({ "code": "invalid_config", "reason": "invalid_config", "issues": [{ "path": path, "message": m }] }))
}

/// "expected object or string"
fn expected(tr: bool, types: &[&str]) -> String {
    let turkish = |t: &&str| match *t {
        "object" => "nesne",
        "array" => "liste",
        "string" => "metin",
        "boolean" => "true ya da false",
        "number" => "sayı",
        "integer" => "tam sayı",
        _ => "başka bir tür",
    };
    say(tr, format!("expected {}", types.join(" or ")), format!("beklenen: {}", types.iter().map(turkish).collect::<Vec<_>>().join(" ya da ")))
}

fn not_a_model(tr: bool, given: &str) -> String {
    let given = brief(given);
    say(tr, format!("'{given}' is not provider/model"), format!("'{given}' sağlayıcı/model biçiminde değil"))
}

/// Refuses a changed part of the document that does not have the form the schema gives it: a value of the wrong type
/// (`{"ui": 5}` would clear the interface settings) or a setting nobody reads, which would be "saved" without an effect.
/// `null` and a missing setting mean "not set". A server entry may hold more than Polymind reads (other apps' fields).
fn check_form(tr: bool, path: &str, schema: &Value, old: &Value, new: &Value) -> Result<(), RpcError> {
    if old == new || new.is_null() {
        return Ok(());
    }
    let is = |t: &str| match t {
        "object" => new.is_object(),
        "array" => new.is_array(),
        "string" => new.is_string(),
        "boolean" => new.is_boolean(),
        "number" => new.is_number(),
        "integer" => new.is_u64() || new.is_i64(),
        _ => true,
    };
    let types: Vec<&str> = match &schema["type"] {
        Value::String(t) => vec![t],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    if !types.is_empty() && !types.iter().any(|t| is(t)) {
        return Err(issue(tr, path, expected(tr, &types)));
    }
    if schema["enum"].as_array().is_some_and(|allowed| !allowed.contains(new)) {
        return Err(issue(tr, path, say(tr, "not one of the allowed values", "izin verilen değerlerden biri değil")));
    }
    let at = |k: &str| if path.is_empty() { k.to_string() } else { format!("{path}.{k}") };
    match new {
        Value::Object(m) => {
            let props = schema["properties"].as_object();
            for (k, v) in m {
                let inner = match props.and_then(|p| p.get(k)) {
                    Some(s) => s,
                    None if props.is_some() && old.get(k) != Some(v) && !path.starts_with("mcp.servers.") => {
                        let shown: String = k.chars().take(80).collect();
                        return Err(issue(tr, &at(&shown), say(tr, "unknown setting", "bilinmeyen ayar")));
                    }
                    None => &schema["additionalProperties"],
                };
                check_form(tr, &at(k), inner, old.get(k).unwrap_or(&Value::Null), v)?;
            }
        }
        Value::Array(a) => {
            for v in a {
                check_form(tr, path, &schema["items"], &Value::Null, v)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The form of the whole document: the published schema plus the parts it does not describe.
fn document_schema() -> Value {
    let mut s = config_schema()["schema"].take();
    s["properties"]["ui"] = json!({ "type": "object", "properties": { "prefs": { "type": "object" } } });
    // the default model may be given as its ref alone
    s["properties"]["agents"]["properties"]["defaults"]["properties"]["model"]["type"] = json!(["object", "string"]);
    s["properties"]["$schema"] = json!({ "type": "string" });
    s
}

/// What a change of one tool server in the document does. Each part is done on its own, so a server whose program stays
/// the same is not started again for a change of its approvals.
#[derive(Debug, Default, PartialEq)]
struct ServerChange {
    /// Save this server (it starts again when it is on).
    save: Option<McpServerConfig>,
    switch: Option<bool>,
    approve: Option<Vec<String>>,
    /// It would be on, but is saved switched off: nobody reviewed what it runs.
    kept_off: bool,
    /// The document gives approvals, but they are not saved: they were given to another program, or to none.
    cleared: bool,
}

/// `new` as the document has it, `old` the saved server, `listed` the tools it has right now. A new server, or one with
/// another program, argument, address, variable or header, is saved switched off and without approvals, whatever the
/// document says: the user switches it on in the tool servers panel. (A server under a new name, or one put back after it
/// was deleted, is a new server.) A saved server is switched on only by a change that does nothing else. The approvals of
/// the document replace the saved ones, by the rule of `McpManager::set_auto_approve`: only a tool the server lists can be
/// added.
fn server_change(tr: bool, mut new: McpServerConfig, old: Option<&McpServerConfig>, listed: &[McpToolInfo]) -> Result<ServerChange, RpcError> {
    let had: &[String] = old.map(|o| o.auto_approve.as_slice()).unwrap_or_default();
    let same_program = old.is_some_and(|o| o.transport == new.transport);
    let Some(old) = old.filter(|_| same_program) else {
        let kept_off = new.enabled;
        new.enabled = false;
        let cleared = !new.auto_approve.is_empty();
        new.auto_approve.clear();
        return Ok(ServerChange { save: Some(new), kept_off, cleared, ..Default::default() });
    };
    if new.auto_approve.iter().any(|t| !had.contains(t) && !listed.iter().any(|l| &l.name == t)) {
        return Err(super::polymind_studio::unknown_tool(tr));
    }
    let sorted = |names: &[String]| {
        let mut names = names.to_vec();
        names.sort();
        names
    };
    let approve = (sorted(&new.auto_approve) != sorted(had)).then(|| new.auto_approve.clone());
    let timed = new.timeout_secs != old.timeout_secs;
    let kept_off = new.enabled && !old.enabled && (timed || approve.is_some());
    new.enabled &= !kept_off;
    if timed {
        return Ok(ServerChange { save: Some(new), approve, kept_off, ..Default::default() });
    }
    Ok(ServerChange { switch: (new.enabled != old.enabled).then_some(new.enabled), approve, kept_off, ..Default::default() })
}

/// Writes every server of `new` that comes out as the saved one the way the document has it: an entry with fewer
/// settings (no `enabled`, no `transport`), or with an approval named twice, is no change.
fn settle_unchanged(new: &mut Value, old: &Value, existing: &[McpServerStatus]) {
    let saved = old.pointer("/mcp/servers").and_then(Value::as_object);
    for (name, entry) in new.pointer_mut("/mcp/servers").and_then(Value::as_object_mut).into_iter().flatten() {
        let (Some(was), Some(st)) = (saved.and_then(|s| s.get(name)), existing.iter().find(|s| &s.config.name == name)) else { continue };
        let same = !has_unknown_secret(entry, Some(was))
            && mcp_from_entry(false, name, entry, Some(&st.config)).is_ok_and(|c| server_change(false, c, Some(&st.config), &st.tools).is_ok_and(|c| c == ServerChange::default()));
        if same {
            *entry = was.clone();
        }
    }
}

/// Tells the reader that these servers were saved switched off.
fn kept_off_notice(tr: bool, names: &[String]) -> Value {
    let list = names.iter().map(|n| brief(n)).collect::<Vec<_>>().join(", ");
    let text = say(
        tr,
        format!("Saved switched off, because nobody has reviewed what they run: {list}. Check them in the tool servers panel and switch them on there."),
        format!("Ne çalıştırdıkları gözden geçirilmediği için kapalı olarak kaydedildi: {list}. Araç sunucuları panelinde denetleyip oradan açın."),
    );
    json!({ "code": "MCP_SAVED_OFF", "servers": names, "message": text })
}

/// Tells the reader that the approvals of these servers were not saved or are gone, also those outside the server.
pub(super) fn cleared_notice(tr: bool, names: &[String]) -> Value {
    let list = names.iter().map(|n| brief(n)).collect::<Vec<_>>().join(", ");
    let text = say(
        tr,
        format!("Tool approvals were not kept, because the server is new, renamed, changed or deleted: {list}. This includes \"Always allow\" in chats and the list of tools that never ask. Approve its tools again in the tool servers panel."),
        format!("Sunucu yeni, yeniden adlandırılmış, değiştirilmiş ya da silinmiş olduğu için araç onayları korunmadı: {list}. Buna sohbetlerdeki \"Her zaman izin ver\" onayları ve hiç sorulmadan çalışan araçların listesi de dahildir. Araçlarını araç sunucuları panelinde yeniden onaylayın."),
    );
    json!({ "code": "MCP_APPROVALS_CLEARED", "servers": names, "message": text })
}

/// Tells the reader which settings of the document have no effect, server by server.
fn ignored_notice(tr: bool, ignored: &[(String, Vec<&'static str>)]) -> Value {
    let list = ignored.iter().map(|(n, keys)| format!("{} ({})", brief(n), keys.join(", "))).collect::<Vec<_>>().join("; ");
    let text = say(
        tr,
        format!("These settings were not saved, because they do not fit how the server is reached: {list}. A server with an address uses `url` and `headers`; one that runs a program uses `command`, `args` and `env`. Set `transport` to change it (`stdio` runs a program)."),
        format!("Şu ayarlar, sunucuya ulaşma biçimine uymadığı için kaydedilmedi: {list}. Adresi olan sunucu `url` ve `headers` kullanır; program çalıştıran sunucu `command`, `args` ve `env` kullanır. Değiştirmek için `transport` ayarını verin (`stdio` program çalıştırır)."),
    );
    json!({ "code": "MCP_SETTINGS_IGNORED", "servers": ignored.iter().map(|(n, _)| n).collect::<Vec<_>>(), "message": text })
}

/// Validate `new` and apply the differences to Polymind. Returns the changed paths, and notices for the reader about what
/// was not saved as written.
async fn apply(ctx: &Arc<UiCtx>, old: &Value, new: &Value) -> Result<(Vec<String>, Vec<Value>), RpcError> {
    if old == new {
        return Ok((vec![], vec![]));
    }
    let tr = crate::translate::prefers_turkish(ctx);
    if !new.is_object() {
        return Err(issue(tr, "", say(tr, "config must be an object", "yapılandırma bir nesne olmalı")));
    }
    check_form(tr, "", &document_schema(), old, new)?;
    let existing = ctx.deps.mcp.list().await;
    // (before an entry that comes out as the saved one is written like it)
    let ignored: Vec<(String, Vec<&'static str>)> = new
        .pointer("/mcp/servers")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(name, e)| (name.trim().to_string(), ignored_settings(e, old.pointer("/mcp/servers").and_then(|s| s.get(name)))))
        .filter(|(_, keys)| !keys.is_empty())
        .collect();
    let mut notices: Vec<Value> = (!ignored.is_empty()).then(|| ignored_notice(tr, &ignored)).into_iter().collect();
    let mut settled = new.clone();
    settle_unchanged(&mut settled, old, &existing);
    let new = &settled;
    let paths = changed_paths(old, new);
    if paths.is_empty() {
        return Ok((paths, notices));
    }
    if old.pointer("/agents/entries") != new.pointer("/agents/entries") {
        return Err(issue(tr, "agents.entries", say(tr, "agent profiles are managed in Polymind (Agents), not through the config document", "ajan profilleri yapılandırma belgesinden değil, Polymind'deki Ajanlar sayfasından yönetilir")));
    }
    let mut cfg: EngineConfig = ctx.deps.engine.config();
    // Only sections that changed are parsed back: the document shows some values in a lossy string form (an alias'
    // fallbacks, a plan model's fallbacks), so re-reading an untouched section would silently drop them.
    let differs = |ptr: &str| old.pointer(ptr) != new.pointer(ptr);

    // A setting taken out of the document goes back to its default: ignoring that would answer "saved" for no change.
    let defaults = EngineConfig::default();
    if differs("/agents/defaults/model") {
        let m = new.pointer("/agents/defaults/model").unwrap_or(&Value::Null);
        let primary = if m.is_string() { m.as_str() } else { m.get("primary").and_then(Value::as_str) };
        cfg.default_target = match primary {
            Some(p) => {
                // "polymind/auto" keeps the kind of Auto that is set (or the free one of a fresh install)
                let mut t = default_param(&json!(p), "model", Some(&cfg.default_target)).map_err(|_| issue(tr, "agents.defaults.model.primary", not_a_model(tr, p)))?;
                if let RouteTarget::Model { fallbacks, .. } = &mut t {
                    *fallbacks = fallback_refs(m, "fallbacks", "agents.defaults.model.fallbacks").map_err(|e| fallback_error(tr, e))?;
                }
                check_target_known(ctx, &t, "agents.defaults.model").await?;
                t
            }
            None => first_default(),
        };
    }
    if differs("/agents/defaults/planModel") {
        cfg.default_plan_target = match new.pointer("/agents/defaults/planModel") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(Value::String(s)) => Some(default_param(&json!(s), "planModel", cfg.default_plan_target.as_ref()).map_err(|_| issue(tr, "agents.defaults.planModel", not_a_model(tr, s)))?),
            Some(_) => return Err(issue(tr, "agents.defaults.planModel", expected(tr, &["string"]))),
        };
        if let Some(t) = &cfg.default_plan_target {
            check_target_known(ctx, t, "agents.defaults.planModel").await?;
        }
    }
    {
        let default_values = json!({
            "routing": defaults.routing,
            "autoApprove": defaults.auto_approve,
            "checkpointsEnabled": defaults.checkpoints_enabled,
            "globalInstructions": defaults.global_instructions,
            "maxTurns": defaults.max_turns,
        });
        let field = |k: &str| {
            let ptr = format!("/polymind/{k}");
            differs(&ptr).then(|| new.pointer(&ptr).filter(|v| !v.is_null()).unwrap_or(&default_values[k]).clone())
        };
        if let Some(v) = field("routing") {
            // the same rules as the Routing page: ids are normalised, unknown providers refused
            let prefs = read_prefs(&v, "polymind.routing", tr).map_err(|e| routing_error(tr, e))?;
            check_providers_known(ctx, &prefs, Some(&cfg.routing)).await?;
            cfg.routing = prefs;
        }
        if let Some(v) = field("autoApprove") {
            // the same rules as the Approvals page
            use super::polymind_coding::{check_allowlist, listed_tools};
            check_allowlist(v.get("mcpToolAllowlist").unwrap_or(&json!([])), &cfg.auto_approve.mcp_tool_allowlist, &listed_tools(ctx), tr)?;
            cfg.auto_approve = serde_json::from_value(v).map_err(|e| issue(tr, "polymind.autoApprove", say(tr, e.to_string(), "geçersiz bir değer var")))?;
        }
        if differs("/polymind/aliases") {
            cfg.aliases = match new.pointer("/polymind/aliases").filter(|v| !v.is_null()) {
                Some(v) => {
                    let list = aliases_from_doc(tr, v, &cfg.aliases)?;
                    check_aliases_known(ctx, &list, &cfg.aliases).await?;
                    list
                }
                // taken out: the aliases of a fresh install, as "Reset" on the Models page ("{}" removes them all)
                None => pm_router::Router::default_aliases(),
            };
        }
        if let Some(b) = field("checkpointsEnabled") {
            cfg.checkpoints_enabled = b.as_bool().ok_or_else(|| issue(tr, "polymind.checkpointsEnabled", expected(tr, &["boolean"])))?;
        }
        if let Some(s) = field("globalInstructions") {
            let s = s.as_str().ok_or_else(|| issue(tr, "polymind.globalInstructions", expected(tr, &["string"])))?;
            if s.chars().count() > GLOBAL_INSTRUCTIONS_MAX {
                return Err(issue(tr, "polymind.globalInstructions", say(tr, format!("too long ({GLOBAL_INSTRUCTIONS_MAX} characters at most)"), format!("çok uzun (en çok {GLOBAL_INSTRUCTIONS_MAX} karakter)"))));
            }
            cfg.global_instructions = s.to_string();
        }
        if let Some(n) = field("maxTurns") {
            cfg.max_turns = n.as_u64().filter(|n| (1..=1000).contains(n)).ok_or_else(|| issue(tr, "polymind.maxTurns", say(tr, "expected 1..1000", "1 ile 1000 arasında olmalı")))? as u32;
        }
    }

    // MCP servers: validate everything first, then apply.
    let demo = super::polymind_studio::demo_no_spawn();
    let empty = Map::new();
    let new_servers = new.pointer("/mcp/servers").and_then(Value::as_object).unwrap_or(&empty);
    let old_servers = old.pointer("/mcp/servers").and_then(Value::as_object).unwrap_or(&empty);
    let mut to_save: Vec<McpServerConfig> = Vec::new();
    let mut toggles: Vec<(String, bool)> = Vec::new();
    let mut approvals: Vec<(String, Vec<String>)> = Vec::new();
    let mut kept_off: Vec<String> = Vec::new();
    let mut cleared: Vec<String> = Vec::new();
    // servers that are not what they were: what the user allowed for their tools elsewhere does not count any more
    let mut others: Vec<String> = Vec::new();
    for (name, entry) in new_servers {
        if old_servers.get(name) == Some(entry) {
            continue;
        }
        let status = existing.iter().find(|s| &s.config.name == name);
        let prev = status.map(|s| &s.config);
        // (A server an older version saved with a name that is refused now can still be edited.)
        if prev.is_none() {
            check_new_server_name(tr, name, new_servers)?;
        }
        let shown = brief(name);
        if has_unknown_secret(entry, old_servers.get(name)) {
            let text = say(
                tr,
                format!("mcp.servers.{shown}: enter the hidden values (password, key, address) again"),
                format!("mcp.servers.{shown}: gizli değerleri (parola, anahtar, adres) yeniden yazın"),
            );
            return Err(RpcError::invalid(text).with_detail_code("MCP_VALUE_NEEDED"));
        }
        let cfg_new = mcp_from_entry(tr, name, entry, prev).map_err(|(field, m)| {
            let dot = if field.is_empty() { "" } else { "." };
            issue(tr, &format!("mcp.servers.{shown}{dot}{field}"), m)
        })?;
        if prev.is_none_or(|p| p.transport != cfg_new.transport) {
            others.push(name.trim().to_string());
        }
        pm_mcp::check_settings(&cfg_new, prev).map_err(|why| bad_server(tr, &why))?;
        let change = server_change(tr, cfg_new, prev, status.map(|s| s.tools.as_slice()).unwrap_or_default())?;
        if change.kept_off {
            kept_off.push(name.trim().to_string());
        }
        if change.cleared {
            cleared.push(name.trim().to_string());
        }
        if let Some(on) = change.switch {
            if on && demo {
                let text = say(tr, "demo mode: MCP servers are not started", "demo kipi: MCP sunucuları başlatılmaz");
                return Err(RpcError::invalid(text).with_detail_code("demo_no_start"));
            }
            toggles.push((name.clone(), on));
        }
        if let Some(tools) = change.approve {
            approvals.push((name.clone(), tools));
        }
        if let Some(mut c) = change.save {
            // Demo servers never start programs or connect anywhere: saved switched off (as `polymind.mcp.import`).
            c.enabled &= !demo;
            to_save.push(c);
        }
    }
    let removed: Vec<String> = old_servers.keys().filter(|k| !new_servers.contains_key(*k)).cloned().collect();

    // What can still refuse the document comes first, while nothing of it is saved. (A server may have taken a tool away
    // meanwhile.)
    let mut checked = vec![];
    for (name, tools) in approvals {
        checked.push(ctx.deps.mcp.check_auto_approve(&name, &tools).map_err(|e| match e {
            PmError::Invalid(m) if m == pm_mcp::UNKNOWN_TOOL => super::polymind_studio::unknown_tool(tr),
            other => other.into(),
        })?);
    }
    others.extend(removed.iter().cloned());
    let mut lost = super::polymind_coding::forget_tool_approvals(ctx, &others).await?;
    // (`cfg` was read before that, and the document may name these tools as well)
    cfg.auto_approve.mcp_tool_allowlist.retain(|tool| {
        let mut of = others.iter().filter(|s| pm_mcp::is_tool_of(s, tool)).peekable();
        let keep = of.peek().is_none();
        lost.extend(of.cloned());
        keep
    });
    for name in &others {
        if lost.contains(name) && !cleared.contains(name) {
            cleared.push(name.clone());
        }
    }

    // From here on only a failing store stops it.
    for approvals in checked {
        if let Some(c) = to_save.iter_mut().find(|c| c.name == approvals.server()) {
            c.auto_approve = approvals.tools().to_vec();
        }
        ctx.deps.mcp.apply_auto_approve(approvals).await?;
    }
    if old.pointer("/ui/prefs") != new.pointer("/ui/prefs") {
        // missing or null: the user took the settings out (any other type was refused above)
        let prefs = match new.pointer("/ui/prefs") {
            Some(v @ Value::Object(_)) => v.clone(),
            _ => json!({}),
        };
        ctx.deps.store.kv_set(KV_UI_PREFS, &prefs).await?;
    }
    // a change of the global approval rules made here is the user's own choice, also while a global role is on
    if differs("/polymind/autoApprove") {
        super::feat_access::roles::note_global_choice(ctx).await?;
    }
    // commit: engine config + persisted settings
    // (with the approvals of the servers as they are after the loop above, not as they were when `cfg` was read)
    cfg.extra_auto_approved = ctx.deps.mcp.auto_approved_tool_names();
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
    save_servers(ctx, tr, to_save, &others, &mut cleared).await?;
    let more = [(kept_off, kept_off_notice as fn(bool, &[String]) -> Value), (cleared, cleared_notice)];
    notices.extend(more.into_iter().filter(|(names, _)| !names.is_empty()).map(|(names, notice)| notice(tr, &names)));
    Ok((paths, notices))
}

fn bad_server(tr: bool, why: &pm_mcp::BadServer) -> RpcError {
    RpcError::invalid(super::polymind_studio::bad_server_text(why, tr)).with_detail_code(why.code())
}

/// Refuses the name of a new server that nobody can read, that is too long, that another server of the document has
/// (spaces around a name do not count: saving removes them, and one server would replace the other), or that gives its
/// tools the names of those of another server.
fn check_new_server_name(tr: bool, name: &str, servers: &Map<String, Value>) -> Result<(), RpcError> {
    let bad = |why: pm_mcp::BadServer| bad_server(tr, &why);
    pm_mcp::check_name(name).map_err(bad)?;
    let trimmed = name.trim();
    if servers.keys().any(|k| k != name && k.trim() == trimmed) {
        return Err(bad(pm_mcp::BadServer::DuplicateName(trimmed.to_string())));
    }
    pm_mcp::check_distinct(name, servers.keys().map(String::as_str)).map_err(bad)
}

/// Saves the servers, and takes the approvals of `changed` away once more before anything waits for a start. Starting goes on
/// in the background; a server that cannot be saved is an error.
async fn save_servers(ctx: &Arc<UiCtx>, tr: bool, servers: Vec<McpServerConfig>, changed: &[String], cleared: &mut Vec<String>) -> Result<(), RpcError> {
    let (mut failed, mut starting) = (vec![], vec![]);
    for c in servers {
        let name = c.name.trim().to_string();
        if let Err(e) = ctx.deps.mcp.save_now(c).await {
            tracing::warn!("saving MCP server failed: {e}");
            failed.push(brief(&name));
        }
        starting.push(name);
    }
    let late = super::polymind_studio::forget_late_approvals(ctx, changed, cleared).await;
    let starts = starting.into_iter().map(|name| {
        let ctx = ctx.clone();
        let task = tokio::spawn(async move {
            let _ = ctx.deps.mcp.settled(&name).await;
            ctx.emit_event("config.changed", json!({ "path": "", "changedPaths": ["mcp"], "hash": Value::Null, "ts": now() }));
        });
        tokio::time::timeout(SERVER_START_WAIT, task)
    });
    // still running after the wait: it is starting
    futures::future::join_all(starts).await;
    late?;
    if failed.is_empty() {
        return Ok(());
    }
    let names = failed.join(", ");
    Err(RpcError::new("UNAVAILABLE", say(tr, format!("these tool servers could not be saved: {names}"), format!("şu araç sunucuları kaydedilemedi: {names}"))).with_detail_code("server_not_saved"))
}

/// A refusal of [`read_prefs`] in the form of the other `config.*` errors.
fn routing_error(tr: bool, e: RpcError) -> RpcError {
    let at = e.details.as_ref().and_then(|d| d.pointer("/issues/0"));
    let part = |k: &str| at.and_then(|i| i.get(k)).and_then(Value::as_str);
    issue(tr, part("path").unwrap_or("polymind.routing"), part("message").unwrap_or(&e.message))
}

/// [`fallback_refs`] words its refusal in English.
fn fallback_error(tr: bool, mut e: RpcError) -> RpcError {
    if let Some(start) = e.message.strip_suffix(" is not provider/model").filter(|_| tr) {
        e.message = format!("{start} sağlayıcı/model biçiminde değil");
    }
    e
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
    let applied = apply(ctx, &old.doc, &new).await;
    // also after a refusal: the approvals of one server may be saved when those of the next one are refused
    super::polymind_studio::refresh_approved_tools(ctx);
    let (changed, notices) = applied?;
    let fresh = build_doc(ctx).await;
    if !changed.is_empty() {
        ctx.emit_event("config.changed", json!({ "path": config_path(ctx), "changedPaths": changed, "hash": fresh.hash, "ts": now() }));
    }
    let mut out = json!({ "ok": true, "path": config_path(ctx), "hash": fresh.hash });
    if changed.is_empty() {
        out["noop"] = json!(true);
        out["changedPaths"] = json!([]);
    }
    if !notices.is_empty() {
        out["notices"] = json!(notices);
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
                                "autoSubscriptions": { "type": "boolean", "default": false },
                                "autoTrial": { "type": "boolean", "default": false },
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
    fn secrets_in_a_server_address_are_masked_and_come_back() {
        let doc = json!({"mcp":{"servers":{
            "web":{"url":"https://me:pw1@x.io/mcp?v=2&api_key=k1","headers":{}},
            "cmd":{"command":"npx","args":["-y","mcp-remote","https://x.io/sse?token=k2"],"env":{}}}}});
        let red = redact(&doc);
        for secret in ["pw1", "k1", "k2"] {
            assert!(!red.to_string().contains(secret), "{red}");
        }
        let mut echoed = red.clone();
        restore_redacted(&mut echoed, &doc);
        assert_eq!(echoed, doc);
    }

    /// Every setting Polymind saves is in the schema: otherwise changing it here would be refused as unknown.
    #[test]
    fn the_schema_knows_every_setting_of_the_document() {
        let cfg = EngineConfig::default();
        let prefs = RoutingPrefs { max_price_input: Some(1.0), max_price_output: Some(1.0), ..cfg.routing };
        let doc = json!({ "polymind": { "routing": prefs, "autoApprove": cfg.auto_approve, "aliases": {"a": "b/c"}, "checkpointsEnabled": true, "globalInstructions": "", "maxTurns": 5 }, "ui": { "prefs": { "any": 1 } } });
        check_form(false, "", &document_schema(), &json!({}), &doc).unwrap();
        for (bad, path) in [(json!({"ui": 5}), "ui"), (json!({"ui": {"prefs": []}}), "ui.prefs"), (json!({"ui": {"theme": "x"}}), "ui.theme"), (json!({"polymind": "x"}), "polymind"), (json!({"mcp": {"servers": {"a": {"args": "x"}}}}), "mcp.servers.a.args"), (json!({"agents": {"defaults": {"model": 5}}}), "agents.defaults.model")] {
            let e = check_form(false, "", &document_schema(), &json!({}), &bad).unwrap_err().details.unwrap();
            assert_eq!((e["code"].as_str(), e["issues"][0]["path"].as_str()), (Some("invalid_config"), Some(path)), "{e}");
        }
    }

    /// The document `old` as it is shown, changed by `edit` and sent back; the servers after the restore.
    fn sent_back(old: &Value, edit: impl FnOnce(&mut Map<String, Value>)) -> Value {
        let mut new = redact(old);
        edit(new["mcp"]["servers"].as_object_mut().unwrap());
        restore_redacted(&mut new, old);
        new["mcp"]["servers"].clone()
    }

    #[test]
    fn a_renamed_server_keeps_its_secrets_and_one_that_cannot_is_refused() {
        let old = json!({"mcp":{"servers":{"a":{"command":"node","args":["--token","s1"],"env":{"K":"secret"}}}}});
        let rename = |m: &mut Map<String, Value>| {
            let v = m.remove("a").unwrap();
            m.insert("b".into(), v);
        };
        let s = sent_back(&old, rename);
        assert_eq!(s["b"], old["mcp"]["servers"]["a"]);
        assert!(!has_unknown_secret(&s["b"], None));
        // another program under the new name does not get them, and the empty place is reported
        let s = sent_back(&old, |m| {
            rename(m);
            m["b"]["command"] = json!("other");
        });
        assert!(!s.to_string().contains("secret") && has_unknown_secret(&s["b"], None), "{s}");
        // a copy next to the original, or a renamed variable, has no saved value either
        let s = sent_back(&old, |m| {
            let v = m["a"].clone();
            m.insert("b".into(), v);
        });
        assert!(has_unknown_secret(&s["b"], None));
        let s = sent_back(&old, |m| m["a"]["env"] = json!({ "K2": REDACTED }));
        assert!(has_unknown_secret(&s["a"], old.pointer("/mcp/servers/a")));
        // two removed servers that look the same but have other values: nobody can tell which one it was
        let two = json!({"mcp":{"servers":{"a":{"command":"node","env":{"K":"1"}},"c":{"command":"node","env":{"K":"2"}}}}});
        let s = sent_back(&two, |m| {
            let v = m.remove("a").unwrap();
            m.remove("c");
            m.insert("b".into(), v);
        });
        assert!(has_unknown_secret(&s["b"], None));
    }

    #[test]
    fn a_placeholder_never_replaces_a_stored_secret() {
        let old = json!({"mcp":{"servers":{
            "web":{"url":"https://h.invalid/?token=s1","headers":{"Authorization":"Bearer s2"}},
            "cmd":{"command":"x","args":["--token","s3"],"env":{"API_KEY":"s4"}}}}});
        for text in ["\"***\"", "Bearer * * *", "***REDACTED***", "[masked]", "<gizli>", "sk-***", "\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}", "__openclaw_redacted__", "******", "***", "Bearer ***", "[REDACTED]", "Bearer [redacted]", "<redacted>", "@keychain", REDACTED, pm_mcp::MASK, "<hidden>", "* * *", " @Keychain ", "\u{FF0A}\u{FF0A}\u{FF0A}", "\u{25CF}\u{25CF}\u{25CF}\u{25CF}", "user:***", "***:***", "[REDACTED].", "***.", "***,", "{***}", "$***", "sk-ant-api03-\u{2026}", "sk-ant-api03-..."] {
            let s = sent_back(&old, |m| {
                m["web"]["headers"]["Authorization"] = json!(text);
                m["cmd"]["env"]["API_KEY"] = json!(text);
            });
            assert_eq!(s, old["mcp"]["servers"], "{text}");
            // without a stored value it is refused
            let s = sent_back(&old, |m| m["web"]["headers"]["X-New"] = json!(text));
            assert!(has_unknown_secret(&s["web"], old.pointer("/mcp/servers/web")), "{text}");
        }
        for args in [json!(["--token", "***"]), json!(["--token=[redacted]"])] {
            let s = sent_back(&old, |m| m["cmd"]["args"] = args.clone());
            assert!(has_unknown_secret(&s["cmd"], old.pointer("/mcp/servers/cmd")), "{args}");
        }
        let s = sent_back(&old, |m| m["web"]["url"] = json!("https://h.invalid/?token=***"));
        assert!(has_unknown_secret(&s["web"], old.pointer("/mcp/servers/web")));
        // three stars that hide nothing
        let s = sent_back(&old, |m| m["cmd"]["args"] = json!(["--glob", "***"]));
        assert!(!has_unknown_secret(&s["cmd"], old.pointer("/mcp/servers/cmd")));
    }

    #[test]
    fn a_hidden_argument_never_gets_the_password_of_another_one() {
        let (a, b) = ("https://a:SECA@h.invalid/", "https://b:SECB@h.invalid/");
        let old = json!({"mcp":{"servers":{"s":{"command":"x","args":["-y", a, b]}}}});
        let args = |edit: fn(&mut Vec<Value>)| {
            let s = sent_back(&old, |m| edit(m["s"]["args"].as_array_mut().unwrap()));
            (s["s"]["args"].clone(), has_unknown_secret(&s["s"], old.pointer("/mcp/servers/s")))
        };
        assert_eq!(args(|_| {}), (json!(["-y", a, b]), false));
        assert_eq!(args(|v| drop(v.remove(0))), (json!([a, b]), false), "both are there, one place further");
        assert!(args(|v| drop(v.remove(1))).1, "one of two that look the same: refused");
        assert!(args(|v| v[1] = json!("https://\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}@h.invalid/")).1, "a mask with a dot missing is no value");
        // the option in front tells hidden values apart
        let old = json!({"mcp":{"servers":{"s":{"command":"x","args":["--api-key","A","--token","B"]}}}});
        let s = sent_back(&old, |m| drop(m["s"]["args"].as_array_mut().unwrap().drain(..2)));
        assert_eq!(s["s"]["args"], json!(["--token", "B"]));
    }

    #[test]
    fn secrets_in_plain_arguments_are_hidden_and_come_back() {
        let args = json!(["-y", "pkg", "--api-key", "hush1", "--token=hush2", "-e", "MY_PASSWORD=hush3", "--header", "Authorization: Bearer hush4", "--header=X-Token: hush5", "--port", "80", "--api-key", "--verbose", "path=/tmp", "https://x.io/mcp"]);
        let doc = json!({"mcp":{"servers":{"s":{"command":"npx","args":args}}}});
        let red = redact(&doc);
        assert!(!red.to_string().contains("hush"), "{red}");
        for plain in ["--api-key", "80", "--verbose", "path=/tmp", "https://x.io/mcp"] {
            assert!(red["mcp"]["servers"]["s"]["args"].as_array().unwrap().contains(&json!(plain)), "{plain}: {red}");
        }
        assert_eq!(sent_back(&doc, |_| {}), doc["mcp"]["servers"]);
    }

    #[test]
    fn server_settings_that_cannot_work_are_refused() {
        let old = McpServerConfig { name: "s".into(), transport: McpTransport::Sse { url: "file:///old".into(), headers: Default::default() }, enabled: false, auto_approve: vec!["t".into()], timeout_secs: Some(9), catalog_id: None };
        for (e, field) in [
            (json!({"url":"file:///etc/passwd"}), "url"),
            (json!({"url":"junk"}), "url"),
            (json!({"url":"https:junk"}), "url"),
            (json!({"url":"https://"}), "url"),
            (json!({"url":"https://ex.inva\u{202E}lid/"}), "url"),
            (json!({"command":"x","timeoutSecs":-5}), "timeoutSecs"),
            (json!({"command":"x","timeoutSecs":0}), "timeoutSecs"),
            (json!({"command":"x","timeoutSecs":86_401}), "timeoutSecs"),
            (json!({"command":"x","env":{" ":"1"}}), "env"),
            (json!({"url":"https://x.io","headers":{"X\u{200B}":"1"}}), "headers"),
            (json!({"transport":"stdio"}), "command"),
        ] {
            assert_eq!(mcp_from_entry(false, "s", &e, Some(&old)).unwrap_err().0, field, "{e}");
        }
        // what an older version saved stays valid; a setting taken out is gone
        let c = mcp_from_entry(false, "s", &json!({"transport":"sse","url":"file:///old"}), Some(&old)).unwrap();
        assert_eq!((c.timeout_secs, c.auto_approve.len()), (None, 0));
        assert!(mcp_from_entry(false, "s", &json!({"url":"http://localhost:1/mcp"}), None).is_ok());
    }

    /// Nobody reviews a server written into the document: a new or changed one is never switched on by that change, and
    /// approvals are given only for tools the server lists.
    #[test]
    fn a_new_or_changed_server_is_saved_switched_off() {
        let from = |e: Value| mcp_from_entry(false, "s", &e, None).unwrap();
        let tool = |n: &str| McpToolInfo { name: n.into(), description: String::new(), input_schema: json!({}) };
        let listed = [tool("read"), tool("write")];
        let stdio = |extra: Value| {
            let mut e = json!({ "command": "definitely-not-installed", "args": ["a"], "env": { "K": "v" }, "autoApprove": ["read"] });
            e.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            from(e)
        };
        let old = stdio(json!({}));
        assert!(old.enabled, "a new one without `enabled` is to be on, and is kept off with a notice");
        let web = |extra: Value| {
            let mut e = json!({ "url": "https://h.invalid/", "headers": { "A": "b" } });
            e.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            from(e)
        };
        for (new, old) in [
            (stdio(json!({ "autoApprove": [] })), None),
            (web(json!({})), None),
            (stdio(json!({ "command": "other" })), Some(&old)),
            (stdio(json!({ "args": ["a", "b"] })), Some(&old)),
            (stdio(json!({ "env": { "K": "w" } })), Some(&old)),
            (web(json!({ "url": "https://h2.invalid/" })), Some(&web(json!({})))),
            (web(json!({ "headers": {} })), Some(&web(json!({})))),
            (web(json!({ "transport": "sse" })), Some(&web(json!({})))),
        ] {
            let c = server_change(false, new.clone(), old, &listed).unwrap();
            assert_eq!(c.save, Some(McpServerConfig { enabled: false, auto_approve: vec![], ..new.clone() }));
            assert_eq!(c.cleared, !new.auto_approve.is_empty());
            assert!(c.kept_off && c.switch.is_none() && c.approve.is_none(), "{new:?}");
            // (nothing to say when it was to be off)
            assert!(!server_change(false, McpServerConfig { enabled: false, ..new }, old, &listed).unwrap().kept_off);
        }
        // the same program: switched, approved and timed as asked
        let off = McpServerConfig { enabled: false, ..old.clone() };
        assert_eq!(server_change(false, old.clone(), Some(&off), &[]).unwrap(), ServerChange { switch: Some(true), ..Default::default() });
        let both = stdio(json!({ "autoApprove": ["read", "write"] }));
        assert_eq!(server_change(false, both.clone(), Some(&old), &listed).unwrap(), ServerChange { approve: Some(both.auto_approve.clone()), ..Default::default() });
        let timed = stdio(json!({ "timeoutSecs": 9 }));
        assert_eq!(server_change(false, timed.clone(), Some(&old), &[]).unwrap(), ServerChange { save: Some(timed), ..Default::default() });
        assert_eq!(server_change(false, stdio(json!({ "autoApprove": [] })), Some(&old), &[]).unwrap().approve, Some(vec![]));
        // approvals of a server that is new, renamed or runs another program are cleared, not refused
        for (new, old) in [(both.clone(), None), (McpServerConfig { transport: web(json!({})).transport, ..both.clone() }, Some(&old))] {
            let c = server_change(false, new, old, &listed).unwrap();
            assert!(c.cleared && c.approve.is_none() && c.save.is_some_and(|s| s.auto_approve.is_empty() && !s.enabled));
        }
        // a tool nobody has seen
        for (new, old, tools) in [(both.clone(), Some(&old), &listed[..1]), (both.clone(), Some(&old), &[])] {
            let (en, tr) = (server_change(false, new.clone(), old, tools).unwrap_err(), server_change(true, new, old, tools).unwrap_err());
            assert_eq!(en.details.unwrap()["code"], "MCP_UNKNOWN_TOOL");
            assert_ne!(en.message, tr.message);
        }
        let names = ["s".to_string()];
        assert_ne!(kept_off_notice(false, &names)["message"], kept_off_notice(true, &names)["message"]);
        assert_ne!(cleared_notice(false, &names)["message"], cleared_notice(true, &names)["message"]);
    }

    /// A document that does not say whether a saved server is on never switches it, and a change that does more than
    /// switching never switches it on.
    #[test]
    fn a_saved_server_keeps_its_switch() {
        let program = json!({ "command": "definitely-not-installed" });
        let with = |extra: Value| {
            let mut e = program.clone();
            e.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            e
        };
        let change = |e: Value, old: &McpServerConfig| server_change(false, mcp_from_entry(false, "s", &e, Some(old)).unwrap(), Some(old), &[]).unwrap();
        let on = mcp_from_entry(false, "s", &program, None).unwrap();
        let off = McpServerConfig { enabled: false, ..on.clone() };
        for old in [&on, &off] {
            for e in [program.clone(), with(json!({ "enabled": null })), with(json!({ "enabled": old.enabled }))] {
                assert_eq!(change(e.clone(), old), ServerChange::default(), "{e}");
            }
            let c = change(with(json!({ "timeoutSecs": 9 })), old);
            assert_eq!((c.save.unwrap().enabled, c.kept_off), (old.enabled, false));
            // another program: off, and a notice only for one that was on
            assert_eq!(change(with(json!({ "args": ["a"] })), old).kept_off, old.enabled);
        }
        assert_eq!(change(with(json!({ "enabled": true })), &off).switch, Some(true));
        let c = change(with(json!({ "enabled": true, "timeoutSecs": 9 })), &off);
        assert!(c.kept_off && c.switch.is_none() && !c.save.unwrap().enabled);
        let had = McpServerConfig { auto_approve: vec!["a".into(), "b".into()], ..off };
        let c = change(with(json!({ "enabled": true, "autoApprove": ["a"] })), &had);
        assert_eq!(c, ServerChange { approve: Some(vec!["a".into()]), kept_off: true, ..Default::default() });
    }

    /// The approvals of the document replace the saved ones: a name written twice counts once.
    #[test]
    fn approvals_are_replaced_exactly() {
        let old = McpServerConfig { auto_approve: vec!["a".into(), "b".into()], ..mcp_from_entry(false, "s", &json!({ "command": "x" }), None).unwrap() };
        let approve = |list: Value| {
            let new = mcp_from_entry(false, "s", &json!({ "command": "x", "autoApprove": list }), Some(&old)).unwrap();
            server_change(false, new, Some(&old), &[]).unwrap().approve
        };
        assert_eq!(approve(json!(["a", "a"])), Some(vec!["a".to_string()]));
        assert_eq!(approve(json!(["b", "a", "b"])), None);
        assert_eq!(approve(json!([])), Some(vec![]));
    }

    #[test]
    fn messages_are_bounded_and_readable() {
        let e = check_form(true, "", &document_schema(), &json!({}), &json!({"polymind":{"routing":{"sort":"zz"}}})).unwrap_err();
        assert_eq!(e.details.as_ref().unwrap()["issues"][0]["path"], "polymind.routing.sort");
        assert!(e.message.starts_with("geçersiz yapılandırma: ") && e.message.contains("izin verilen"), "{}", e.message);
        let mut servers = Map::new();
        servers.insert(format!("a\u{202E}{}", "x".repeat(5_000)), json!({ "args": 5 }));
        let e = check_form(false, "", &document_schema(), &json!({}), &json!({ "mcp": { "servers": servers } })).unwrap_err();
        assert!(e.message.len() < 1_000 && !e.message.contains('\u{202E}'), "{}", e.message);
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
        let out = aliases_from_doc(false, &json!({"claude":"anthropic/claude-x","@Fast":"groq/llama"}), &cur).unwrap();
        let get = |h: &str| out.iter().find(|a| a.handle == h).unwrap_or_else(|| panic!("{h} missing"));
        assert!(matches!(&get("claude").target, RouteTarget::Model { fallbacks, .. } if fallbacks.len() == 1), "unchanged alias keeps fallbacks");
        assert!(matches!(&get("fast").target, RouteTarget::Model { .. }), "'@Fast' is stored as 'fast'");
        let changed = aliases_from_doc(false, &json!({"claude":"anthropic/claude-y"}), &cur).unwrap();
        assert!(matches!(&changed[0].target, RouteTarget::Model { fallbacks, .. } if fallbacks.is_empty()));
        assert!(aliases_from_doc(false, &json!({"bad handle":"a/b"}), &[]).is_err());
        assert!(aliases_from_doc(false, &json!({"x":"a/b","@X":"a/c"}), &[]).is_err(), "duplicate after normalising");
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
        let c = mcp_from_entry(false, "srv", &e, None).unwrap();
        assert!(!c.enabled);
        assert!(matches!(&c.transport, McpTransport::Stdio { command, .. } if command == "npx"));
        assert!(mcp_from_entry(false, "bad", &json!({"transport":"stdio"}), None).is_err());
        assert!(mcp_from_entry(false, "bad", &json!({"transport":"carrier-pigeon"}), None).is_err());
    }

    #[test]
    fn schema_has_polymind_section() {
        let s = config_schema();
        assert!(s["schema"]["properties"]["polymind"]["properties"]["routing"].is_object());
        assert!(s["uiHints"]["mcp.servers.*.env.*"]["sensitive"].as_bool().unwrap());
    }
}
