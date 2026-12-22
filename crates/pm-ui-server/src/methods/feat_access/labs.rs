//! `polymind.labs.*`: experimental switches. Every entry changes how the engine behaves right now (nothing here is a
//! decorative flag). Values are saved in the store (`labs/flags`) and applied again the first time a window connects
//! after a start.

use std::sync::Arc;

use pm_compact::{CompactConfig, CompactSettings, Compactor, TerseLevel, ToolCompaction};
use serde_json::{json, Value};

use super::{kv_object, kv_put};
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::wire::*;

const KV_FLAGS: &str = "labs/flags";
/// The four flags that together make the token saver's configuration.
const SAVER_IDS: &[&str] = &["tokenSaver", "toolCompaction", "terse", "historyCompaction"];

struct Def {
    id: &'static str,
    /// "bool" | "select"
    kind: &'static str,
    options: &'static [&'static str],
    default: &'static str,
    /// Shown as a group heading.
    group: &'static str,
}

/// The default of a bool is "true" / "false" as text so one table serves both kinds.
const DEFS: &[Def] = &[
    Def { id: "checkpoints", kind: "bool", options: &[], default: "true", group: "safety" },
    Def { id: "maxTurns", kind: "select", options: &["20", "60", "120", "250"], default: "60", group: "safety" },
    Def { id: "tokenSaver", kind: "bool", options: &[], default: "true", group: "tokens" },
    Def { id: "toolCompaction", kind: "select", options: &["off", "lite", "full"], default: "full", group: "tokens" },
    Def { id: "terse", kind: "select", options: &["off", "lite", "full", "ultra"], default: "lite", group: "tokens" },
    Def { id: "historyCompaction", kind: "bool", options: &[], default: "true", group: "tokens" },
];

fn def(id: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.id == id)
}

fn parse_value(d: &Def, v: &Value) -> Option<Value> {
    match d.kind {
        "bool" => v.as_bool().map(Value::Bool),
        _ => {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            d.options.contains(&s.as_str()).then(|| if d.id == "maxTurns" { json!(s.parse::<u64>().unwrap_or(60)) } else { json!(s) })
        }
    }
}

fn default_value(d: &Def) -> Value {
    match d.kind {
        "bool" => json!(d.default == "true"),
        _ if d.id == "maxTurns" => json!(d.default.parse::<u64>().unwrap_or(60)),
        _ => json!(d.default),
    }
}

/// Serialises the read-change-write of the saved switches: two quick toggles must not drop each other's change.
/// (Not `config_lock`: applying `checkpoints` / `maxTurns` takes that one.)
fn flags_lock() -> &'static tokio::sync::Mutex<()> {
    static L: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn saved(ctx: &UiCtx) -> serde_json::Map<String, Value> {
    kv_object(ctx, KV_FLAGS).await
}

fn terse_of(s: &str) -> TerseLevel {
    match s {
        "off" => TerseLevel::Off,
        "full" => TerseLevel::Full,
        "ultra" => TerseLevel::Ultra,
        _ => TerseLevel::Lite,
    }
}

fn tool_of(s: &str) -> ToolCompaction {
    match s {
        "off" => ToolCompaction::Off,
        "lite" => ToolCompaction::Lite,
        _ => ToolCompaction::Full,
    }
}

/// Push the three token-saver values to the engine. Only done once the user changed one of them: until then the
/// app keeps its own per-provider-tier defaults.
fn push_token_saver(ctx: &UiCtx, flags: &serde_json::Map<String, Value>) {
    let get = |id: &str| flags.get(id).cloned().unwrap_or_else(|| default_value(def(id).expect("known flag")));
    if !SAVER_IDS.iter().any(|id| flags.contains_key(*id)) {
        // Nothing switched (or all reset): back to what the app starts with, the per-provider-tier defaults.
        let mut c = CompactConfig::free_tier();
        c.persist_dir = Some(super::data_subdir(ctx, "compact").to_string_lossy().into_owned());
        ctx.deps.engine.set_compaction(Some((Compactor::from_config(&c), CompactSettings::default())));
        return;
    }
    if !get("tokenSaver").as_bool().unwrap_or(true) {
        ctx.deps.engine.set_compaction(None);
        return;
    }
    let mut c = CompactConfig::free_tier();
    c.terse = terse_of(get("terse").as_str().unwrap_or("lite"));
    c.tool_compaction = tool_of(get("toolCompaction").as_str().unwrap_or("full"));
    c.history_compaction = get("historyCompaction").as_bool().unwrap_or(true);
    c.persist_dir = Some(super::data_subdir(ctx, "compact").to_string_lossy().into_owned());
    let settings = CompactSettings { enabled: true, free: c.clone(), paid: c.clone(), local: c.clone(), subscription: c.clone(), per_provider: Default::default() };
    ctx.deps.engine.set_compaction(Some((Compactor::from_config(&c), settings)));
}

/// Apply one flag to the running engine.
async fn apply(ctx: &UiCtx, id: &str, flags: &serde_json::Map<String, Value>) -> Result<(), RpcError> {
    match id {
        "checkpoints" | "maxTurns" => {
            let _g = ctx.config_lock.lock().await;
            let mut cfg = ctx.deps.engine.config();
            let v = flags.get(id).cloned().unwrap_or_else(|| default_value(def(id).expect("known flag")));
            if id == "checkpoints" {
                cfg.checkpoints_enabled = v.as_bool().unwrap_or(true);
            } else {
                cfg.max_turns = v.as_u64().unwrap_or(60).clamp(1, 1000) as u32;
            }
            ctx.deps.engine.update_config(cfg.clone());
            if id == "checkpoints" {
                // The settings page reads the same row.
                let mut settings = kv_object(ctx, KV_SETTINGS).await;
                settings.insert("checkpointsEnabled".into(), json!(cfg.checkpoints_enabled));
                kv_put(ctx, KV_SETTINGS, settings).await?;
            }
        }
        "tokenSaver" | "toolCompaction" | "terse" | "historyCompaction" => push_token_saver(ctx, flags),
        _ => {}
    }
    Ok(())
}

/// Called once per server start: re-apply what the user switched.
pub(super) async fn apply_saved(ctx: &Arc<UiCtx>) {
    let flags = saved(ctx).await;
    if flags.is_empty() {
        return;
    }
    let mut did_saver = false;
    for id in flags.keys() {
        let saver = matches!(id.as_str(), "tokenSaver" | "toolCompaction" | "terse" | "historyCompaction");
        if def(id).is_none() || (saver && did_saver) {
            continue;
        }
        did_saver |= saver;
        let _ = apply(ctx, id, &flags).await;
    }
}

pub(super) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let flags = saved(ctx).await;
    let cfg = ctx.deps.engine.config();
    let saver_live = ctx.deps.engine.compaction_report().is_some();
    let items: Vec<Value> = DEFS
        .iter()
        .map(|d| {
            // `live` = what the engine does right now when that can be read back, otherwise the saved / default value.
            let stored = flags.get(d.id).and_then(|v| parse_value(d, v));
            let live: Value = match d.id {
                "checkpoints" => json!(cfg.checkpoints_enabled),
                "maxTurns" => json!(cfg.max_turns),
                "tokenSaver" => json!(saver_live),
                _ => stored.clone().unwrap_or_else(|| default_value(d)),
            };
            json!({
                "id": d.id,
                "kind": d.kind,
                "group": d.group,
                "options": d.options,
                "default": default_value(d),
                "value": live,
                "changed": stored.is_some_and(|s| s != default_value(d)),
            })
        })
        .collect();
    Ok(json!({ "flags": items }))
}

pub(super) async fn set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let d = def(id).ok_or_else(|| RpcError::invalid(format!("unknown lab: {id}")))?;
    let v = parse_value(d, p.get("value").unwrap_or(&Value::Null)).ok_or_else(|| RpcError::invalid("invalid value for this lab"))?;
    let _g = flags_lock().lock().await;
    let mut flags = saved(ctx).await;
    flags.insert(id.to_string(), v);
    kv_put(ctx, KV_FLAGS, flags.clone()).await?;
    apply(ctx, id, &flags).await?;
    drop(_g);
    super::changed(ctx, "labs");
    list(ctx).await
}

/// One lab back to its default, or all of them (no `id`).
pub(super) async fn reset(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let _g = flags_lock().lock().await;
    let mut flags = saved(ctx).await;
    let ids: Vec<String> = match p_str(p, "id") {
        Some(i) => {
            def(i).ok_or_else(|| RpcError::invalid(format!("unknown lab: {i}")))?;
            vec![i.to_string()]
        }
        None => DEFS.iter().map(|d| d.id.to_string()).collect(),
    };
    for i in &ids {
        flags.remove(i);
    }
    kv_put(ctx, KV_FLAGS, flags.clone()).await?;
    let mut did_saver = false;
    for i in &ids {
        let saver = matches!(i.as_str(), "tokenSaver" | "toolCompaction" | "terse" | "historyCompaction");
        if saver && did_saver {
            continue;
        }
        did_saver |= saver;
        apply(ctx, i, &flags).await?;
    }
    drop(_g);
    super::changed(ctx, "labs");
    list(ctx).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_validated_against_the_table() {
        let d = def("terse").unwrap();
        assert_eq!(parse_value(d, &json!("ultra")), Some(json!("ultra")));
        assert_eq!(parse_value(d, &json!("loud")), None);
        assert_eq!(parse_value(d, &json!(true)), None);
        let t = def("maxTurns").unwrap();
        assert_eq!(parse_value(t, &json!(120)), Some(json!(120)));
        assert_eq!(parse_value(t, &json!("120")), Some(json!(120)));
        assert_eq!(parse_value(t, &json!(5)), None);
        let b = def("checkpoints").unwrap();
        assert_eq!(parse_value(b, &json!(false)), Some(json!(false)));
        assert_eq!(parse_value(b, &json!("no")), None);
    }

    #[test]
    fn every_default_is_a_legal_value() {
        for d in DEFS {
            assert!(parse_value(d, &default_value(d)).is_some(), "{}", d.id);
        }
    }
}
