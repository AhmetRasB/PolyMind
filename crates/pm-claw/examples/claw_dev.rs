//! Serve the OpenClaw Control UI on top of a throw-away Polymind core.
//!
//!   cargo run -p pm-claw --example claw_dev -- [path/to/control-ui] [--port N]
//!
//! Defaults to `apps/claw-ui/dist/control-ui`. Prints the URL (with `#token=`); Ctrl+C stops it.
//! Data lives in a temp dir that is deleted on exit. Provider keys use the OS keychain.

use std::path::PathBuf;
use std::sync::Arc;

use pm_claw::{ClawConfig, ClawDeps, ClawEventHub, ClawPermissionGate, ClawServer};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{KeyringSecrets, Router};
use pm_types::*;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut static_dir = PathBuf::from("apps/claw-ui/dist/control-ui");
    let mut port = 0u16;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => port = args.next().and_then(|p| p.parse().ok()).unwrap_or(0),
            other => static_dir = PathBuf::from(other),
        }
    }
    if !static_dir.join("index.html").is_file() {
        anyhow::bail!("no index.html in {} (build the UI first)", static_dir.display());
    }

    let tmp = tempfile::tempdir()?;
    let store: Arc<dyn Store> = pm_store::SqliteStore::open(&tmp.path().join("polymind.db"))?;
    let hub = ClawEventHub::new();
    let gate = Arc::new(ClawPermissionGate::new());

    let router = Router::new(store.clone(), Arc::new(KeyringSecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await?;
    router.set_event_sink(hub.event_sink());
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let tools: Arc<dyn ToolRegistry> = Arc::new(CompositeTools(vec![Arc::new(pm_tools::builtin_tools(pm_tools::ToolsConfig::default())), mcp.clone()]));

    let cfg = EngineConfig {
        default_target: RouteTarget::Model { model: "pollinations/openai-fast".parse().map_err(anyhow::Error::msg)?, fallbacks: vec![] },
        checkpoints_enabled: false,
        ..Default::default()
    };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );

    let deps = ClawDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub };
    let server = ClawServer::new(
        deps,
        ClawConfig { static_dir: Some(static_dir), port, data_dir: Some(tmp.path().to_path_buf()), ..Default::default() },
    );
    server.start().await?;
    println!("Polymind claw dev server: {}", server.url_with_token());
    tokio::signal::ctrl_c().await?;
    server.stop().await;
    Ok(())
}
