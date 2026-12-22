//! models.auth* / models.probe: provider + API key management on top of the router's BYOK pools.

use std::sync::Arc;
use std::time::Instant;

use pm_types::*;
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

fn provider_status(st: &ProviderStatus) -> &'static str {
    match st.config.auth {
        AuthMethod::ApiKey => {
            if st.keys.is_empty() {
                "missing"
            } else {
                "ok"
            }
        }
        AuthMethod::None => "static",
        AuthMethod::CliLogin => {
            if st.health == ProviderHealth::NotInstalled {
                "missing"
            } else {
                "static"
            }
        }
    }
}

fn profile_value(k: &KeyInfo) -> Value {
    let mut v = json!({
        "profileId": k.label,
        "type": "api_key",
        "status": "ok",
        "displayName": format!("{} ({})", k.label, k.masked),
        "source": "saved",
        "logoutSupported": true,
        "enabled": k.enabled,
        "priority": k.priority,
    });
    if let Some(c) = k.cooldown_until {
        v["cooldownUntil"] = json!(c);
    }
    if let Some(e) = &k.last_error {
        v["lastError"] = json!(e);
    }
    v
}

pub(crate) async fn auth_status(ctx: &Arc<UiCtx>) -> RpcResult {
    let providers = ctx.deps.router.list_providers().await;
    let mut out = Vec::new();
    let mut caps = Vec::new();
    for st in &providers {
        let c = &st.config;
        let mut v = json!({
            "provider": c.id,
            "displayName": c.display_name,
            "status": provider_status(st),
            "profiles": st.keys.iter().map(profile_value).collect::<Vec<_>>(),
            "enabled": st.enabled,
            "tier": serde_json::to_value(c.tier).unwrap_or(Value::Null),
            "modelCount": st.model_count,
        });
        if let Some(env) = &c.api_key_env {
            if st.keys.iter().any(|k| k.label == "env") {
                v["apiKey"] = json!({ "source": "env", "envVar": env });
            }
        }
        if let Some(e) = &st.last_error {
            v["lastError"] = json!(e);
        }
        out.push(v);
        caps.push(json!({
            "provider": c.id,
            "apiKeySupported": c.auth == AuthMethod::ApiKey,
            "quickApiKeySetup": c.auth == AuthMethod::ApiKey,
            "featured": c.tier == ProviderTier::Free,
            "signupUrl": c.signup_url,
            "docsUrl": c.docs_url,
            "description": c.description,
            "loginOptions": [],
        }));
    }
    Ok(json!({ "ts": now(), "providers": out, "providerCapabilities": caps }))
}

fn provider_param(p: &Value) -> Result<&str, RpcError> {
    p_str(p, "provider").ok_or_else(|| RpcError::invalid("provider required"))
}

/// Same rule as `polymind.keys.add`.
fn valid_label(l: &str) -> bool {
    l != "env" && l.len() <= 40 && l.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
}

fn refresh_models_later(ctx: &Arc<UiCtx>) {
    let c = ctx.clone();
    tokio::spawn(async move {
        let _ = <pm_router::Router as ModelRouter>::refresh(&c.deps.router).await;
        c.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
        c.emit_event("polymind.accounts.changed", json!({ "scope": "models", "ts": now() }));
    });
}

/// The Accounts page listens for this; keys changed here must show there too.
fn keys_changed(ctx: &Arc<UiCtx>) {
    ctx.emit_event("polymind.accounts.changed", json!({ "scope": "keys", "ts": now() }));
}

pub(crate) async fn set_api_key(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let key = p.get("apiKey").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| RpcError::invalid("apiKey required"))?;
    if key.len() > 4096 || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(RpcError::invalid("that does not look like an API key (no spaces or line breaks allowed)"));
    }
    let st = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).ok_or_else(|| RpcError::invalid(format!("not found: provider '{provider}'")))?;
    if st.config.auth == AuthMethod::CliLogin {
        return Err(RpcError::invalid("CLI providers use their own sign-in; Polymind never stores their credentials"));
    }
    let existing = st.keys;
    let label = match p_str(p, "profileId") {
        Some(l) => {
            // "env" is the key read from the environment variable; a saved key must not take its place.
            if !valid_label(l) {
                return Err(RpcError::invalid("label may use letters, digits, space, '-', '_' and '.' (max 40)"));
            }
            l.to_string()
        }
        None => {
            let mut n = existing.len() + 1;
            while existing.iter().any(|k| k.label == format!("key-{n}")) {
                n += 1;
            }
            format!("key-{n}")
        }
    };
    let info = ctx.deps.router.add_key(provider, &label, key).await?;
    refresh_models_later(ctx);
    keys_changed(ctx);
    Ok(json!({ "provider": provider, "profileId": info.label }))
}

pub(crate) async fn logout(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let mut labels = p_str_list(p, "profileIds");
    if labels.is_empty() {
        labels = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).map(|s| s.keys.into_iter().filter(|k| k.label != "env").map(|k| k.label).collect()).unwrap_or_default();
    }
    let mut removed = Vec::new();
    for l in labels {
        ctx.deps.router.remove_key(provider, &l).await?;
        removed.push(l);
    }
    refresh_models_later(ctx);
    keys_changed(ctx);
    Ok(json!({ "provider": provider, "removedProfiles": removed, "abortedRunIds": [] }))
}

pub(crate) async fn order_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let ids = p_str_list(p, "profileIds");
    for (i, l) in ids.iter().enumerate() {
        ctx.deps.router.set_key_priority(provider, l, (i as i32) * 10).await?;
    }
    keys_changed(ctx);
    Ok(json!({ "provider": provider, "profileIds": ids }))
}

pub(crate) async fn probe(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let t0 = Instant::now();
    let st = ctx.deps.router.test_provider(provider).await?;
    let ms = t0.elapsed().as_millis() as u64;
    let status = match st.health {
        ProviderHealth::Ok => "ok",
        ProviderHealth::AuthError => "auth",
        ProviderHealth::RateLimited => "rate_limit",
        ProviderHealth::NoKey => "skipped",
        ProviderHealth::Down => "unknown",
        ProviderHealth::NotInstalled => "no_model",
        ProviderHealth::Unknown => "unknown",
    };
    let mut entry = json!({ "label": st.config.display_name, "status": status, "latencyMs": ms });
    if let Some(e) = &st.last_error {
        entry["error"] = json!(e);
    }
    let mut out = json!({ "provider": provider, "status": status, "latencyMs": ms, "results": [entry] });
    if let Some(e) = &st.last_error {
        out["error"] = json!(e);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::valid_label;

    #[test]
    fn saved_keys_cannot_take_the_env_label() {
        assert!(valid_label("key-1") && valid_label("work key.2"));
        for bad in ["env", "a/b", "x\ny", &"k".repeat(41)] {
            assert!(!valid_label(bad), "{bad}");
        }
    }
}
