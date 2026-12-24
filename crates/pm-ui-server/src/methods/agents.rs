//! agents.*, models.list, commands.list, tools.* methods.

use std::collections::HashMap;
use std::sync::Arc;

use pm_types::*;
use serde_json::{json, Value};

use crate::convert::*;
use crate::ctx::UiCtx;
use crate::wire::*;

pub(crate) async fn agents_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let cfg = ctx.deps.engine.config();
    let profiles = ctx.load_agents().await;
    let aa = cfg.auto_approve.clone();
    let default_mode = if aa.yolo {
        "full"
    } else if aa.edit_project && aa.execute_safe {
        "workspace"
    } else {
        "guarded"
    };
    let mut agents = vec![json!({
        "id": MAIN_AGENT,
        "name": ctx.cfg.assistant_name,
        "kind": "agent",
        "description": "General assistant",
        "identity": { "name": ctx.cfg.assistant_name },
        "model": { "primary": target_to_string(&cfg.default_target), "fallbacks": target_fallbacks(&cfg.default_target) },
        "thinkingLevels": [{ "id": "off", "label": "Off" }],
        "thinkingDefault": "off",
        "defaultPermissionMode": default_mode,
        "newSessionPermissionMode": default_mode,
    })];
    for a in &profiles {
        let id = sanitize_agent_id(&a.handle);
        if id == MAIN_AGENT {
            continue;
        }
        let mut identity = json!({ "name": a.name });
        if let Some(i) = &a.icon {
            identity["emoji"] = json!(i);
        }
        if let Some(c) = &a.color {
            identity["theme"] = json!(c);
        }
        agents.push(json!({
            "id": id,
            "name": a.name,
            "kind": "agent",
            "description": a.description,
            "identity": identity,
            "model": { "primary": target_to_string(&a.target), "fallbacks": target_fallbacks(&a.target) },
            "thinkingLevels": [{ "id": "off", "label": "Off" }],
            "thinkingDefault": "off",
            "defaultPermissionMode": default_mode,
            "newSessionPermissionMode": default_mode,
            "polymindBuiltin": a.builtin,
        }));
    }
    Ok(json!({ "defaultId": MAIN_AGENT, "mainKey": "main", "scope": "per-sender", "ownership": "sole", "agents": agents, "sessionPlacement": {} }))
}

pub(crate) async fn identity_get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let agent = match (p_str(p, "agentId"), p_str(p, "sessionKey")) {
        (Some(a), _) => sanitize_agent_id(a),
        (None, Some(k)) => parse_key(k).agent.unwrap_or_else(|| MAIN_AGENT.into()),
        _ => MAIN_AGENT.into(),
    };
    if agent == MAIN_AGENT {
        return Ok(json!({ "agentId": MAIN_AGENT, "name": ctx.cfg.assistant_name, "nameSource": "config", "avatarStatus": "none" }));
    }
    let profiles = ctx.load_agents().await;
    match ctx.find_profile(&profiles, &agent) {
        Some(a) => {
            let mut v = json!({ "agentId": agent, "name": a.name, "nameSource": "agent", "avatarStatus": "none" });
            if let Some(i) = &a.icon {
                v["emoji"] = json!(i);
            }
            Ok(v)
        }
        None => Ok(json!({ "agentId": agent, "name": agent, "nameSource": "default", "avatarStatus": "none" })),
    }
}

fn modality_names(m: &[Modality]) -> Vec<&'static str> {
    m.iter()
        .filter_map(|x| match x {
            Modality::Text => Some("text"),
            Modality::Image => Some("image"),
            Modality::Audio => Some("audio"),
            Modality::Video => Some("video"),
            Modality::File => Some("document"),
            Modality::Embedding => None,
        })
        .collect()
}

/// `ModelChoice[]` + `providerPresentations` for `models.list` / `chat.metadata`.
pub(crate) async fn model_choices(ctx: &Arc<UiCtx>) -> (Vec<Value>, Value) {
    // (the state and the sign-in problem of one moment: a check may end while this list is made)
    let providers = ctx.deps.router.providers_with_problems();
    let by_id: HashMap<&str, &(ProviderStatus, Option<&'static str>)> = providers.iter().map(|p| (p.0.config.id.as_str(), p)).collect();
    let models = ctx.deps.router.list_models().await;
    let mut out = vec![json!({
        "id": AUTO_MODEL,
        "name": "Auto (free first)",
        "provider": AUTO_PROVIDER,
        "providerName": "Polymind",
        "available": true,
        "local": false,
        "reasoning": false,
        "supportsTools": true,
        "recommended": true,
        "tags": ["auto", "free"],
        "input": ["text", "image"],
    })];
    if let Ok(presets) = ctx.deps.router.list_presets().await {
        for pr in presets {
            out.push(json!({
                "id": pr.slug,
                "name": pr.name,
                "provider": "preset",
                "providerName": "Presets",
                "available": true,
                "local": false,
                "supportsTools": true,
                "tags": ["preset"],
                "input": ["text"],
            }));
        }
    }
    let mut presentations = json!({
        AUTO_PROVIDER: { "providerName": "Polymind" },
        "preset": { "providerName": "Presets" },
    });
    // models that answered 404 / 410 (retired, unknown id), until when they are not offered
    let gone: HashMap<String, i64> = ctx.deps.router.unavailable_models().into_iter().collect();
    for m in &models {
        let known = by_id.get(m.provider.as_str());
        let st = known.map(|(s, _)| s);
        if st.is_some_and(|s| !s.enabled) {
            continue;
        }
        let local = m.pricing == Pricing::Local || st.is_some_and(|s| s.config.tier == ProviderTier::Local);
        let (available, reason) = match st.map(|s| s.health) {
            Some(ProviderHealth::NoKey) => (false, Some("missing-auth")),
            Some(ProviderHealth::AuthError) => (false, Some("auth-failed")),
            Some(ProviderHealth::NotInstalled) => (false, Some("unsupported-runtime")),
            Some(ProviderHealth::Down) if local => (false, Some("unsupported-runtime")),
            _ => (true, None),
        };
        // A sign-in CLI whose login expired or whose account may not use it: shown with the reason, not pickable.
        // (the router only keeps a problem for an installed CLI; it is more precise than a generic sign-in failure)
        let cli_problem = if reason == Some("unsupported-runtime") { None } else { known.and_then(|(_, p)| *p) };
        let (available, reason) = match cli_problem {
            Some("sign_in_again") => (false, Some("auth-failed")),
            Some(_) => (false, Some("not-eligible")),
            None => (available, reason),
        };
        let gone_until = if available { gone.get(&m.model_ref().to_string()).copied() } else { None };
        let (available, reason) = if gone_until.is_some() { (false, Some("model-gone")) } else { (available, reason) };
        let mut tags: Vec<String> = m.tags.clone();
        let mut add = |t: &str| {
            if !tags.iter().any(|x| x == t) {
                tags.push(t.to_string());
            }
        };
        if m.free {
            add("free");
        }
        if local {
            add("local");
        }
        if m.pricing == Pricing::Subscription {
            add("subscription");
        }
        let provider_name = st.map(|s| s.config.display_name.clone()).unwrap_or_else(|| m.provider.clone());
        let mut v = json!({
            "id": m.id,
            "name": m.display_name,
            "provider": m.provider,
            "providerName": provider_name,
            "available": available,
            "local": local,
            "reasoning": m.capabilities.reasoning,
            "supportsTools": m.capabilities.tools,
            "tags": tags,
            "input": modality_names(&m.input_modalities),
        });
        if let Some(r) = reason {
            v["unavailableReason"] = json!(r);
        }
        if let Some(p) = cli_problem {
            v["cliProblem"] = json!(p);
        }
        if let Some(t) = gone_until {
            v["unavailableUntil"] = json!(t);
        }
        if let Some(c) = m.context_window {
            v["contextWindow"] = json!(c);
        }
        if let Some(d) = &m.description {
            v["description"] = json!(d);
        }
        out.push(v);
        presentations[&m.provider] = json!({ "providerName": provider_name });
    }
    (out, presentations)
}

pub(crate) async fn models_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let (models, presentations) = model_choices(ctx).await;
    Ok(json!({ "models": models, "providerPresentations": presentations, "refreshFailed": false, "pendingProviders": [] }))
}

pub(crate) async fn commands_value(ctx: &Arc<UiCtx>) -> Vec<Value> {
    let cmds = ctx.deps.engine.slash_commands(None).await;
    cmds.into_iter()
        .map(|c| {
            let source = match c.source.as_str() {
                "skill" => "skill",
                "plugin" | "mcp" => "plugin",
                _ => "native",
            };
            json!({
                "name": c.name.trim_start_matches('/'),
                "description": c.description,
                "source": source,
                "scope": "text",
                "acceptsArgs": true,
                "category": "session",
            })
        })
        .collect()
}

pub(crate) async fn commands_list(ctx: &Arc<UiCtx>) -> RpcResult {
    Ok(json!({ "commands": commands_value(ctx).await }))
}

fn tool_registry(ctx: &UiCtx) -> Arc<dyn ToolRegistry> {
    match &ctx.deps.tools {
        Some(t) => t.clone(),
        None => ctx.deps.mcp.clone() as Arc<dyn ToolRegistry>,
    }
}

/// `mcp__<server>__<tool>` -> (server, tool).
fn split_mcp(name: &str) -> Option<(String, String)> {
    let rest = name.strip_prefix("mcp__")?;
    let (s, t) = rest.split_once("__")?;
    Some((s.to_string(), t.to_string()))
}

fn tool_entry(spec: &ToolSpec, source: &str) -> Value {
    let mut v = json!({
        "id": spec.name,
        "label": spec.name,
        "description": spec.description,
        "rawDescription": spec.description,
        "source": source,
        "defaultProfiles": ["full"],
    });
    if let Some((s, t)) = split_mcp(&spec.name) {
        v["mcpServer"] = json!(s);
        v["mcpToolName"] = json!(t);
    }
    v
}

/// Tool group labels and MCP notices are shown as sent: in the language of the connected screen.
fn tools_text(tr: bool, en: &'static str) -> &'static str {
    if !tr {
        return en;
    }
    match en {
        "Built-in tools" => "Yerleşik araçlar",
        "MCP servers" => "MCP sunucuları",
        "MCP servers are still starting." => "MCP sunucuları hâlâ başlatılıyor.",
        "failed to start" => "başlatılamadı",
        "Full" => "Tam",
        _ => en,
    }
}

pub(crate) async fn tools_effective(ctx: &Arc<UiCtx>) -> RpcResult {
    let tr = crate::translate::prefers_turkish(ctx);
    let specs = tool_registry(ctx).specs();
    let statuses = ctx.deps.mcp.list().await;
    let mut core = Vec::new();
    let mut by_server: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
    for s in &specs {
        match split_mcp(&s.name) {
            Some((server, _)) => by_server.entry(server).or_default().push(tool_entry(s, "mcp")),
            None => core.push(tool_entry(s, "core")),
        }
    }
    let mut groups = vec![json!({ "id": "core", "label": tools_text(tr, "Built-in tools"), "source": "core", "tools": core })];
    if !by_server.is_empty() {
        let tools: Vec<Value> = by_server.into_values().flatten().collect();
        groups.push(json!({ "id": "mcp", "label": tools_text(tr, "MCP servers"), "source": "mcp", "tools": tools }));
    }
    let mut notices = Vec::new();
    let mut pending = Vec::new();
    for st in &statuses {
        match st.state {
            McpServerState::Error => notices.push(json!({
                "id": format!("mcp-server-diagnostic:{}", st.config.name),
                "severity": "warning",
                "message": format!(
                    "{} \"{}\": {}",
                    if tr { "MCP sunucusu" } else { "MCP server" },
                    st.config.name,
                    st.error.clone().unwrap_or_else(|| tools_text(tr, "failed to start").into())
                ),
            })),
            McpServerState::Starting => pending.push(st.config.name.clone()),
            _ => {}
        }
    }
    if !pending.is_empty() {
        notices.push(json!({ "id": "mcp-not-yet-connected", "severity": "info", "message": tools_text(tr, "MCP servers are still starting."), "servers": pending }));
    }
    Ok(json!({ "agentId": MAIN_AGENT, "profile": "full", "groups": groups, "notices": notices }))
}

pub(crate) async fn tools_catalog(ctx: &Arc<UiCtx>) -> RpcResult {
    let tr = crate::translate::prefers_turkish(ctx);
    let specs = tool_registry(ctx).specs();
    let core: Vec<Value> = specs.iter().filter(|s| split_mcp(&s.name).is_none()).map(|s| tool_entry(s, "core")).collect();
    let mcp: Vec<Value> = specs.iter().filter(|s| split_mcp(&s.name).is_some()).map(|s| tool_entry(s, "plugin")).collect();
    let mut groups = vec![json!({ "id": "core", "label": tools_text(tr, "Built-in tools"), "source": "core", "tools": core })];
    if !mcp.is_empty() {
        groups.push(json!({ "id": "mcp", "label": tools_text(tr, "MCP servers"), "source": "plugin", "pluginId": "mcp", "tools": mcp }));
    }
    Ok(json!({ "agentId": MAIN_AGENT, "profiles": [{ "id": "full", "label": tools_text(tr, "Full") }], "groups": groups }))
}
