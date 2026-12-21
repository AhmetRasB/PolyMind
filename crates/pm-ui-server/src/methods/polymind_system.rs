//! `polymind.system.openUrl`: open a web address in the user's browser. The desktop shell supplies the opener; in a
//! plain browser the answer is `{unsupported:true}` and the UI opens the link itself.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &["polymind.system.openUrl", "polymind.system.zoom", "polymind.update.check", "polymind.update.install"];

/// Only these schemes ever leave the app.
pub(crate) fn openable(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    (u.starts_with("https://") || u.starts_with("http://") || u.starts_with("mailto:")) && !u.contains(char::is_whitespace)
}

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    if method == "polymind.system.zoom" {
        let action = p_str(p, "action").unwrap_or("");
        if !["in", "out", "reset"].contains(&action) {
            return Some(Err(RpcError::invalid("action must be in, out or reset")));
        }
        return Some(match &ctx.deps.extras.url_opener {
            None => Ok(json!({ "unsupported": true })),
            Some(o) => o.zoom(action).map(|_| json!({ "ok": true })).map_err(RpcError::unavailable),
        });
    }
    if method == "polymind.update.check" || method == "polymind.update.install" {
        let Some(u) = &ctx.deps.extras.updater else { return Some(Ok(json!({ "unsupported": true }))) };
        return Some(if method == "polymind.update.check" {
            match u.check().await {
                Ok(i) => Ok(json!({ "current": i.current, "available": i.available.is_some(), "version": i.available, "notes": i.notes })),
                Err(e) => Err(RpcError::unavailable(e)),
            }
        } else {
            u.install().await.map(|_| json!({ "ok": true })).map_err(RpcError::unavailable)
        });
    }
    if method != "polymind.system.openUrl" {
        return None;
    }
    let Some(url) = p_str(p, "url") else { return Some(Err(RpcError::invalid("url required"))) };
    if !openable(url) {
        return Some(Err(RpcError::invalid("only http, https and mailto addresses can be opened")));
    }
    Some(match &ctx.deps.extras.url_opener {
        None => Ok(json!({ "unsupported": true })),
        Some(o) => match o.open_url(url.trim()) {
            Ok(()) => Ok(json!({ "opened": true })),
            Err(e) => Err(RpcError::unavailable(e)),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::openable;

    #[test]
    fn only_web_and_mail_addresses_open() {
        assert!(openable("https://github.com/login/device") && openable("http://example.com") && openable("mailto:a@b.c"));
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "ftp://x", "https://a b", "tel:123", "/relative", ""] {
            assert!(!openable(bad), "{bad}");
        }
    }
}
