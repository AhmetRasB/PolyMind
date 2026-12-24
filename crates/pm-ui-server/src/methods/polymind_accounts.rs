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

use pm_router::KeySlot;
use pm_types::*;
use serde_json::{json, Map, Value};

use super::auth::{check_order, key_error, opt_text, save_key, saved_label, saved_order, stamp_key, unstamp_key, unstamp_provider, ENV_LABEL};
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

/// An error message in the language of the screen that asked.
fn say(ctx: &UiCtx, en: impl Into<String>, tr: impl Into<String>) -> String {
    if crate::translate::prefers_turkish(ctx) { tr.into() } else { en.into() }
}

/// Longest name (custom provider, preset), description and system prompt, in characters.
const MAX_NAME: usize = 80;
const MAX_DESCRIPTION: usize = 2_000;
const MAX_SYSTEM_PROMPT: usize = 100_000;
/// Most models of one custom provider or preset, aliases, tags of an alias, entries of a provider list.
const MAX_MODELS: usize = 1_000;
const MAX_ALIASES: usize = 500;
const MAX_TAGS: usize = 20;
const MAX_PROVIDER_LIST: usize = 500;

/// A one-line text without hidden characters (line breaks and tabs become spaces), by the shared name rule. Empty when
/// nothing that can be seen is left.
fn clean_line(s: &str) -> String {
    pm_remote_proto::names::clean_name(&s.replace(['\n', '\r', '\t'], " "), usize::MAX).unwrap_or_default()
}

/// The optional name in `k`, cleaned (see [`clean_line`]) and at most [`MAX_NAME`] characters. One without a character
/// that can be seen is refused: it would silently become the id.
fn typed_name(ctx: &UiCtx, p: &Value, k: &str, what: (&str, &str)) -> Result<Option<String>, RpcError> {
    let Some(raw) = opt_text(p, k)?.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
    let name = clean_line(raw);
    if name.is_empty() {
        return Err(super::users::hidden_chars_error(crate::translate::prefers_turkish(ctx)));
    }
    check_length(ctx, &name, MAX_NAME, what)?;
    Ok(Some(name))
}

/// Refuses a text over `max` characters instead of storing part of it. `what` names it in English and Turkish.
fn check_length(ctx: &UiCtx, s: &str, max: usize, what: (&str, &str)) -> Result<(), RpcError> {
    if s.chars().count() <= max {
        return Ok(());
    }
    Err(RpcError::invalid(say(ctx, format!("{} is too long (at most {max} characters)", what.0), format!("{} çok uzun (en çok {max} karakter)", what.1))).with_detail_code("text_too_long"))
}

/// A list of texts that may be left out or null. Anything else is refused, not read as an empty list.
fn text_list(p: &Value, k: &str) -> Result<Vec<String>, RpcError> {
    let bad = || RpcError::invalid(format!("{k} must be a list of strings"));
    match p.get(k) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Array(a)) => a.iter().map(|v| v.as_str().map(str::to_string).ok_or_else(bad)).collect(),
        Some(_) => Err(bad()),
    }
}

/// Whether each part of a model id (between spaces and `/`) has something to see. A part of nothing but combining marks
/// is drawn onto its neighbour, so two ids would look the same.
fn model_parts_visible(id: &str) -> bool {
    id.split(|c: char| c.is_whitespace() || c == '/').filter(|part| !part.is_empty()).all(|part| !clean_line(part).is_empty())
}

/// A refused number of a form, with its own text: the page shows the server's words for this code.
fn bad_number(ctx: &UiCtx, en: &str, tr: &str) -> RpcError {
    RpcError::invalid(say(ctx, en, tr)).with_detail_code("bad_number")
}

/// Model names of a custom provider or preset: trimmed, each once, none with hidden characters, parts that cannot be
/// seen or `.` / `..` parts.
fn model_names(ctx: &UiCtx, p: &Value) -> Result<Vec<String>, RpcError> {
    let mut seen = HashSet::new();
    let list: Vec<String> = text_list(p, "models")?.into_iter().map(|m| m.trim().to_string()).filter(|m| !m.is_empty() && seen.insert(m.clone())).collect();
    if list.len() > MAX_MODELS {
        return Err(RpcError::invalid(say(ctx, format!("too many models (at most {MAX_MODELS})"), format!("çok fazla model (en çok {MAX_MODELS})"))).with_detail_code("too_many_models"));
    }
    if let Some(bad) = list.iter().find(|m| m.chars().count() > 200 || m.chars().any(pm_remote_proto::names::is_hidden_char) || !model_parts_visible(m) || m.split('/').any(|part| part == "." || part == "..")) {
        let shown: String = clean_line(bad).chars().take(60).collect();
        return Err(RpcError::invalid(say(ctx, format!("'{shown}' is not a model name"), format!("'{shown}' bir model adı değil"))).with_detail_code("bad_model_name"));
    }
    Ok(list)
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
        "lastError": k.last_error.as_deref().map(pm_mcp::mask_urls_in),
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
        "baseUrl": c.base_url.as_deref().map(shown_address),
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
        "lastError": st.last_error.as_deref().map(pm_mcp::mask_urls_in),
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
    Ok(json!({ "provider": provider_out(ctx, &st), "ok": st.health == ProviderHealth::Ok, "latencyMs": ms, "error": st.last_error.as_deref().map(pm_mcp::mask_urls_in) }))
}

/// The address of a provider as it is shown. One an older version saved may hold characters nobody can see: written out,
/// not drawn.
fn shown_address(url: &str) -> String {
    pm_mcp::escape_hidden(&pm_mcp::mask_url(url))
}

/// Whether an address holds a secret that belongs in the key field: a user name and password, or a key in its query
/// (`?api_key=...`). The mask an older saved address is shown with counts as well: sent back, it must not be saved as the
/// address. A part of the path that looks like a key is allowed: it may be an account id the address needs. (It is hidden
/// where the address is shown.)
fn secret_in_url(url: &str) -> bool {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..].find(['?', '#']).map_or(url.len(), |i| start + i);
    // plain parts of the path say nothing; one with another sign in it may belong to a password or an inner address
    let plain = |part: &str| !part.is_empty() && !part.ends_with(':') && part.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | ':'));
    let parts: Vec<&str> = url[start..end].split('/').enumerate().map(|(i, part)| if i > 0 && plain(part) { "x" } else { part }).collect();
    let rest = format!("{}{}{}", &url[..start], parts.join("/"), &url[end..]);
    url.contains(pm_mcp::MASK) || pm_mcp::mask_url(&rest) != rest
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

/// Ids that mean something else in a model ref (`polymind/auto`, `preset/<slug>`), and ids made only of dots.
fn reserved_id(id: &str) -> bool {
    matches!(id, "polymind" | "preset" | "auto") || id.chars().all(|c| c == '.')
}

async fn save_custom(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "id")?.to_ascii_lowercase();
    if !valid_id(&id) {
        return Err(RpcError::invalid("id may only contain letters, digits, '-', '_' and '.'"));
    }
    if reserved_id(&id) {
        let msg = say(ctx, format!("the id '{id}' is reserved; pick another id"), format!("'{id}' kimliği ayrılmıştır; başka bir kimlik seçin"));
        return Err(RpcError::invalid(msg).with_detail_code("provider_id_reserved"));
    }
    // Held from "is the id free?" to the save, so two windows adding one id cannot both succeed.
    let guard = ctx.config_lock.lock().await;
    let existing = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == id);
    if existing.as_ref().is_some_and(|s| s.config.builtin) {
        return Err(RpcError::invalid(format!("'{id}' is a built-in provider id; pick another id")));
    }
    // "Add a server" (`isNew: true`) must not silently replace a saved custom server with the same id.
    if existing.is_some() && p_bool(p, "isNew") == Some(true) {
        return Err(RpcError::invalid(format!("a provider with the id '{id}' already exists")).with_detail_code("provider_exists"));
    }
    let mut base = req_str(p, "baseUrl")?.trim().trim_end_matches('/').to_string();
    // sent back as it was shown, it is the saved one
    if let Some(saved) = existing.as_ref().and_then(|s| s.config.base_url.as_deref()) {
        if base == shown_address(saved).trim_end_matches('/') {
            base = saved.trim_end_matches('/').to_string();
        } else if base.contains(pm_mcp::MASK) {
            let msg = say(ctx, "the address has a hidden part; type the whole address again", "adresin gizlenmiş bir bölümü var; adresin tamamını yeniden yazın");
            return Err(RpcError::invalid(msg).with_detail_code("address_masked"));
        }
    }
    let bad_address = || {
        let msg = say(ctx, "baseUrl must start with http:// or https://", "adres http:// ya da https:// ile başlamalı ve boşluk içermemeli");
        RpcError::invalid(msg).with_detail_code("url_invalid")
    };
    // A text-direction mark can make one host read as another; the address itself is not repeated in the message.
    if base.chars().any(|c| !c.is_control() && pm_remote_proto::names::is_hidden_char(c)) {
        let msg = say(
            ctx,
            "the address contains invisible or text-direction characters; type it again",
            "adreste görünmeyen ya da yazı yönünü değiştiren karakterler var; adresi yeniden yazın",
        );
        return Err(RpcError::invalid(msg).with_detail_code("url_hidden_chars"));
    }
    if !(base.starts_with("http://") || base.starts_with("https://")) || base.len() < 10 || base.len() > 2048 || base.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return Err(bad_address());
    }
    // A password or key in the address would go around the keychain and be shown on every screen.
    if secret_in_url(&base) {
        let msg = say(
            ctx,
            "the address may not contain a user name, password or key; put the key in the API key field",
            "adres kullanıcı adı, parola ya da anahtar içeremez; anahtarı API anahtarı alanına yazın",
        );
        return Err(RpcError::invalid(msg).with_detail_code("url_has_password"));
    }
    let name = typed_name(ctx, p, "displayName", ("the name", "ad"))?.unwrap_or_else(|| id.clone());
    let description = opt_text(p, "description")?.map(clean_line).filter(|d| !d.is_empty());
    check_length(ctx, description.as_deref().unwrap_or(""), MAX_DESCRIPTION, ("the description", "açıklama"))?;
    let api_key = opt_text(p, "apiKey")?.map(str::to_string);
    if let Some(e) = api_key.as_deref().and_then(|k| key_error(ctx, k)) {
        return Err(e);
    }
    let Some(host) = url_host(&base) else {
        return Err(bad_address());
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
    let models: Vec<ModelInfo> = model_names(ctx, p)?
        .into_iter()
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
        description: description.or_else(|| Some("Custom OpenAI-compatible endpoint".into())),
        default_models: models,
        builtin: false,
    };
    ctx.deps.router.save_custom_provider(cfg).await?;
    drop(guard);
    if let Some(k) = api_key {
        let label = existing.as_ref().and_then(|s| s.keys.first().map(|k| k.label.clone())).unwrap_or_else(|| "key-1".into());
        ctx.deps.router.add_key(&id, &label, &k).await?;
        stamp_key(ctx, &id, &label).await;
    } else if existing.is_none() {
        ctx.deps.router.set_provider_enabled(&id, true).await?;
    }
    refresh_models_later(ctx);
    changed(ctx, "providers");
    Ok(provider_out(ctx, &status_of(ctx, &id).await?))
}

async fn delete_custom(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "id")?;
    let (reset, mut cleaned);
    {
        let _g = ctx.config_lock.lock().await;
        let st = status_of(ctx, id).await?;
        if st.config.builtin {
            return Err(RpcError::invalid("built-in providers cannot be deleted (disable them instead)"));
        }
        // read first: when that fails, nothing has changed yet
        let users = model_users(ctx).await?;
        let (projects, pins) = super::polymind_council::users_of_provider(ctx, id).await?;
        (reset, cleaned) = forget_provider(ctx, id, users).await?;
        (cleaned.council_projects_using, cleaned.council_pins_using) = (projects, pins);
        ctx.deps.router.delete_custom_provider(id).await?;
    }
    if !reset.is_empty() {
        defaults_changed(ctx);
    }
    let mut paths: Vec<&str> = Vec::new();
    if !cleaned.routing_cleaned.is_empty() {
        paths.push("polymind.routing");
    }
    if !(cleaned.aliases_changed.is_empty() && cleaned.aliases_removed.is_empty()) {
        paths.push("polymind.aliases");
    }
    if !cleaned.fallbacks_cleaned.is_empty() {
        paths.push("agents.defaults");
    }
    if !paths.is_empty() {
        ctx.emit_event("config.changed", json!({ "paths": paths, "changedPaths": paths }));
    }
    unstamp_provider(ctx, id).await;
    refresh_models_later(ctx);
    changed(ctx, "providers");
    let mut out = json!({ "id": id, "deleted": true, "defaultsReset": reset });
    if let (Some(o), Value::Object(c)) = (out.as_object_mut(), enum_str(cleaned)) {
        o.extend(c);
    }
    Ok(out)
}

/// What [`forget_provider`] changed besides the defaults, as `polymind.providers.deleteCustom` answers it.
#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Cleaned {
    /// Lists of the routing settings the provider was taken out of (`only`, `ignore`, `order`). An `only` list left
    /// empty means every provider again.
    routing_cleaned: Vec<&'static str>,
    /// Defaults (`model`, `planModel`) that lost a fallback model on it.
    fallbacks_cleaned: Vec<&'static str>,
    /// Aliases that go on with their other models.
    aliases_changed: Vec<String>,
    /// Aliases that had no other model.
    aliases_removed: Vec<String>,
    /// Presets that go on with their other models and lists.
    presets_changed: Vec<String>,
    /// Presets all of whose models were on it: kept as they are for the user to edit, since a preset needs a model.
    presets_without_model: Vec<String>,
    /// Names of the automations, channels, templates and agents whose model was on it, or is one of
    /// `presets_without_model`. They keep it, for the user to pick another one: only the user knows which model may
    /// answer there.
    automations_using: Vec<String>,
    channels_using: Vec<String>,
    templates_using: Vec<String>,
    agents_using: Vec<String>,
    /// Projects one of whose council roles is a model on it (the default roles by a name of their own).
    council_projects_using: Vec<String>,
    /// Names of the council's CLI agents whose pinned model is written as one of its models.
    council_pins_using: Vec<String>,
}

/// Everything outside the settings that is saved with a model of its own: its name and that model.
#[derive(Default)]
struct ModelUsers {
    automations: Vec<(String, RouteTarget)>,
    channels: Vec<(String, RouteTarget)>,
    templates: Vec<(String, RouteTarget)>,
    agents: Vec<(String, RouteTarget)>,
}

impl ModelUsers {
    /// The names of those whose model `uses` picks: automations, channels, templates, agents.
    fn names(self, uses: impl Fn(&RouteTarget) -> bool) -> [Vec<String>; 4] {
        [self.automations, self.channels, self.templates, self.agents].map(|list| {
            let mut names: Vec<String> = list.into_iter().filter(|(_, t)| uses(t)).map(|(name, _)| name).collect();
            names.sort();
            names
        })
    }
}

/// Where channels (the gateway and `feat_channels.rs`) and templates (`feat_system.rs`) are saved. Only read here.
const KV_CHANNELS: &str = "gateway/channels/";
const KV_TEMPLATES: &str = "polymind/templates/";

async fn model_users(ctx: &Arc<UiCtx>) -> Result<ModelUsers, RpcError> {
    let store = &ctx.deps.store;
    let mut users = ModelUsers::default();
    if let Some(gw) = &ctx.deps.gateway {
        users.automations = gw.list_automations().await.into_iter().filter_map(|a| Some((a.name, a.target?))).collect();
    }
    let channels = store.kv_list(KV_CHANNELS).await?.into_iter().filter_map(|(_, v)| serde_json::from_value::<ChannelConfig>(v).ok());
    users.channels = channels.filter_map(|c| Some((c.name, c.target?))).collect();
    let templates = store.kv_list(KV_TEMPLATES).await?.into_iter();
    users.templates = templates.filter_map(|(_, t)| Some((t["name"].as_str()?.to_string(), parse_target(t["model"].as_str()?)?))).collect();
    users.agents = store.list_agents().await?.into_iter().map(|a| (a.name, a.target)).collect();
    Ok(users)
}

/// Takes `id` out of the provider lists; returns the names of the lists that had it.
fn drop_from_lists(prefs: &mut RoutingPrefs, id: &str) -> Vec<&'static str> {
    let id = pm_router::fold_provider_id(id);
    let mut had = Vec::new();
    for (name, list) in [("only", &mut prefs.only), ("ignore", &mut prefs.ignore), ("order", &mut prefs.order)] {
        let before = list.len();
        list.retain(|x| pm_router::fold_provider_id(x) != id);
        if list.len() != before {
            had.push(name);
        }
    }
    had
}

/// Takes a custom provider that is about to be deleted out of every setting that names it: left in an `only` list it
/// fails every chat, as a model of a default or an alias every chat that uses that. Returns the defaults that were
/// reset and the rest that changed, with the names of the `users` that still have it. Call it with the config lock held.
async fn forget_provider(ctx: &Arc<UiCtx>, id: &str, users: ModelUsers) -> Result<(Vec<&'static str>, Cleaned), RpcError> {
    let mut done = Cleaned::default();
    let on_it = |m: &ModelRef| m.provider == id;
    // Deleting a server that hides a built-in provider with its id brings that one back: the lists then stay right.
    let id_stays = builtin_extras().contains_key(id);

    let mut presets: Vec<Preset> = Vec::new();
    for mut preset in ctx.deps.router.list_presets().await? {
        let before = preset.models.len();
        if before > 0 && preset.models.iter().all(on_it) {
            done.presets_without_model.push(preset.slug);
            continue;
        }
        preset.models.retain(|m| !on_it(m));
        let listed = !id_stays && !drop_from_lists(&mut preset.routing, id).is_empty();
        if listed || preset.models.len() != before {
            done.presets_changed.push(preset.slug.clone());
            presets.push(preset);
        }
    }

    let names = users.names(|t| match t {
        RouteTarget::Model { model, fallbacks } => on_it(model) || fallbacks.iter().any(on_it),
        RouteTarget::Preset { slug } => done.presets_without_model.contains(slug),
        RouteTarget::Auto { .. } => false,
    });
    [done.automations_using, done.channels_using, done.templates_using, done.agents_using] = names;

    let reset = reset_defaults(ctx, |t| match t {
        RouteTarget::Model { model, .. } => on_it(model),
        RouteTarget::Preset { slug } => done.presets_without_model.contains(slug),
        RouteTarget::Auto { .. } => false,
    })
    .await?;

    let mut cfg = ctx.deps.engine.config();
    let mut keys: Vec<&str> = Vec::new();
    if !id_stays {
        done.routing_cleaned = drop_from_lists(&mut cfg.routing, id);
        if !done.routing_cleaned.is_empty() {
            keys.push("routing");
        }
    }
    for (name, key, target) in [("model", "defaultTarget", Some(&mut cfg.default_target)), ("planModel", "defaultPlanTarget", cfg.default_plan_target.as_mut())] {
        if let Some(RouteTarget::Model { fallbacks, .. }) = target {
            let before = fallbacks.len();
            fallbacks.retain(|m| !on_it(m));
            if fallbacks.len() != before {
                done.fallbacks_cleaned.push(name);
                keys.push(key);
            }
        }
    }
    cfg.aliases.retain_mut(|a| {
        let RouteTarget::Model { model, fallbacks } = &mut a.target else { return true };
        if !on_it(model) && !fallbacks.iter().any(on_it) {
            return true;
        }
        fallbacks.retain(|m| !on_it(m));
        if on_it(model) {
            if fallbacks.is_empty() {
                done.aliases_removed.push(a.handle.clone());
                return false;
            }
            *model = fallbacks.remove(0);
        }
        done.aliases_changed.push(a.handle.clone());
        true
    });
    if !(done.aliases_changed.is_empty() && done.aliases_removed.is_empty()) {
        keys.push("aliases");
    }
    if !keys.is_empty() {
        ctx.deps.engine.update_config(cfg);
        persist_engine_settings(ctx, &keys).await?;
    }
    for preset in presets {
        ctx.deps.router.save_preset(preset).await?;
    }
    Ok((reset, done))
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
    let slot = match opt_text(p, "label")? {
        None => KeySlot::Next,
        // An "add" form (`isNew: true`) must not silently replace a saved key. "Replace" on the Secrets page
        // (`replace: true`) must not bring back a key deleted in another window.
        Some(l) if p_bool(p, "isNew") == Some(true) => KeySlot::New(l),
        Some(l) if p_bool(p, "replace") == Some(true) => KeySlot::Existing(l),
        Some(l) => KeySlot::Any(l),
    };
    let info = save_key(ctx, id, key, slot).await?;
    Ok(json!({ "provider": id, "key": key_value(&info) }))
}

async fn keys_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "provider")?;
    let label = req_str(p, "label")?;
    // the key may be named in another spelling that looks the same
    let keys = status_of(ctx, id).await?.keys;
    let label = saved_label(&keys, label).unwrap_or(label);
    if label == ENV_LABEL {
        return Err(RpcError::invalid("this key comes from an environment variable; remove it there"));
    }
    ctx.deps.router.remove_key(id, label).await?;
    unstamp_key(ctx, id, label).await;
    refresh_models_later(ctx);
    changed(ctx, "keys");
    Ok(json!({ "provider": id, "label": label, "removed": true }))
}

async fn keys_set_priority(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = req_str(p, "provider")?;
    // Either one key + priority, or the whole order (first = tried first).
    let order = p_str_list(p, "order");
    if !order.is_empty() {
        let keys = status_of(ctx, id).await?.keys;
        let order = saved_order(order, &keys);
        check_order(&order, &keys)?;
        ctx.deps.router.set_key_order(id, &order).await?;
    } else {
        let label = req_str(p, "label")?;
        let prio = p.get("priority").and_then(Value::as_i64).ok_or_else(|| RpcError::invalid("priority required"))?;
        let keys = status_of(ctx, id).await?.keys;
        ctx.deps.router.set_key_priority(id, saved_label(&keys, label).unwrap_or(label), prio.clamp(-10_000, 10_000) as i32).await?;
    }
    changed(ctx, "keys");
    Ok(provider_out(ctx, &status_of(ctx, id).await?))
}

// ------------------------------------------------------------------ subscription CLIs

/// Tells the router what a check of a sign-in CLI found. Routing, the model list and the Dashboard must agree with the
/// page that checked: a CLI found not installed or signed out is not offered.
pub(super) fn note_cli_check(ctx: &UiCtx, provider: &str, i: &pm_providers::CliInfo) {
    let logged_in = if i.installed { i.logged_in } else { None };
    ctx.deps.router.note_cli_detection(provider, Some(i.installed), logged_in, i.problem.as_deref(), i.signed_in_at);
}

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
        match &info {
            Some(i) => note_cli_check(ctx, &c.id, i),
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
    // Council keeps its own answers for a while: it must not go on telling what was true before this check (S1-24)
    super::polymind_council::forget_cli_checks();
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
    let refs = unknown.join(", ");
    let msg = say(ctx, format!("{field}: unknown model {refs}"), format!("{field}: bilinmeyen model {refs}"));
    Err(RpcError::invalid(msg).with_details(json!({ "code": "unknown_model", "reason": "unknown_model", "refs": unknown, "field": field })))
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

/// "Auto" picked for a default means the Auto Polymind starts with (free models), whose ref is also `polymind/auto`:
/// read literally the ref has no tags, and picking Auto again would quietly drop the free-only limit. When the setting
/// is some kind of Auto already, it stays as it is.
pub(crate) fn default_param(v: &Value, field: &str, current: Option<&RouteTarget>) -> Result<RouteTarget, RpcError> {
    if v.as_str().is_some_and(|s| matches!(s.trim(), "auto" | "polymind/auto")) {
        return Ok(match current {
            Some(t @ RouteTarget::Auto { .. }) => t.clone(),
            _ => first_default(),
        });
    }
    parse_target_param(v, field)
}

/// The default model of a fresh install.
pub(crate) fn first_default() -> RouteTarget {
    pm_engine::EngineConfig::default().default_target
}

/// A default that names something about to be deleted (`gone`) fails every new chat: the default goes back to Auto, the
/// Plan model to "same as the default". Returns which were reset. Call it with the config lock held. (Aliases of
/// a deleted preset keep their target and read as not usable until the user picks another one.)
async fn reset_defaults(ctx: &Arc<UiCtx>, gone: impl Fn(&RouteTarget) -> bool) -> Result<Vec<&'static str>, RpcError> {
    let mut cfg = ctx.deps.engine.config();
    let mut reset = Vec::new();
    if gone(&cfg.default_target) {
        cfg.default_target = first_default();
        reset.push("model");
    }
    if cfg.default_plan_target.as_ref().is_some_and(gone) {
        cfg.default_plan_target = None;
        reset.push("planModel");
    }
    if !reset.is_empty() {
        ctx.deps.engine.update_config(cfg);
        persist_engine_settings(ctx, &["defaultTarget", "defaultPlanTarget"]).await?;
    }
    Ok(reset)
}

/// The optional fallback models in `k`: `provider/model` texts, empty ones left out. Anything else is refused, not
/// dropped without a word.
pub(crate) fn fallback_refs(p: &Value, k: &str, field: &str) -> Result<Vec<ModelRef>, RpcError> {
    text_list(p, k)?
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<ModelRef>().map_err(|_| RpcError::invalid(format!("{field}: '{}' is not provider/model", clean_line(s))).with_detail_code("bad_fallback")))
        .collect()
}

async fn defaults_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // Same lock as `config.*`: a config document save running at the same time must not undo this change.
    let _g = ctx.config_lock.lock().await;
    let mut cfg = ctx.deps.engine.config();
    if let Some(v) = p.get("model").filter(|v| !v.is_null()) {
        let mut t = default_param(v, "model", Some(&cfg.default_target))?;
        if let (RouteTarget::Model { fallbacks, .. }, true) = (&mut t, p.get("fallbacks").is_some_and(|v| !v.is_null())) {
            *fallbacks = fallback_refs(p, "fallbacks", "fallbacks")?;
        }
        check_target_known(ctx, &t, "model").await?;
        cfg.default_target = t;
    }
    if p_has(p, "planModel") {
        cfg.default_plan_target = match p.get("planModel") {
            Some(Value::Null) | None => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(v) => Some(default_param(v, "planModel", cfg.default_plan_target.as_ref())?),
        };
        if let Some(t) = &cfg.default_plan_target {
            check_target_known(ctx, t, "planModel").await?;
        }
    }
    ctx.deps.engine.update_config(cfg);
    persist_engine_settings(ctx, &["defaultTarget", "defaultPlanTarget"]).await?;
    defaults_changed(ctx);
    Ok(defaults_value(ctx))
}

fn defaults_changed(ctx: &Arc<UiCtx>) {
    ctx.emit_event("config.changed", json!({ "paths": ["agents.defaults.model", "agents.defaults.planModel"], "changedPaths": ["agents.defaults.model", "agents.defaults.planModel"] }));
    ctx.emit_event("agent.identity.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "models");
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

fn alias_from_param(ctx: &UiCtx, v: &Value) -> Result<ModelAlias, RpcError> {
    let handle = v.get("handle").and_then(Value::as_str).unwrap_or("").trim().trim_start_matches('@').to_ascii_lowercase();
    if handle.is_empty() || handle.len() > 32 || !handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(RpcError::invalid(format!("alias handle '{handle}' may only use letters, digits, '-' and '_'")));
    }
    let kind = opt_text(v, "kind")?.unwrap_or("model");
    let target = match kind {
        "auto" => {
            let tags: Vec<String> = text_list(v, "tags")?.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            if tags.len() > MAX_TAGS || tags.iter().any(|t| t.chars().count() > 40 || pm_remote_proto::names::valid_name(t, 40).is_none()) {
                let msg = say(
                    ctx,
                    format!("alias @{handle}: at most {MAX_TAGS} tags of up to 40 visible characters"),
                    format!("@{handle} takma adı: en çok {MAX_TAGS} etiket, her biri en çok 40 görünür karakter olabilir"),
                );
                return Err(RpcError::invalid(msg).with_detail_code("bad_alias_tags"));
            }
            RouteTarget::Auto { tags }
        }
        "preset" => {
            let slug = v.get("target").and_then(Value::as_str).unwrap_or("").trim().trim_start_matches("preset/").to_string();
            if slug.is_empty() {
                return Err(RpcError::invalid(format!("alias @{handle}: preset slug required")));
            }
            RouteTarget::Preset { slug }
        }
        "model" => {
            let s = v.get("target").and_then(Value::as_str).unwrap_or("").trim();
            let model: ModelRef = s.parse().map_err(|_| RpcError::invalid(format!("alias @{handle}: '{s}' is not provider/model")))?;
            let fallbacks = fallback_refs(v, "fallbacks", &format!("alias @{handle}"))?;
            RouteTarget::Model { model, fallbacks }
        }
        _ => return Err(RpcError::invalid(format!("alias @{handle}: kind must be model, auto or preset"))),
    };
    Ok(ModelAlias { handle, target })
}

/// Refuses an alias that names a model or preset Polymind does not know. One that is saved this way already stays valid
/// (its preset or provider was deleted since), so the other rows can still be saved.
pub(crate) async fn check_aliases_known(ctx: &Arc<UiCtx>, list: &[ModelAlias], saved: &[ModelAlias]) -> Result<(), RpcError> {
    for a in list {
        if !saved.iter().any(|s| s.handle.trim_start_matches('@').eq_ignore_ascii_case(&a.handle) && s.target == a.target) {
            check_target_known(ctx, &a.target, &format!("alias @{}", a.handle)).await?;
        }
    }
    Ok(())
}

async fn apply_aliases(ctx: &Arc<UiCtx>, list: Vec<ModelAlias>) -> RpcResult {
    {
        let _g = ctx.config_lock.lock().await;
        let mut cfg = ctx.deps.engine.config();
        check_aliases_known(ctx, &list, &cfg.aliases).await?;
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
    if arr.len() > MAX_ALIASES {
        return Err(RpcError::invalid(say(ctx, format!("too many aliases (at most {MAX_ALIASES})"), format!("çok fazla takma ad (en çok {MAX_ALIASES})"))).with_detail_code("too_many_aliases"));
    }
    let mut list: Vec<ModelAlias> = Vec::new();
    for v in arr {
        let a = alias_from_param(ctx, v)?;
        if list.iter().any(|x| x.handle == a.handle) {
            return Err(RpcError::invalid(format!("duplicate alias @{}", a.handle)));
        }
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

/// Provider ids are lower case without spaces: "Groq" or "groq cerebras" typed in a list field mean `groq` (and
/// `cerebras`), and "GEMİNİ" typed on a Turkish keyboard means `gemini`.
fn normalize_ids(list: &mut Vec<String>) {
    let mut out: Vec<String> = Vec::new();
    for id in list.iter().flat_map(|x| x.split(|c: char| c.is_whitespace() || c == ',' || c == ';')).map(pm_router::fold_provider_id).filter(|x| !x.is_empty()) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    *list = out;
}

/// The routing settings in `v`, with the rules every way to save them shares. The text is English: a caller without a
/// window to answer uses this, and pages have their own text for the code.
pub(crate) fn prefs_from(v: &Value) -> Result<RoutingPrefs, RpcError> {
    read_prefs(v, "polymind.routing", false)
}

/// See [`prefs_from`]. `at` is where the settings are, for the path in the error; `tr` asks for a Turkish text.
pub(crate) fn read_prefs(v: &Value, at: &str, tr: bool) -> Result<RoutingPrefs, RpcError> {
    let bad = |key: &str, en: String, tr_text: String| {
        let path = if key.is_empty() { at.to_string() } else { format!("{at}.{key}") };
        let why = if tr { tr_text } else { en };
        let msg = if tr { format!("geçersiz yönlendirme ayarı: {path}: {why}") } else { format!("invalid routing setting: {path}: {why}") };
        RpcError::invalid(msg).with_details(json!({ "code": "invalid_config", "reason": "invalid_config", "issues": [{ "path": path, "message": why }] }))
    };
    let Some(given) = v.as_object() else {
        return Err(bad("", "expected an object".into(), "bir nesne olmalı".into()));
    };
    // A setting nobody reads would be "saved" without an effect; the settings that exist are the ones that are written.
    let known = enum_str(RoutingPrefs::default());
    for (k, v) in given {
        let shown: String = clean_line(k).chars().take(80).collect();
        if known.get(k).is_none() {
            return Err(bad(&shown, "unknown setting".into(), "bilinmeyen ayar".into()));
        }
        // one at a time, so that the error names the setting
        if serde_json::from_value::<RoutingPrefs>(json!({ k.as_str(): v })).is_err() {
            return Err(bad(&shown, "not a valid value".into(), "geçerli bir değer değil".into()));
        }
    }
    let mut prefs: RoutingPrefs = serde_json::from_value(v.clone()).map_err(|_| bad("", "not valid".into(), "geçerli değil".into()))?;
    for (name, list) in [("only", &mut prefs.only), ("ignore", &mut prefs.ignore), ("order", &mut prefs.order)] {
        if list.len() > MAX_PROVIDER_LIST {
            return Err(bad(name, format!("a provider list may hold at most {MAX_PROVIDER_LIST} entries"), format!("bir sağlayıcı listesinde en çok {MAX_PROVIDER_LIST} kayıt olabilir")));
        }
        normalize_ids(list);
    }
    for (name, p) in [("maxPriceInput", prefs.max_price_input), ("maxPriceOutput", prefs.max_price_output)] {
        if p.is_some_and(|x| x < 0.0 || !x.is_finite()) {
            return Err(bad(name, "must be a positive number".into(), "pozitif bir sayı olmalı".into()));
        }
    }
    Ok(prefs)
}

/// Refuses a provider list that names a provider Polymind does not have: with a typo in "only" every chat would fail.
/// Ids `saved` already holds stay valid (a custom provider deleted since), so the rest of the form can still be saved.
pub(crate) async fn check_providers_known(ctx: &Arc<UiCtx>, prefs: &RoutingPrefs, saved: Option<&RoutingPrefs>) -> Result<(), RpcError> {
    let mut known: HashSet<String> = ctx.deps.router.list_providers().await.iter().map(|s| pm_router::fold_provider_id(&s.config.id)).collect();
    if let Some(s) = saved {
        known.extend(s.only.iter().chain(&s.ignore).chain(&s.order).map(|x| pm_router::fold_provider_id(x)));
    }
    let mut unknown: Vec<String> = Vec::new();
    for id in prefs.only.iter().chain(&prefs.ignore).chain(&prefs.order).filter(|id| !known.contains(*id)) {
        let shown: String = clean_line(id).chars().take(48).collect();
        if !unknown.contains(&shown) {
            unknown.push(shown);
        }
        if unknown.len() == 10 {
            break;
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    let names = unknown.join(", ");
    let msg = say(
        ctx,
        format!("unknown provider: {names}. Use the provider ids, for example groq or gemini."),
        format!("bilinmeyen sağlayıcı: {names}. Sağlayıcı kimliklerini kullanın, örneğin groq ya da gemini."),
    );
    Err(RpcError::invalid(msg).with_details(json!({ "code": "unknown_provider", "reason": "unknown_provider", "providers": unknown })))
}

async fn routing_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let prefs = read_prefs(p.get("prefs").ok_or_else(|| RpcError::invalid("prefs required"))?, "polymind.routing", crate::translate::prefers_turkish(ctx))?;
    {
        let _g = ctx.config_lock.lock().await;
        let mut cfg = ctx.deps.engine.config();
        check_providers_known(ctx, &prefs, Some(&cfg.routing)).await?;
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
    let name = typed_name(ctx, p, "name", ("the preset name", "ön ayar adı"))?.unwrap_or_else(|| slug.clone());
    let description = opt_text(p, "description")?.map(clean_line).filter(|d| !d.is_empty());
    check_length(ctx, description.as_deref().unwrap_or(""), MAX_DESCRIPTION, ("the description", "açıklama"))?;
    let system_prompt = opt_text(p, "systemPrompt")?.map(str::to_string);
    check_length(ctx, system_prompt.as_deref().unwrap_or(""), MAX_SYSTEM_PROMPT, ("the system prompt", "sistem istemi"))?;
    let models: Vec<ModelRef> = model_names(ctx, p)?
        .iter()
        .map(|s| s.parse::<ModelRef>().map_err(RpcError::invalid))
        .collect::<Result<_, _>>()?;
    let routing = match p.get("routing") {
        Some(v) if !v.is_null() => read_prefs(v, "routing", crate::translate::prefers_turkish(ctx))?,
        // the documented defaults (free first, fallbacks on), not the all-off `Default`
        _ => prefs_from(&json!({}))?,
    };
    // Held to the save: neither a second "new preset" nor a delete in another window comes between check and save.
    let guard = ctx.config_lock.lock().await;
    let saved = ctx.deps.router.list_presets().await?.into_iter().find(|x| x.slug == slug);
    // "New preset" must not silently replace a saved one with the same slug
    if p_bool(p, "isNew") == Some(true) && saved.is_some() {
        return Err(RpcError::invalid(format!("a preset named '{slug}' already exists")));
    }
    check_providers_known(ctx, &routing, saved.as_ref().map(|x| &x.routing)).await?;
    // models the preset already names stay valid (their provider was deleted since)
    let mut new = models.iter().filter(|m| !saved.as_ref().is_some_and(|x| x.models.contains(m))).cloned();
    if let Some(model) = new.next() {
        check_target_known(ctx, &RouteTarget::Model { model, fallbacks: new.collect() }, "models").await?;
    }
    let given = |k: &str| p.get(k).filter(|v| !v.is_null());
    let temperature = given("temperature").and_then(Value::as_f64);
    if temperature.is_none() && given("temperature").is_some() {
        return Err(bad_number(ctx, "temperature must be a number between 0 and 2", "sıcaklık 0 ile 2 arasında bir sayı olmalı"));
    }
    if temperature.is_some_and(|t| !(0.0..=2.0).contains(&t)) {
        return Err(bad_number(ctx, "temperature must be between 0 and 2", "sıcaklık 0 ile 2 arasında olmalı"));
    }
    // 1.5 is refused, not cut to 1
    let max_tokens = given("maxTokens").and_then(Value::as_u64);
    if max_tokens == Some(0) || (max_tokens.is_none() && given("maxTokens").is_some()) {
        return Err(bad_number(ctx, "maxTokens must be a whole number, at least 1", "en çok token sayısı 1 ya da daha büyük bir tam sayı olmalı"));
    }
    if slug.trim().chars().count() > 48 {
        return Err(RpcError::invalid("preset slug is longer than 48 characters"));
    }
    let preset = Preset {
        slug,
        name,
        description,
        models,
        routing,
        system_prompt,
        temperature: temperature.map(|t| t as f32),
        max_tokens: max_tokens.map(|n| n.min(u32::MAX as u64) as u32),
        version: 0,
        updated_at: now(),
    };
    let saved = ctx.deps.router.save_preset(preset).await?;
    drop(guard);
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "routing");
    Ok(json!({ "preset": saved }))
}

async fn presets_delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let slug = req_str(p, "slug")?;
    let (reset, users);
    {
        let _g = ctx.config_lock.lock().await;
        if !ctx.deps.router.list_presets().await?.iter().any(|x| x.slug == slug) {
            let shown: String = clean_line(slug).chars().take(48).collect();
            return Err(RpcError::invalid(format!("not found: preset '{shown}'")).with_detail_code("not_found"));
        }
        // read first: when that fails, nothing has changed yet
        users = model_users(ctx).await?;
        reset = reset_defaults(ctx, |t| matches!(t, RouteTarget::Preset { slug: s } if s == slug)).await?;
        ctx.deps.router.delete_preset(slug).await?;
    }
    if !reset.is_empty() {
        defaults_changed(ctx);
    }
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    changed(ctx, "routing");
    // They keep the preset, for the user to pick another model, as when a provider is deleted.
    let [automations, channels, templates, agents] = users.names(|t| matches!(t, RouteTarget::Preset { slug: s } if s == slug));
    Ok(json!({
        "slug": slug, "deleted": true, "defaultsReset": reset,
        "automationsUsing": automations, "channelsUsing": channels, "templatesUsing": templates, "agentsUsing": agents,
    }))
}

#[cfg(test)]
mod tests {
    use super::{clean_line, delisted_of, reserved_id, secret_in_url, is_local_host, provider_terms, provider_with, url_host};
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

    #[test]
    fn a_password_in_an_address_is_found_and_hidden() {
        for bad in ["https://user:pass@example.com/v1", "https://a@b:pw@example.com", "https://example.com/v1?api_key=x1", "https://example.com/v1?v=2&token=x1"] {
            assert!(secret_in_url(bad), "{bad}");
            assert!(secret_in_url(&pm_mcp::mask_url(bad)), "the mask of {bad} is not an address either");
        }
        for ok in ["https://example.com/v1/@user", "https://example.com?x=a@b", "https://example.com/v1", "https://example.com/v1?api-version=2024-10"] {
            assert!(!secret_in_url(ok), "{ok}");
        }
        // S2-213: an account id in the path is a part of the address; it is hidden where the address is shown
        let id = "0123456789abcdef".repeat(2);
        for ok in [format!("https://example.com/client/v4/accounts/{id}/ai/v1"), format!("https://example.com/s/{id}")] {
            assert!(!secret_in_url(&ok), "{ok}");
            assert!(!super::shown_address(&ok).contains(&id), "{ok}");
        }
        for bad in [format!("https://user:pw/{id}@example.com/v1"), format!("https://example.com/{id}/v1?token=x1"), format!("https://example.com/{id}/https://user:pw@example.org/")] {
            assert!(secret_in_url(&bad), "{bad}");
        }
    }

    #[test]
    fn reserved_ids_and_hidden_characters() {
        for id in ["polymind", "preset", "auto", ".", "..", "..."] {
            assert!(reserved_id(id), "{id}");
        }
        assert!(!reserved_id("my.lab") && !reserved_id("presets"));
        assert_eq!(clean_line("İş\u{202E}txt.exe\u{7}\nx"), "İştxt.exe x");
        assert_eq!(clean_line("\u{3164}\u{200D}"), "");
        assert_eq!(clean_line("👩\u{200D}💻 Lab"), "👩\u{200D}💻 Lab", "emoji sequences stay whole");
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
