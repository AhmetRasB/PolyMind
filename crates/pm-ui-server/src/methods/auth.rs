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
    // The key read from the provider's environment variable comes back on every start: it cannot be signed out here.
    let from_env = k.label == ENV_LABEL;
    let mut v = json!({
        "profileId": k.label,
        "type": "api_key",
        "status": "ok",
        "displayName": format!("{} ({})", k.label, k.masked),
        "source": if from_env { "env" } else { "saved" },
        "logoutSupported": !from_env,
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

/// The label of the key the router reads from the provider's environment variable.
pub(crate) const ENV_LABEL: &str = "env";

/// A saved key's label (shared with `polymind.keys.add`). The caller trims it first; "env" in any case is reserved.
pub(crate) fn valid_label(l: &str) -> bool {
    !l.is_empty() && !l.eq_ignore_ascii_case(ENV_LABEL) && l.len() <= 40 && l.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
}

/// An API key as pasted: one token, no spaces, line breaks or control characters (shared with `polymind.keys.*`).
pub(crate) fn valid_key(k: &str) -> bool {
    !k.is_empty() && k.len() <= 4096 && !k.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Every label must name a saved key of the provider, once: checked before anything changes, so a stale list from
/// another window never leaves the order half applied.
pub(crate) fn check_order(order: &[String], keys: &[KeyInfo]) -> Result<(), RpcError> {
    for (i, l) in order.iter().enumerate() {
        if order[..i].contains(l) {
            return Err(RpcError::invalid(format!("key '{l}' is listed twice")));
        }
        if !keys.iter().any(|k| &k.label == l) {
            return Err(RpcError::invalid(format!("not found: key '{l}'")));
        }
    }
    Ok(())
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
    if !valid_key(key) {
        return Err(RpcError::invalid("that does not look like an API key (no spaces or line breaks allowed)"));
    }
    let st = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).ok_or_else(|| RpcError::invalid(format!("not found: provider '{provider}'")))?;
    if st.config.auth == AuthMethod::CliLogin {
        return Err(RpcError::invalid("CLI providers use their own sign-in; Polymind never stores their credentials"));
    }
    let existing = st.keys;
    let label = match p_str(p, "profileId").map(str::trim) {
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
    if labels.iter().any(|l| l == ENV_LABEL) {
        return Err(RpcError::invalid("this key comes from an environment variable; remove it there"));
    }
    if labels.is_empty() {
        labels = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).map(|s| s.keys.into_iter().filter(|k| k.label != ENV_LABEL).map(|k| k.label).collect()).unwrap_or_default();
    }
    let mut removed = Vec::new();
    let mut failed = None;
    for l in labels {
        match ctx.deps.router.remove_key(provider, &l).await {
            Ok(()) => removed.push(l),
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    // Keys removed before a failure are gone: the pages must show that even when the call fails.
    if !removed.is_empty() {
        refresh_models_later(ctx);
        keys_changed(ctx);
    }
    if let Some(e) = failed {
        return Err(e.into());
    }
    Ok(json!({ "provider": provider, "removedProfiles": removed, "abortedRunIds": [] }))
}

pub(crate) async fn order_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let ids = p_str_list(p, "profileIds");
    let st = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).ok_or_else(|| RpcError::invalid(format!("not found: provider '{provider}'")))?;
    check_order(&ids, &st.keys)?;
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
    use super::*;

    #[test]
    fn saved_keys_cannot_take_the_env_label() {
        assert!(valid_label("key-1") && valid_label("work key.2"));
        for bad in ["env", "ENV", "Env", "", "a/b", "x\ny", "ç", &"k".repeat(41)] {
            assert!(!valid_label(bad), "{bad}");
        }
    }

    #[test]
    fn keys_are_one_printable_token() {
        assert!(valid_key("sk-abc_123.XYZ"));
        for bad in ["", "a b", "a\tb", "a\u{0}b", "a\u{7f}b", "a\u{a0}b", &"k".repeat(4097)] {
            assert!(!valid_key(bad), "{bad:?}");
        }
    }

    #[test]
    fn key_order_is_checked_before_it_is_applied() {
        let key = |l: &str| KeyInfo { provider_id: "groq".into(), label: l.into(), masked: "x".into(), priority: 0, enabled: true, cooldown_until: None, last_error: None };
        let keys = [key("a"), key("b")];
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(check_order(&s(&["b", "a"]), &keys).is_ok());
        assert!(check_order(&[], &keys).is_ok());
        assert!(check_order(&s(&["a", "ghost"]), &keys).is_err(), "unknown label");
        assert!(check_order(&s(&["a", "a"]), &keys).is_err(), "listed twice");
    }
}
