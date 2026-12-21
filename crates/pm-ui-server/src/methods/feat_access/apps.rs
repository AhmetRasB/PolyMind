//! `polymind.apps.list`: everything connected to Polymind in one list, with its state and where to configure it.
//!
//! `state`: `ok` (connected / running), `idle` (on but not running right now), `off` (switched off), `error`,
//! `missing` (not installed). `route` is the UI page that configures the item.

use std::sync::Arc;
use std::time::Duration;

use pm_types::{AuthMethod, McpServerState};
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

fn item(id: String, kind: &str, name: String, state: &str, detail: Option<String>, route: &str, query: Option<&str>) -> Value {
    json!({ "id": id, "kind": kind, "name": name, "state": state, "detail": detail, "count": Value::Null, "route": route, "query": query })
}

/// Same with a count (tools of an MCP server, messages a channel answered, models a runtime serves).
fn counted(mut v: Value, n: usize) -> Value {
    v["count"] = json!(n);
    v
}

pub(super) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let ep = pm_local::Endpoints::default();
    let (mcp, providers, runtimes) = tokio::join!(
        ctx.deps.mcp.list(),
        ctx.deps.router.list_providers(),
        tokio::time::timeout(Duration::from_secs(8), pm_local::detect_runtimes(&ep)),
    );
    let mut items: Vec<Value> = vec![];

    for s in &mcp {
        let (state, detail) = match s.state {
            McpServerState::Running => ("ok", None),
            McpServerState::Starting => ("idle", None),
            McpServerState::Error => ("error", s.error.clone()),
            McpServerState::Disabled => ("off", None),
            McpServerState::Stopped => ("idle", None),
        };
        let it = item(format!("mcp:{}", s.config.name), "mcp", s.config.name.clone(), state, detail, "studio", Some("tab=tools"));
        items.push(if s.state == McpServerState::Running { counted(it, s.tools.len()) } else { it });
    }

    // Subscription CLIs (Claude Code, Codex...): detected one by one, all at once.
    let clis: Vec<_> = providers.iter().filter(|p| p.config.auth == AuthMethod::CliLogin).map(|p| p.config.clone()).collect();
    let probes = clis.into_iter().map(|c| async move {
        let cmd = c.cli_command.clone().unwrap_or_else(|| c.id.clone());
        let info = tokio::time::timeout(Duration::from_secs(8), pm_providers::detect_cli(&cmd, &cmd)).await.ok();
        (c, info)
    });
    for (c, info) in futures::future::join_all(probes).await {
        let (state, detail) = match &info {
            Some(i) if i.installed && i.logged_in == Some(false) => ("idle", i.version.clone()),
            Some(i) if i.installed => ("ok", i.version.clone()),
            _ => ("missing", None),
        };
        items.push(item(format!("cli:{}", c.id), "cli", c.display_name.clone(), state, detail, "accounts", None));
    }

    if let Some(gw) = &ctx.deps.gateway {
        for ch in gw.list_channels().await {
            let (state, detail) = if !ch.config.enabled {
                ("off", None)
            } else if let Some(e) = ch.error.clone().filter(|_| !ch.connected) {
                ("error", Some(e))
            } else if ch.connected {
                ("ok", None)
            } else {
                ("idle", None)
            };
            let kind = serde_json::to_value(ch.config.kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
            let mut it = item(format!("channel:{}", ch.config.id), "channel", ch.config.name.clone(), state, detail, "channels", None);
            it["sub"] = json!(kind);
            items.push(if ch.connected { counted(it, ch.messages_handled as usize) } else { it });
        }
        let cfg = gw.config().await;
        let st = gw.status().await;
        let (state, detail) = if st.running {
            ("ok", st.url.clone())
        } else if let Some(e) = st.error.clone() {
            ("error", Some(e))
        } else if cfg.enabled {
            ("idle", None)
        } else {
            ("off", None)
        };
        items.push(item("api".into(), "api", "Local API".into(), state, detail, "access", None));
    }

    if let Ok(list) = runtimes {
        for r in list {
            let state = if r.running {
                "ok"
            } else if r.installed {
                "idle"
            } else {
                "missing"
            };
            let it = item(format!("runtime:{}", r.id), "runtime", r.name.clone(), state, if r.running { None } else { r.version.clone() }, "local-models", None);
            items.push(if r.running { counted(it, r.model_count) } else { it });
        }
    }

    Ok(json!({ "ts": now(), "items": items }))
}
