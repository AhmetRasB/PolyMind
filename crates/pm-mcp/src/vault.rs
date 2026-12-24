//! Keeps MCP server secrets (env values and HTTP headers that look like credentials) in the OS keychain.
//!
//! The saved server list (SQLite kv `mcp/servers`) only holds the placeholder [`SENTINEL`] for those values; the real value
//! lives in the secret store under provider id `mcp:<server>` and label `env:<NAME>` / `header:<NAME>`. If the keychain
//! refuses a write the value stays in the saved list (nothing is lost, nothing crashes); if it cannot be read back (a
//! locked keychain at startup) the in-memory config keeps the sentinel, so the reference is never overwritten with an
//! empty value: every start of the server tries the keychain again ([`resolve_for_start`]) and, if it still fails, the
//! server is started with an empty value and reports its own auth error.

use std::sync::Arc;

use pm_types::{McpServerConfig, McpTransport, SecretStore};

pub(crate) const SENTINEL: &str = "@keychain";

fn provider(server: &str) -> String {
    format!("mcp:{server}")
}

/// Variables that carry credentials: by their name, or because the value is an address with a password. Plain settings
/// (paths, flags, log levels) stay readable in the saved list. A value that is kept in the keychain already counts.
fn env_is_secret(name: &str, value: &str) -> bool {
    let n = name.to_ascii_lowercase();
    // (this list may only grow: a stored reference must stay known)
    value == SENTINEL || crate::is_secret_name(name) || crate::mask_text(value) != value || crate::mask_setting(name, value) != value || ["key", "token", "secret", "password", "passwd", "credential", "auth", "bearer", "cookie", "session"].iter().any(|w| n.contains(w))
}

/// Every `(label, value)` that must be sealed. HTTP header values are always sealed.
fn secret_slots(cfg: &mut McpServerConfig) -> Vec<(String, &mut String)> {
    match &mut cfg.transport {
        McpTransport::Stdio { env, .. } => env.iter_mut().filter(|(k, v)| env_is_secret(k, v)).map(|(k, v)| (format!("env:{k}"), v)).collect(),
        McpTransport::StreamableHttp { headers, .. } | McpTransport::Sse { headers, .. } => {
            headers.iter_mut().map(|(k, v)| (format!("header:{k}"), v)).collect()
        }
    }
}

fn labels(cfg: &McpServerConfig) -> Vec<String> {
    let mut c = cfg.clone();
    secret_slots(&mut c).into_iter().map(|(l, _)| l).collect()
}

/// Copy of `cfg` safe to write to SQLite. Returns `(sealed copy, true if any value was moved to the keychain)`.
pub(crate) async fn seal(secrets: &Arc<dyn SecretStore>, cfg: &McpServerConfig) -> (McpServerConfig, bool) {
    let mut out = cfg.clone();
    let mut changed = false;
    let server = provider(&cfg.name);
    for (label, value) in secret_slots(&mut out) {
        if value.is_empty() || value.as_str() == SENTINEL {
            continue;
        }
        match secrets.set(&server, &label, value).await {
            Ok(()) => {
                *value = SENTINEL.to_string();
                changed = true;
            }
            Err(e) => tracing::warn!("mcp: keychain refused {server}/{label}, keeping it in the saved list: {e}"),
        }
    }
    (out, changed)
}

/// Replace every sentinel in `cfg` with the stored secret. A sentinel whose secret cannot be read stays in place.
pub(crate) async fn unseal(secrets: &Arc<dyn SecretStore>, cfg: &mut McpServerConfig) {
    let server = provider(&cfg.name);
    for (label, value) in secret_slots(cfg) {
        if value.as_str() != SENTINEL {
            continue;
        }
        match secrets.get(&server, &label).await {
            Some(v) => *value = v,
            None => tracing::warn!("mcp: no keychain entry for {server}/{label}"),
        }
    }
}

/// The config a server is actually started with: sentinels resolved from the keychain (retried on every start), and any
/// still unresolved ones emptied so the literal sentinel never reaches the server.
pub(crate) async fn resolve_for_start(secrets: Option<&Arc<dyn SecretStore>>, cfg: &mut McpServerConfig) {
    if let Some(sec) = secrets {
        unseal(sec, cfg).await;
    }
    for (_, value) in secret_slots(cfg) {
        if value.as_str() == SENTINEL {
            value.clear();
        }
    }
}

/// Blank out every credential value in `cfg` (for copies that leave the manager, such as status events). Empty values
/// stay empty so a listener can still tell "not set" from "set".
pub(crate) fn redact(cfg: &mut McpServerConfig) {
    for (_, value) in secret_slots(cfg) {
        if !value.is_empty() {
            *value = REDACTED.to_string();
        }
    }
    // an address or a command line may hold a password or a token too
    match &mut cfg.transport {
        McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } => *url = crate::mask_url(url),
        McpTransport::Stdio { command, args, .. } => {
            *args = crate::shown_args(command, args);
            *command = crate::mask_command(command);
        }
    }
}

pub(crate) const REDACTED: &str = "[redacted]";

/// Delete keychain entries of `old` that `new` no longer has (`new = None`: the server was removed).
pub(crate) async fn purge(secrets: &Arc<dyn SecretStore>, old: &McpServerConfig, new: Option<&McpServerConfig>) {
    let keep: Vec<String> = new.filter(|n| n.name == old.name).map(labels).unwrap_or_default();
    let server = provider(&old.name);
    for label in labels(old) {
        if !keep.contains(&label) {
            let _ = secrets.delete(&server, &label).await;
        }
    }
}
