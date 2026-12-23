//! `polymind.providers.*`, `polymind.keys.*`, `polymind.cli.*`, `polymind.models.*`,
//! `polymind.aliases.*`, `polymind.routing.*`: accounts, keys (BYOK pools), model catalog,
//! aliases and routing presets. No billing: providers only link to their own signup / key pages.
//!
//! Secrets: an API key travels once (`polymind.keys.add` / `polymind.providers.saveCustom`) into the router's
//! secret store (OS keychain); responses only ever carry the masked form. Subscription CLIs are detected,
//! never logged in for the user and their credentials are never read.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pm_types::*;
use serde_json::{json, Map, Value};

use super::auth::{check_order, key_error, valid_label, ENV_LABEL};
use crate::convert::{parse_target, target_to_string};
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "polymind.providers.list",
    "polymind.providers.setEnabled",
    "polymind.providers.test",
    "polymind.providers.saveCustom",
    "polymind.providers.deleteCustom",
    "polymind.keys.add",
    "polymind.keys.remove",
    "polymind.keys.setPriority",
    "polymind.cli.detect",
    "polymind.models.list",
    "polymind.models.refresh",
    "polymind.models.defaults.get",
    "polymind.models.defaults.set",
    "polymind.aliases.list",
    "polymind.aliases.set",
    "polymind.aliases.reset",
    "polymind.routing.get",
    "polymind.routing.set",
    "polymind.routing.presets.list",
    "polymind.routing.presets.save",
    "polymind.routing.presets.delete",
];

const EV_CHANGED: &str = "polymind.accounts.changed";

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "polymind.providers.list" => providers_list(ctx).await,
        "polymind.providers.setEnabled" => set_enabled(ctx, p).await,
        "polymind.providers.test" => test_provider(ctx, p).await,
        "polymind.providers.saveCustom" => save_custom(ctx, p).await,
        "polymind.providers.deleteCustom" => delete_custom(ctx, p).await,
        "polymind.keys.add" => keys_add(ctx, p).await,
        "polymind.keys.remove" => keys_remove(ctx, p).await,
        "polymind.keys.setPriority" => keys_set_priority(ctx, p).await,
        "polymind.cli.detect" => cli_detect(ctx).await,
        "polymind.models.list" => models_list(ctx).await,
        "polymind.models.refresh" => models_refresh(ctx).await,
        "polymind.models.defaults.get" => Ok(defaults_value(ctx)),
        "polymind.models.defaults.set" => defaults_set(ctx, p).await,
        "polymind.aliases.list" => aliases_list(ctx).await,
        "polymind.aliases.set" => aliases_set(ctx, p).await,
        "polymind.aliases.reset" => aliases_reset(ctx).await,
        "polymind.routing.get" => routing_get(ctx).await,
        "polymind.routing.set" => routing_set(ctx, p).await,
        "polymind.routing.presets.list" => presets_list(ctx).await,
        "polymind.routing.presets.save" => presets_save(ctx, p).await,
        "polymind.routing.presets.delete" => presets_delete(ctx, p).await,
        _ => return None,
    })
}

// ------------------------------------------------------------------ helpers

fn changed(ctx: &Arc<UiCtx>, scope: &str) {
    ctx.emit_event(EV_CHANGED, json!({ "scope": scope, "ts": now() }));
}

fn req_str<'a>(p: &'a Value, k: &str) -> Result<&'a str, RpcError> {
    p_str(p, k).ok_or_else(|| RpcError::invalid(format!("{k} required")))
}

fn enum_str<T: serde::Serialize>(v: T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

async fn status_of(ctx: &Arc<UiCtx>, id: &str) -> Result<ProviderStatus, RpcError> {
    ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == id).ok_or_else(|| RpcError::invalid(format!("not found: provider '{id}'")))
}

/// How to sign in to each subscription CLI. The user runs these in their own terminal;
/// Polymind never sees the credentials. `steps` are typed one after the other.
fn cli_login(command: &str) -> (&'static [&'static str], bool) {
    match command {
        "claude" => (&["claude auth login"], false),
        "codex" => (&["codex login"], false),
        "gemini" => (&["gemini"], true),
        "agy" => (&["agy"], true),
        "grok" => (&["grok"], true),
        "qwen" => (&["qwen", "/auth"], true),
        "copilot" => (&["copilot", "/login"], true),
        _ => (&[], true),
    }
}

fn key_value(k: &KeyInfo) -> Value {
    json!({
        "label": k.label,
        "masked": k.masked,
        "priority": k.priority,
        "enabled": k.enabled,
        "cooldownUntil": k.cooldown_until,
        "lastError": k.last_error,
        "fromEnv": k.label == "env",
    })
}

/// Catalog fields `ProviderConfig` does not carry (allowance, experimental), read once from the catalog the router
/// is built from (every host passes `Router::builtin_catalog()`).
fn builtin_extras() -> &'static std::collections::BTreeMap<String, CatalogExtras> {
    static EXTRAS: std::sync::OnceLock<std::collections::BTreeMap<String, CatalogExtras>> = std::sync::OnceLock::new();
    EXTRAS.get_or_init(|| pm_types::catalog_extras(pm_router::Router::builtin_catalog()))
}

/// The allowance and experimental flag of a provider, the same way the router labels its models: catalog extras
/// apply to builtin providers only, the allowance falls back to what the tier implies.
fn provider_terms(extras: &std::collections::BTreeMap<String, CatalogExtras>, cfg: &ProviderConfig) -> (Allowance, bool) {
    let x = if cfg.builtin { extras.get(&cfg.id) } else { None };
    (x.and_then(|x| x.allowance).unwrap_or_else(|| Allowance::of_tier(cfg.tier)), x.is_some_and(|x| x.experimental))
}

/// Models a live listing of this provider stopped showing: `[{ id, ref, since }]`, newest first.
fn delisted_of(delisted: &[(String, i64)], provider: &str) -> Vec<Value> {
    delisted
        .iter()
        .filter_map(|(r, t)| {
            let (p, id) = r.split_once('/')?;
            (p == provider).then(|| json!({ "id": id, "ref": r, "since": t }))
        })
        .collect()
}

/// A provider as the Accounts page reads it, with its allowance, experimental flag, media-only flag and delisted
/// models, so a provider with no listed models still gets its badge.
fn provider_out(ctx: &UiCtx, st: &ProviderStatus) -> Value {
    provider_with(st, &ctx.deps.router.delisted_models(), ctx.deps.router.provider_terms(&st.config.id))
}

/// `terms` are the router's own (`None` for a provider the router does not know: the catalog fallback, not media-only).
fn provider_with(st: &ProviderStatus, delisted: &[(String, i64)], terms: Option<pm_router::ProviderTerms>) -> Value {
    let mut v = provider_value(st);
    let (allowance, experimental, media_only) = match terms {
        Some(t) => (t.allowance, t.experimental, t.media_only),
        None => {
            let (a, e) = provider_terms(builtin_extras(), &st.config);
            (a, e, false)
        }
    };
    v["allowance"] = enum_str(allowance);
    v["experimental"] = json!(experimental);
    // holds a key for Studio's media models only: no chat models, not a chat provider in the setup wizard (S2-127)
    v["mediaOnly"] = json!(media_only);
    v["delistedModels"] = json!(delisted_of(delisted, &st.config.id));
    v
}

fn provider_value(st: &ProviderStatus) -> Value {
    let c = &st.config;
    let mut keys = st.keys.clone();
    keys.sort_by_key(|k| k.priority);
    let mut v = json!({
        "id": c.id,
        "displayName": c.display_name,
        "kind": enum_str(c.kind),
        "tier": enum_str(c.tier),
        "auth": enum_str(c.auth),
        "baseUrl": c.base_url,
        "signupUrl": c.signup_url,
        "docsUrl": c.docs_url,
        "description": c.description,
        "apiKeyEnv": c.api_key_env,
        "freeTier": c.free_tier,
        "builtin": c.builtin,
        "enabled": st.enabled,
        "health": enum_str(st.health),
        "keys": keys.iter().map(key_value).collect::<Vec<_>>(),
        "modelCount": st.model_count,
        "requestsToday": st.requests_today,
        "tokensToday": st.tokens_today,
        "lastError": st.last_error,
    });
    if c.auth == AuthMethod::CliLogin {
        let cmd = c.cli_command.clone().unwrap_or_else(|| c.id.clone());
        let (steps, interactive) = cli_login(&cmd);
        v["cli"] = json!({ "command": cmd, "loginSteps": steps, "interactiveLogin": interactive });
    }
    v
}

// ------------------------------------------------------------------ providers

async fn providers_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let list = ctx.deps.router.list_providers().await;
    let delisted = ctx.deps.router.delisted_models();
    let router = &ctx.deps.router;
    Ok(json!({ "ts": now(), "providers": list.iter().map(|st| provider_with(st, &delisted, router.provider_terms(&st.config.id))).collect::<Vec<_>>() }))
}

async fn set_enabled(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "provider")?;
    let enabled = p_bool(p, "enabled").ok_or_else(|| RpcError::invalid("enabled required"))?;
    ctx.deps.router.set_provider_enabled(id, enabled).await?;
    changed(ctx, "providers");
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    Ok(provider_out(ctx, &status_of(ctx, id).await?))
}

async fn test_provider(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "provider")?;
    let t0 = Instant::now();
    let st = ctx.deps.router.test_provider(id).await?;
    let ms = t0.elapsed().as_millis() as u64;
    changed(ctx, "providers");
    Ok(json!({ "provider": provider_out(ctx, &st), "ok": st.health == ProviderHealth::Ok, "latencyMs": ms, "error": st.last_error }))
}

/// The host of an http(s) URL, lower-cased, without user info, port or IPv6 brackets.
/// `None` when the URL has no host.
fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hostport = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let host = if let Some(v6) = hostport.strip_prefix('[') {
        v6.split_once(']').map(|(h, _)| h)?
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// A server on this machine or on the local network (by the parsed host, never by a substring of the URL).
fn is_local_host(host: &str) -> bool {
    use std::net::IpAddr;
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host == "host.docker.internal" {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified(),
        Ok(IpAddr::V6(ip)) => {
            let first = ip.segments()[0];
            ip.is_loopback() || ip.is_unspecified() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
                || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_private() || v4.is_link_local())
        }
        Err(_) => false,
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

async fn save_custom(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "id")?.to_ascii_lowercase();
    if !valid_id(&id) {
        return Err(RpcError::invalid("id may only contain letters, digits, '-', '_' and '.'"));
    }
    let existing = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == id);
    if existing.as_ref().is_some_and(|s| s.config.builtin) {
        return Err(RpcError::invalid(format!("'{id}' is a built-in provider id; pick another id")));
    }
    // "Add a server" (`isNew: true`) must not silently replace a saved custom server with the same id.
    if existing.is_some() && p_bool(p, "isNew") == Some(true) {
        return Err(RpcError::invalid(format!("a provider with the id '{id}' already exists")).with_detail_code("provider_exists"));
    }
    let base = req_str(p, "baseUrl")?.trim().trim_end_matches('/').to_string();
    if !(base.starts_with("http://") || base.starts_with("https://")) || base.len() < 10 || base.len() > 2048 || base.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return Err(RpcError::invalid("baseUrl must start with http:// or https://"));
    }
    let name = p_str(p, "displayName").map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&id).chars().filter(|c| !c.is_control()).take(80).collect::<String>();
    let api_key = p.get("apiKey").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(e) = api_key.as_deref().and_then(|k| key_error(ctx, k)) {
        return Err(e);
    }
    let Some(host) = url_host(&base) else {
        return Err(RpcError::invalid("baseUrl must start with http:// or https://"));
    };
    let local_host = is_local_host(&host);
    let tier = match p_str(p, "tier") {
        Some("free") => ProviderTier::Free,
        Some("paid") => ProviderTier::Paid,
        Some("local") => ProviderTier::Local,
        _ if local_host => ProviderTier::Local,
        _ => ProviderTier::Paid,
    };
    let has_key = api_key.is_some() || existing.as_ref().is_some_and(|s| !s.keys.is_empty());
    let models: Vec<ModelInfo> = p_str_list(p, "models")
        .into_iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .map(|m| {
            let free = tier == ProviderTier::Local;
            serde_json::from_value::<ModelInfo>(json!({
                "id": m, "provider": id, "displayName": m, "free": free,
                "pricing": if free { json!({ "type": "local" }) } else { json!({ "type": "unknown" }) },
                "capabilities": { "tools": true, "vision": false, "reasoning": false, "streaming": true, "jsonMode": false },
            }))
        })
        .collect::<Result<_, _>>()?;
    let cfg = ProviderConfig {
        id: id.clone(),
        display_name: name,
        kind: ProviderKind::OpenaiCompatible,
        tier,
        base_url: Some(base),
        auth: if has_key { AuthMethod::ApiKey } else { AuthMethod::None },
        api_key_env: None,
        free_tier: None,
        extra_headers: Default::default(),
        cli_command: None,
        signup_url: None,
        docs_url: None,
        description: p_str(p, "description").map(str::to_string).or_else(|| Some("Custom OpenAI-compatible endpoint".into())),
        default_models: models,
        builtin: false,
    };
    ctx.deps.router.save_custom_provider(cfg).await?;
    if let Some(k) = api_key {
        let label = existing.as_ref().and_then(|s| s.keys.first().map(|k| k.label.clone())).unwrap_or_else(|| "key-1".into());
        ctx.deps.router.add_key(&id, &label, &k).await?;
    } else if existing.is_none() {
        ctx.deps.router.set_provider_enabled(&id, true).await?;
    }
    refresh_models_later(ctx);
    changed(ctx, "providers");
    Ok(provider_out(ctx, &status_of(ctx, &id).await?))
}

async fn delete_custom(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "id")?;
    let st = status_of(ctx, id).await?;
    if st.config.builtin {
        return Err(RpcError::invalid("built-in providers cannot be deleted (disable them instead)"));
    }
    ctx.deps.router.delete_custom_provider(id).await?;
    refresh_models_later(ctx);
    changed(ctx, "providers");
    Ok(json!({ "id": id, "deleted": true }))
}

fn refresh_models_later(ctx: &Arc<UiCtx>) {
    let c = ctx.clone();
    tokio::spawn(async move {
        let _ = <pm_router::Router as ModelRouter>::refresh(&c.deps.router).await;
        c.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
        changed(&c, "models");
    });
}

// ------------------------------------------------------------------ keys

async fn keys_add(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "provider")?;
    let key = p.get("apiKey").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| RpcError::invalid("apiKey required"))?;
    if let Some(e) = key_error(ctx, key) {
        return Err(e);
    }
    let st = status_of(ctx, id).await?;
    if st.config.auth == AuthMethod::CliLogin {
        return Err(RpcError::invalid("CLI providers use their own sign-in; Polymind never stores their credentials"));
    }
    let label = match p_str(p, "label").map(str::trim) {
        Some(l) => {
            if !valid_label(l) {
                return Err(RpcError::invalid("label may use letters, digits, space, '-', '_' and '.' (max 40)"));
            }
            // An "add" form (`isNew: true`) must not silently replace a saved key; "replace" leaves the flag out.
            if p_bool(p, "isNew") == Some(true) && st.keys.iter().any(|k| k.label == l) {
                return Err(RpcError::invalid(format!("a key named '{l}' already exists")).with_detail_code("key_exists"));
            }
            l.to_string()
        }
        None => {
            let mut n = st.keys.len() + 1;
            while st.keys.iter().any(|k| k.label == format!("key-{n}")) {
                n += 1;
            }
            format!("key-{n}")
        }
    };
    let info = ctx.deps.router.add_key(id, &label, key).await?;
    // The router lists this provider's models itself after a new key (in the background); a full refresh here
    // would list it a second time and probe every other provider too.
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "keys");
    Ok(json!({ "provider": id, "key": key_value(&info) }))
}

async fn keys_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "provider")?;
    let label = req_str(p, "label")?;
    if label == ENV_LABEL {
        return Err(RpcError::invalid("this key comes from an environment variable; remove it there"));
    }
    ctx.deps.router.remove_key(id, label).await?;
    refresh_models_later(ctx);
    changed(ctx, "keys");
    Ok(json!({ "provider": id, "label": label, "removed": true }))
}

async fn keys_set_priority(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "provider")?;
    // Either one key + priority, or the whole order (first = tried first).
    let order = p_str_list(p, "order");
    if !order.is_empty() {
        check_order(&order, &status_of(ctx, id).await?.keys)?;
        for (i, l) in order.iter().enumerate() {
            ctx.deps.router.set_key_priority(id, l, (i as i32) * 10).await?;
        }
    } else {
        let label = req_str(p, "label")?;
        let prio = p.get("priority").and_then(Value::as_i64).ok_or_else(|| RpcError::invalid("priority required"))?;
        ctx.deps.router.set_key_priority(id, label, prio.clamp(-10_000, 10_000) as i32).await?;
    }
    changed(ctx, "keys");
    Ok(provider_out(ctx, &status_of(ctx, id).await?))
}

// ------------------------------------------------------------------ subscription CLIs

async fn cli_detect(ctx: &Arc<UiCtx>) -> RpcResult {
    let list = ctx.deps.router.list_providers().await;
    // `which`-level answer from the router: used when the full check does not finish in time
    let clis: Vec<(ProviderConfig, bool)> =
        list.into_iter().filter(|s| s.config.auth == AuthMethod::CliLogin).map(|s| (s.config, s.health != ProviderHealth::NotInstalled)).collect();
    // The demo server runs no host program: every CLI reads as not installed, and nothing is checked.
    let demo = super::polymind_studio::demo_no_spawn();
    let futs = clis.into_iter().map(|(c, on_path)| async move {
        let cmd = c.cli_command.clone().unwrap_or_else(|| c.id.clone());
        let on_path = on_path && !demo;
        let info = if demo { None } else { tokio::time::timeout(Duration::from_secs(20), pm_providers::detect_cli(&cmd, &cmd)).await.ok() };
        // Routing must agree with this page: a CLI found not installed or signed out is not offered.
        match &info {
            Some(i) => ctx.deps.router.note_cli_detection(
                &c.id,
                Some(i.installed),
                if i.installed { i.logged_in } else { None },
                i.problem.as_deref(),
                i.signed_in_at,
            ),
            None => ctx.deps.router.set_cli_readiness(&c.id, None, None),
        }
        // an expired login or an ineligible account (from this check or from a real run) wins over a sign-in file
        let installed = info.as_ref().map(|i| i.installed).unwrap_or(on_path);
        let problem = if installed { ctx.deps.router.cli_problem(&c.id) } else { None };
        let logged_in = if problem.is_some() { Some(false) } else { info.as_ref().and_then(|i| i.logged_in) };
        let (steps, interactive) = cli_login(&cmd);
        json!({
            "provider": c.id,
            "displayName": c.display_name,
            "command": cmd,
            // a check that did not finish says nothing about sign-in, and only PATH about installation
            "installed": installed,
            "loggedIn": logged_in,
            // "sign_in_again" (expired login) / "not_eligible" (this account's tier is not served) / null
            "problem": problem,
            // the check did not finish in time: the UI says "couldn't check", not "not installed" / "signed out"
            "checkTimedOut": !demo && info.as_ref().is_none_or(|i| i.timed_out) && problem.is_none() && logged_in.is_none(),
            "version": info.as_ref().and_then(|i| i.version.clone()),
            "loginSteps": steps,
            "interactiveLogin": interactive,
            "installUrl": c.signup_url,
            "docsUrl": c.docs_url,
        })
    });
    let clis = futures::future::join_all(futs).await;
    Ok(json!({ "ts": now(), "clis": clis, "demo": demo }))
}

// ------------------------------------------------------------------ models

/// `unavailable_until`: the provider answered 404 / 410 for this model (retired or unknown); it is not offered until then.
fn model_value(m: &ModelInfo, st: Option<&ProviderStatus>, stats: Option<&ModelStats>, unavailable_until: Option<i64>) -> Value {
    let tier = st.map(|s| s.config.tier);
    let pricing_kind = match &m.pricing {
        Pricing::Free => "free",
        Pricing::PerMillion { .. } => "paid",
        Pricing::Subscription => "subscription",
        Pricing::Local => "local",
        Pricing::Unknown => "unknown",
    };
    // "kind" is what the badge shows: local / subscription / free / paid / custom.
    let kind = match (tier, &m.pricing) {
        (Some(ProviderTier::Local), _) | (_, Pricing::Local) => "local",
        (Some(ProviderTier::Subscription), _) | (_, Pricing::Subscription) => "subscription",
        (_, Pricing::Free) => "free",
        (_, Pricing::PerMillion { .. }) => "paid",
        _ if m.free => "free",
        // a remote endpoint the user added: we know nothing about its terms, so do not call it paid
        (_, Pricing::Unknown) if st.is_some_and(|s| !s.config.builtin) => "custom",
        _ => "paid",
    };
    let usable = unavailable_until.is_none()
        && st.is_some_and(|s| s.enabled && !matches!(s.health, ProviderHealth::NoKey | ProviderHealth::NotInstalled | ProviderHealth::AuthError));
    let mut v = json!({
        "ref": m.model_ref().to_string(),
        "id": m.id,
        "provider": m.provider,
        "providerName": st.map(|s| s.config.display_name.clone()).unwrap_or_else(|| m.provider.clone()),
        "name": m.display_name,
        "description": m.description,
        "contextWindow": m.context_window,
        "maxOutput": m.max_output,
        "tools": m.capabilities.tools,
        "vision": m.capabilities.vision || m.input_modalities.contains(&Modality::Image),
        "reasoning": m.capabilities.reasoning,
        "free": m.free,
        "kind": kind,
        "pricingKind": pricing_kind,
        "tags": m.tags,
        "providerEnabled": st.map(|s| s.enabled).unwrap_or(false),
        "usable": usable,
        "health": st.map(|s| enum_str(s.health)).unwrap_or(Value::Null),
        "unavailable": unavailable_until.is_some(),
        "unavailableUntil": unavailable_until,
    });
    if let Pricing::PerMillion { input, output } = &m.pricing {
        v["pricePerMillion"] = json!({ "input": input, "output": output });
    }
    if let Some(s) = stats {
        v["stats"] = json!({
            "requests": s.requests,
            "errors": s.errors,
            "successRate": if s.requests > 0 { Some(1.0 - (s.errors as f64 / s.requests as f64).min(1.0)) } else { None },
            "p50TtftMs": s.p50_ttft_ms,
            "p90TtftMs": s.p90_ttft_ms,
            "p50TokensPerSec": s.p50_tokens_per_sec,
            "lastUsed": s.last_used,
        });
    }
    v
}

async fn models_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let providers = ctx.deps.router.list_providers().await;
    let by_id: HashMap<&str, &ProviderStatus> = providers.iter().map(|s| (s.config.id.as_str(), s)).collect();
    let stats: HashMap<String, ModelStats> = ctx.deps.router.model_stats().await.into_iter().filter_map(|s| s.model.clone().map(|m| (m.to_string(), s))).collect();
    let gone: HashMap<String, i64> = ctx.deps.router.unavailable_models().into_iter().collect();
    let delisted: HashMap<String, i64> = ctx.deps.router.delisted_models().into_iter().collect();
    // Live/cached models of enabled providers win over catalog defaults.
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Value> = Vec::new();
    let mut all: Vec<ModelInfo> = ctx.deps.router.list_models().await;
    for s in &providers {
        all.extend(s.config.default_models.iter().cloned().map(|mut m| {
            m.provider = s.config.id.clone();
            m
        }));
    }
    for m in &all {
        let r = m.model_ref().to_string();
        if !seen.insert(r.clone()) {
            continue;
        }
        let mut v = model_value(m, by_id.get(m.provider.as_str()).copied(), stats.get(&r), gone.get(&r).copied());
        // a catalog default the provider's live listing no longer shows
        if let Some(t) = delisted.get(&r) {
            v["delistedSince"] = json!(t);
        }
        out.push(v);
    }
    out.sort_by(|a, b| {
        let key = |v: &Value| (!v["usable"].as_bool().unwrap_or(false), v["provider"].as_str().unwrap_or("").to_string(), v["name"].as_str().unwrap_or("").to_lowercase());
        key(a).cmp(&key(b))
    });
    Ok(json!({ "ts": now(), "models": out, "defaults": defaults_value(ctx) }))
}

async fn models_refresh(ctx: &Arc<UiCtx>) -> RpcResult {
    let res = <pm_router::Router as ModelRouter>::refresh(&ctx.deps.router).await;
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "models");
    let mut out = models_list(ctx).await?;
    if let Err(e) = res {
        out["refreshError"] = json!(e.to_string());
    }
    Ok(out)
}

fn target_json(t: &RouteTarget) -> Value {
    json!({ "ref": target_to_string(t), "target": t })
}

fn defaults_value(ctx: &Arc<UiCtx>) -> Value {
    let cfg = ctx.deps.engine.config();
    json!({
        "model": target_json(&cfg.default_target),
        "planModel": cfg.default_plan_target.as_ref().map(target_json),
    })
}

/// Whether Polymind knows `provider/model`: the provider exists and lists the model (live listing or catalog).
pub(crate) fn ref_is_known(r: &ModelRef, providers: &[ProviderStatus], listed: &[ModelInfo]) -> bool {
    providers.iter().filter(|s| s.config.id == r.provider).any(|s| s.config.default_models.iter().any(|m| m.id == r.model))
        || listed.iter().any(|m| m.provider == r.provider && m.id == r.model)
}

/// Refuses a route target that names a model or preset Polymind does not know (S2-94): checked when it is saved, so
/// a typo shows at once instead of as "no usable model" in the next chat. `field` names the setting in the message.
pub(crate) async fn check_target_known(ctx: &Arc<UiCtx>, t: &RouteTarget, field: &str) -> Result<(), RpcError> {
    let unknown: Vec<String> = match t {
        RouteTarget::Model { model, fallbacks } => {
            let providers = ctx.deps.router.list_providers().await;
            let listed = ctx.deps.router.list_models().await;
            // Refs Polymind itself ships or already uses stay valid even when no listing has them yet (an OpenRouter
            // model before its key is added): the built-in aliases and what the current settings name.
            let cfg = ctx.deps.engine.config();
            let mut in_use: Vec<ModelRef> = vec![];
            let mut add = |t: &RouteTarget| {
                if let RouteTarget::Model { model, fallbacks } = t {
                    in_use.push(model.clone());
                    in_use.extend(fallbacks.iter().cloned());
                }
            };
            for a in pm_router::Router::default_aliases().iter().chain(cfg.aliases.iter()) {
                add(&a.target);
            }
            add(&cfg.default_target);
            if let Some(t) = &cfg.default_plan_target {
                add(t);
            }
            std::iter::once(model)
                .chain(fallbacks.iter())
                .filter(|r| !in_use.contains(r) && !ref_is_known(r, &providers, &listed))
                .map(|r| r.to_string())
                .collect()
        }
        RouteTarget::Preset { slug } => {
            let presets = ctx.deps.router.list_presets().await.unwrap_or_default();
            if presets.iter().any(|p| &p.slug == slug) { vec![] } else { vec![format!("preset/{slug}")] }
        }
        _ => vec![],
    };
    if unknown.is_empty() {
        return Ok(());
    }
    Err(RpcError::invalid(format!("{field}: unknown model {}", unknown.join(", "))).with_details(json!({ "code": "unknown_model", "reason": "unknown_model", "refs": unknown })))
}

fn parse_target_param(v: &Value, field: &str) -> Result<RouteTarget, RpcError> {
    match v {
        Value::String(s) => parse_target(s).ok_or_else(|| RpcError::invalid(format!("{field}: '{s}' is not provider/model, auto or preset/<slug>"))),
        Value::Object(_) => serde_json::from_value::<RouteTarget>(v.clone()).map_err(|e| RpcError::invalid(format!("{field}: {e}"))),
        _ => Err(RpcError::invalid(format!("{field}: expected a string or a route target object"))),
    }
}

/// Persist the keys of the engine config that the config document also persists (same KV record).
async fn persist_engine_settings(ctx: &Arc<UiCtx>, keys: &[&str]) -> Result<(), RpcError> {
    let cfg = ctx.deps.engine.config();
    let mut settings = match ctx.deps.store.kv_get(KV_SETTINGS).await? {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    if let Ok(Value::Object(c)) = serde_json::to_value(&cfg) {
        for k in keys {
            match c.get(*k) {
                Some(v) => settings.insert((*k).to_string(), v.clone()),
                None => settings.remove(*k),
            };
        }
    }
    ctx.deps.store.kv_set(KV_SETTINGS, &Value::Object(settings)).await?;
    Ok(())
}

async fn defaults_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // Same lock as `config.*`: a config document save running at the same time must not undo this change.
    let _g = ctx.config_lock.lock().await;
    let mut cfg = ctx.deps.engine.config();
    if let Some(v) = p.get("model").filter(|v| !v.is_null()) {
        let mut t = parse_target_param(v, "model")?;
        if let (RouteTarget::Model { fallbacks, .. }, Some(fb)) = (&mut t, p.get("fallbacks").and_then(Value::as_array)) {
            *fallbacks = fb.iter().filter_map(Value::as_str).filter_map(|s| s.parse::<ModelRef>().ok()).collect();
        }
        check_target_known(ctx, &t, "model").await?;
        cfg.default_target = t;
    }
    if p_has(p, "planModel") {
        cfg.default_plan_target = match p.get("planModel") {
            Some(Value::Null) | None => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(v) => Some(parse_target_param(v, "planModel")?),
        };
        if let Some(t) = &cfg.default_plan_target {
            check_target_known(ctx, t, "planModel").await?;
        }
    }
    ctx.deps.engine.update_config(cfg);
    persist_engine_settings(ctx, &["defaultTarget", "defaultPlanTarget"]).await?;
    ctx.emit_event("config.changed", json!({ "paths": ["agents.defaults.model", "agents.defaults.planModel"], "changedPaths": ["agents.defaults.model", "agents.defaults.planModel"] }));
    ctx.emit_event("agent.identity.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "models");
    Ok(defaults_value(ctx))
}

// ------------------------------------------------------------------ aliases

async fn alias_value(ctx: &Arc<UiCtx>, a: &ModelAlias, all: &[ModelAlias]) -> Value {
    let (kind, tags, fallbacks) = match &a.target {
        RouteTarget::Model { fallbacks, .. } => ("model", vec![], fallbacks.iter().map(|m| m.to_string()).collect::<Vec<_>>()),
        RouteTarget::Auto { tags } => ("auto", tags.clone(), vec![]),
        RouteTarget::Preset { .. } => ("preset", vec![], vec![]),
    };
    let resolved = ctx.deps.router.resolve_alias(&a.handle, all).await.map(|t| target_to_string(&t));
    let primary = match &a.target {
        RouteTarget::Model { model, .. } => model.to_string(),
        other => target_to_string(other),
    };
    json!({ "handle": a.handle, "kind": kind, "target": primary, "fallbacks": fallbacks, "tags": tags, "resolved": resolved })
}

async fn aliases_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let list = ctx.deps.engine.config().aliases;
    let mut out = Vec::new();
    for a in &list {
        out.push(alias_value(ctx, a, &list).await);
    }
    Ok(json!({ "aliases": out, "defaults": pm_router::Router::default_aliases().iter().map(|a| a.handle.clone()).collect::<Vec<_>>() }))
}

fn alias_from_param(v: &Value) -> Result<ModelAlias, RpcError> {
    let handle = v.get("handle").and_then(Value::as_str).unwrap_or("").trim().trim_start_matches('@').to_ascii_lowercase();
    if handle.is_empty() || handle.len() > 32 || !handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(RpcError::invalid(format!("alias handle '{handle}' may only use letters, digits, '-' and '_'")));
    }
    let kind = v.get("kind").and_then(Value::as_str).unwrap_or("model");
    let target = match kind {
        "auto" => RouteTarget::Auto { tags: v.get("tags").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default() },
        "preset" => {
            let slug = v.get("target").and_then(Value::as_str).unwrap_or("").trim().trim_start_matches("preset/").to_string();
            if slug.is_empty() {
                return Err(RpcError::invalid(format!("alias @{handle}: preset slug required")));
            }
            RouteTarget::Preset { slug }
        }
        _ => {
            let s = v.get("target").and_then(Value::as_str).unwrap_or("").trim();
            let model: ModelRef = s.parse().map_err(|_| RpcError::invalid(format!("alias @{handle}: '{s}' is not provider/model")))?;
            let fallbacks = v.get("fallbacks").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter_map(|f| f.trim().parse::<ModelRef>().ok()).collect()).unwrap_or_default();
            RouteTarget::Model { model, fallbacks }
        }
    };
    Ok(ModelAlias { handle, target })
}

async fn apply_aliases(ctx: &Arc<UiCtx>, list: Vec<ModelAlias>) -> RpcResult {
    {
        let _g = ctx.config_lock.lock().await;
        let mut cfg = ctx.deps.engine.config();
        cfg.aliases = list;
        ctx.deps.engine.update_config(cfg);
        persist_engine_settings(ctx, &["aliases"]).await?;
    }
    ctx.emit_event("config.changed", json!({ "paths": ["polymind.aliases"], "changedPaths": ["polymind.aliases"] }));
    changed(ctx, "aliases");
    aliases_list(ctx).await
}

async fn aliases_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let arr = p.get("aliases").and_then(Value::as_array).ok_or_else(|| RpcError::invalid("aliases (array) required"))?;
    let mut list: Vec<ModelAlias> = Vec::new();
    for v in arr {
        let a = alias_from_param(v)?;
        if list.iter().any(|x| x.handle == a.handle) {
            return Err(RpcError::invalid(format!("duplicate alias @{}", a.handle)));
        }
        check_target_known(ctx, &a.target, &format!("alias @{}", a.handle)).await?;
        list.push(a);
    }
    apply_aliases(ctx, list).await
}

async fn aliases_reset(ctx: &Arc<UiCtx>) -> RpcResult {
    apply_aliases(ctx, pm_router::Router::default_aliases()).await
}

// ------------------------------------------------------------------ routing

async fn routing_get(ctx: &Arc<UiCtx>) -> RpcResult {
    let prefs = ctx.deps.engine.config().routing;
    let presets = ctx.deps.router.list_presets().await?;
    let providers: Vec<Value> = ctx.deps.router.list_providers().await.iter().map(|s| json!({ "id": s.config.id, "name": s.config.display_name, "tier": enum_str(s.config.tier), "enabled": s.enabled })).collect();
    Ok(json!({ "prefs": prefs, "presets": presets, "providers": providers }))
}

/// Provider ids are lower case without spaces: "Groq" or "groq cerebras" typed in a list field mean `groq` (and `cerebras`).
fn normalize_ids(list: &mut Vec<String>) {
    let mut out: Vec<String> = Vec::new();
    for id in list.iter().flat_map(|x| x.split(|c: char| c.is_whitespace() || c == ',' || c == ';')).map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    *list = out;
}

fn prefs_from(v: &Value) -> Result<RoutingPrefs, RpcError> {
    let mut prefs: RoutingPrefs = serde_json::from_value(v.clone()).map_err(|e| RpcError::invalid(format!("invalid routing prefs: {e}")))?;
    normalize_ids(&mut prefs.only);
    normalize_ids(&mut prefs.ignore);
    normalize_ids(&mut prefs.order);
    for (name, p) in [("maxPriceInput", prefs.max_price_input), ("maxPriceOutput", prefs.max_price_output)] {
        if p.is_some_and(|x| x < 0.0 || !x.is_finite()) {
            return Err(RpcError::invalid(format!("{name} must be a positive number")));
        }
    }
    Ok(prefs)
}

async fn routing_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let prefs = prefs_from(p.get("prefs").ok_or_else(|| RpcError::invalid("prefs required"))?)?;
    {
        let _g = ctx.config_lock.lock().await;
        let mut cfg = ctx.deps.engine.config();
        cfg.routing = prefs;
        ctx.deps.engine.update_config(cfg);
        persist_engine_settings(ctx, &["routing"]).await?;
    }
    ctx.emit_event("config.changed", json!({ "paths": ["polymind.routing"], "changedPaths": ["polymind.routing"] }));
    changed(ctx, "routing");
    routing_get(ctx).await
}

async fn presets_list(ctx: &Arc<UiCtx>) -> RpcResult {
    Ok(json!({ "presets": ctx.deps.router.list_presets().await? }))
}

async fn presets_save(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let slug = req_str(p, "slug")?.to_string();
    let name = p_str(p, "name").unwrap_or(&slug).to_string();
    let models: Vec<ModelRef> = p_str_list(p, "models")
        .iter()
        .map(|s| s.trim().parse::<ModelRef>().map_err(RpcError::invalid))
        .collect::<Result<_, _>>()?;
    if !models.is_empty() {
        let t = RouteTarget::Model { model: models[0].clone(), fallbacks: models[1..].to_vec() };
        check_target_known(ctx, &t, "models").await?;
    }
    let routing = match p.get("routing") {
        Some(v) if !v.is_null() => prefs_from(v)?,
        // the documented defaults (free first, fallbacks on), not the all-off `Default`
        _ => prefs_from(&json!({}))?,
    };
    // "New preset" must not silently replace a saved one with the same slug
    if p.get("isNew").and_then(Value::as_bool) == Some(true) && ctx.deps.router.list_presets().await?.iter().any(|x| x.slug == slug.trim()) {
        return Err(RpcError::invalid(format!("a preset named '{}' already exists", slug.trim())));
    }
    let temperature = p.get("temperature").and_then(Value::as_f64);
    if temperature.is_some_and(|t| !(0.0..=2.0).contains(&t)) {
        return Err(RpcError::invalid("temperature must be between 0 and 2"));
    }
    let max_tokens = p_u64(p, "maxTokens");
    if max_tokens == Some(0) {
        return Err(RpcError::invalid("maxTokens must be at least 1"));
    }
    if slug.trim().chars().count() > 48 {
        return Err(RpcError::invalid("preset slug is longer than 48 characters"));
    }
    let preset = Preset {
        slug,
        name,
        description: p_str(p, "description").map(str::to_string),
        models,
        routing,
        system_prompt: p_str(p, "systemPrompt").map(str::to_string),
        temperature: temperature.map(|t| t as f32),
        max_tokens: max_tokens.map(|n| n.min(u32::MAX as u64) as u32),
        version: 0,
        updated_at: now(),
    };
    let saved = ctx.deps.router.save_preset(preset).await?;
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "routing");
    Ok(json!({ "preset": saved }))
}

async fn presets_delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let slug = req_str(p, "slug")?;
    ctx.deps.router.delete_preset(slug).await?;
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "routing");
    Ok(json!({ "slug": slug, "deleted": true }))
}

#[cfg(test)]
mod tests {
    use super::{delisted_of, is_local_host, provider_terms, provider_with, url_host};
    use pm_types::*;
    use serde_json::json;

    fn local(url: &str) -> bool {
        url_host(url).is_some_and(|h| is_local_host(&h))
    }

    #[test]
    fn local_and_remote_servers_are_told_apart_by_the_parsed_host() {
        for u in [
            "http://localhost:8000/v1",
            "http://LOCALHOST/v1",
            "http://127.0.0.1:11434",
            "http://[::1]:8080/v1",
            "http://0.0.0.0:1234",
            "http://192.168.1.20:8000/v1",
            "http://10.0.0.7/v1",
            "http://172.20.1.1/v1",
            "http://169.254.3.4/v1",
            "http://[fd00::5]:8000/v1",
            "http://[fe80::1]/v1",
            "http://gpu-box.local:8000/v1",
            "http://app.localhost/v1",
            "http://host.docker.internal:8000/v1",
            "http://user:pw@192.168.0.2:9000/v1",
        ] {
            assert!(local(u), "{u} should be local");
        }
        for u in [
            "https://localhost.example.com/v1",
            "https://example.com/v1?u=//localhost",
            "https://api.example.com/v1/127.0.0.1",
            "https://8.8.8.8/v1",
            "https://172.32.0.1/v1",
            "https://localhost@evil.example/v1",
            "https://[2001:db8::1]/v1",
        ] {
            assert!(!local(u), "{u} should be remote");
        }
        assert_eq!(url_host("https://Api.Example.com:443/v1"), Some("api.example.com".into()));
        assert_eq!(url_host("https:///v1"), None);
        assert_eq!(url_host("no-scheme"), None);
    }

    fn status(id: &str, tier: ProviderTier, builtin: bool) -> ProviderStatus {
        let cfg: ProviderConfig = serde_json::from_value(json!({ "id": id, "displayName": id, "kind": "openai_compatible", "tier": tier, "auth": "api_key" })).unwrap();
        ProviderStatus {
            config: ProviderConfig { builtin, ..cfg },
            enabled: false,
            health: ProviderHealth::NoKey,
            keys: vec![],
            model_count: 0,
            requests_today: 0,
            tokens_today: 0,
            last_error: None,
        }
    }

    // S1-60: the badge comes from the catalog, not from the models, so a provider with none still gets it
    #[test]
    fn allowance_and_experimental_come_from_the_catalog_even_without_models() {
        let extras = catalog_extras(r#"[
            { "id": "trial-co", "allowance": "trial" },
            { "id": "bridge", "experimental": true }
        ]"#);
        assert_eq!(provider_terms(&extras, &status("trial-co", ProviderTier::Free, true).config), (Allowance::Trial, false));
        assert_eq!(provider_terms(&extras, &status("bridge", ProviderTier::Subscription, true).config), (Allowance::Paid, true));
        assert_eq!(provider_terms(&extras, &status("plain", ProviderTier::Free, true).config), (Allowance::Free, false));
        // a custom provider that reuses a catalog id gets none of the catalog's terms
        assert_eq!(provider_terms(&extras, &status("trial-co", ProviderTier::Paid, false).config), (Allowance::Paid, false));
    }

    #[test]
    fn delisted_models_are_given_per_provider() {
        let delisted = vec![("groq/old-a".to_string(), 20), ("groq/old-b".to_string(), 10), ("other/x".to_string(), 30)];
        let v = delisted_of(&delisted, "groq");
        assert_eq!(v, vec![json!({ "id": "old-a", "ref": "groq/old-a", "since": 20 }), json!({ "id": "old-b", "ref": "groq/old-b", "since": 10 })]);
        let p = provider_with(&status("groq", ProviderTier::Free, true), &delisted, None);
        assert_eq!(p["allowance"], "free");
        assert_eq!(p["experimental"], false);
        assert_eq!(p["delistedModels"].as_array().unwrap().len(), 2);
        assert!(delisted_of(&delisted, "gro").is_empty());
    }
}
