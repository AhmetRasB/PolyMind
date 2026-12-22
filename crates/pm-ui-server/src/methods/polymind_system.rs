//! `polymind.system.openUrl`: open a web address in the user's browser. The desktop shell supplies the opener; in a
//! plain browser the answer is `{unsupported:true}` and the UI opens the link itself.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "polymind.system.openUrl",
    "polymind.system.zoom",
    "polymind.update.status",
    "polymind.update.check",
    "polymind.update.install",
    "polymind.update.restart",
    "polymind.update.skip",
    "polymind.update.snooze",
    "polymind.update.setAuto",
    "polymind.update.ackUpdated",
];

/// Browsers and mail apps cut longer addresses anyway; a bigger one is a runaway client, not a link.
const URL_MAX: usize = 8192;

/// Only these schemes ever leave the app.
pub(crate) fn openable(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    if u.len() > URL_MAX {
        return false;
    }
    let rest = ["https://", "http://", "mailto:"].iter().find_map(|s| u.strip_prefix(s));
    rest.is_some_and(|r| !r.is_empty()) && !u.contains(|c: char| c.is_whitespace() || c.is_control())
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
    if method.starts_with("polymind.update.") {
        let Some(u) = ctx.deps.extras.updater.clone() else { return Some(Ok(json!({ "unsupported": true }))) };
        return Some(update::dispatch(ctx, &u, method, p).await);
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

pub(crate) mod update;

#[cfg(test)]
mod tests {
    use super::openable;

    #[test]
    fn only_web_and_mail_addresses_open() {
        assert!(openable("https://github.com/login/device") && openable("http://example.com") && openable("mailto:a@b.c"));
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "ftp://x", "https://a b", "tel:123", "/relative", "", "https://a\u{0}b", "mailto:"] {
            assert!(!openable(bad), "{bad}");
        }
        assert!(openable("  HTTPS://Example.com/ödev  "), "case and surrounding spaces do not matter; unicode paths open");
        assert!(!openable(&format!("https://x.y/{}", "a".repeat(8200))), "oversized");
        assert!(!openable("https://a\u{2028}b"), "unicode line separator");
    }
}
