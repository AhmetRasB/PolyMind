//! `polymind.github.*`: optional GitHub sign-in (Device Flow). See `crate::github`.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &["polymind.github.status", "polymind.github.login.start", "polymind.github.login.cancel", "polymind.github.logout"];

const EV_CHANGED: &str = "polymind.github.changed";

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    if !METHODS.contains(&method) {
        return None;
    }
    let r = answer(ctx, method, p).await;
    // The sign-in errors (`crate::github` words them in English) are read on the page: follow the UI language.
    if !crate::translate::prefers_turkish(ctx) {
        return Some(r);
    }
    Some(match r {
        Err(mut e) => {
            e.message = tr_message(&e.message);
            Err(e)
        }
        Ok(mut v) => {
            if let Some(s) = v.get("error").and_then(Value::as_str).map(tr_message) {
                v["error"] = json!(s);
            }
            Ok(v)
        }
    })
}

/// Turkish forms of the sign-in errors of `crate::github` (`{}` keeps the variable part).
const TR_MESSAGES: &[(&str, &str)] = &[
    ("GitHub sign-in is not available in this build", "GitHub ile giriş bu sürümde yok."),
    ("GitHub is not reachable: {}", "GitHub'a ulaşılamıyor: {}"),
    ("unexpected answer from GitHub: {}", "GitHub'dan beklenmeyen bir yanıt geldi: {}"),
    ("unexpected answer from GitHub", "GitHub'dan beklenmeyen bir yanıt geldi."),
    ("Device Flow is not enabled for the Polymind OAuth app on GitHub", "GitHub'daki Polymind OAuth uygulamasında Device Flow açık değil."),
    ("GitHub refused the request: {}", "GitHub isteği reddetti: {}"),
    ("Sign-in was cancelled on GitHub.", "Giriş GitHub'da iptal edildi."),
    ("The code expired. Start again.", "Kodun süresi doldu. Yeniden başlatın."),
    ("GitHub refused the sign-in: {}", "GitHub girişi reddetti: {}"),
    ("the keychain refused the token: {}", "Anahtar zinciri belirteci kaydetmedi: {}"),
    ("GitHub did not return a user", "GitHub bir kullanıcı döndürmedi."),
];

fn tr_message(msg: &str) -> String {
    super::feat_automation::tr_lookup(TR_MESSAGES, msg).unwrap_or_else(|| msg.to_string())
}

async fn answer(ctx: &Arc<UiCtx>, method: &str, _p: &Value) -> RpcResult {
    let Some(gh) = ctx.deps.extras.github.clone() else {
        return Err(RpcError::unavailable("GitHub sign-in is not available in this build"));
    };
    match method {
        "polymind.github.status" => Ok(gh.status().await),
        "polymind.github.login.start" => {
            let c = ctx.clone();
            match gh.start(move || c.emit_event(EV_CHANGED, json!({ "ts": now() }))).await {
                Ok(v) => {
                    ctx.emit_event(EV_CHANGED, json!({ "ts": now() }));
                    Ok(v)
                }
                Err(e) => Err(RpcError::unavailable(e)),
            }
        }
        "polymind.github.login.cancel" => {
            gh.cancel();
            ctx.emit_event(EV_CHANGED, json!({ "ts": now() }));
            Ok(json!({ "ok": true }))
        }
        _ => {
            gh.logout().await;
            ctx.emit_event(EV_CHANGED, json!({ "ts": now() }));
            Ok(json!({ "ok": true }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_errors_have_turkish_forms() {
        assert_eq!(tr_message("The code expired. Start again."), "Kodun süresi doldu. Yeniden başlatın.");
        assert_eq!(tr_message("GitHub refused the sign-in: bad_verification_code"), "GitHub girişi reddetti: bad_verification_code");
        assert_eq!(tr_message("unexpected answer from GitHub"), "GitHub'dan beklenmeyen bir yanıt geldi.");
        assert_eq!(tr_message("GitHub is not reachable: timed out"), "GitHub'a ulaşılamıyor: timed out");
        assert_eq!(tr_message("something else"), "something else");
    }
}
