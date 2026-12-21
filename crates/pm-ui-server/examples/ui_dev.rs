//! Serve the OpenClaw Control UI on top of a throw-away Polymind core.
//!
//!   cargo run -p pm-ui-server --example ui_dev -- [path/to/control-ui] [--port N]
//!
//! Defaults to `apps/ui/dist/control-ui`. Prints the URL (with `#token=`); Ctrl+C stops it.
//! Data lives in a temp dir that is deleted on exit. Provider keys use the OS keychain.

use std::path::PathBuf;
use std::sync::Arc;

use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{KeyringSecrets, Router};
use pm_types::*;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"))).try_init();
    let mut static_dir = PathBuf::from("apps/ui/dist/control-ui");
    let mut port = 0u16;
    let mut seed_from: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            // copy of an existing data dir (providers, key metadata, sessions): the original is never touched
            "--seed-from" => seed_from = args.next().map(PathBuf::from),
            "--port" => port = args.next().and_then(|p| p.parse().ok()).unwrap_or(0),
            other => static_dir = PathBuf::from(other),
        }
    }
    if !static_dir.join("index.html").is_file() {
        anyhow::bail!("no index.html in {} (build the UI first)", static_dir.display());
    }

    let tmp = tempfile::tempdir()?;
    if let Some(src) = &seed_from {
        for name in ["polymind.db", "polymind.db-wal", "polymind.db-shm"] {
            let from = src.join(name);
            if from.is_file() {
                std::fs::copy(&from, tmp.path().join(name))?;
            }
        }
    }
    let store: Arc<dyn Store> = pm_store::SqliteStore::open(&tmp.path().join("polymind.db"))?;
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());

    let router = Router::new(store.clone(), Arc::new(KeyringSecrets::new()), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await?;
    router.set_event_sink(hub.event_sink());
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    // POLYMIND: studio (media hub, knowledge library, documents folder)
    let media = pm_media::MediaHub::new(store.clone(), Arc::new(KeyringSecrets::new()), tmp.path().join("media"), hub.event_sink());
    let knowledge = Arc::new(pm_knowledge::KnowledgeStore::open(tmp.path().join("knowledge.db"))?);
    let artifacts_dir = tmp.path().join("documents");
    let studio_tools: Vec<Arc<dyn ToolRegistry>> = vec![pm_ui_server::library_tools(knowledge.clone(), store.clone()), pm_ui_server::document_tools(artifacts_dir.clone())];
    let mut tool_sets: Vec<Arc<dyn ToolRegistry>> = vec![Arc::new(pm_tools::builtin_tools(pm_tools::ToolsConfig::default())), mcp.clone()];
    tool_sets.extend(studio_tools);
    let tools: Arc<dyn ToolRegistry> = Arc::new(CompositeTools(tool_sets));

    let cfg = EngineConfig {
        default_target: RouteTarget::Auto { tags: vec!["free".into()] },
        checkpoints_enabled: true, // POLYMIND: coding (shadow-git checkpoints)
        aliases: Router::default_aliases(), // POLYMIND: coding (@mentions)
        ..Default::default()
    };
    let checkpointer: Arc<dyn Checkpointer> = Arc::new(pm_tools::GitCheckpointer::new(tmp.path().join("checkpoints"))); // POLYMIND: coding
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: Some(checkpointer.clone()), permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );

    engine.set_home_dir(Some(tmp.path().join("home"))); // POLYMIND: skills (throw-away ~/.polymind: plugins, skills, state)
    engine.set_compaction(Some((pm_compact::Compactor::from_config(&pm_compact::CompactConfig::free_tier()), pm_compact::CompactSettings::default()))); // POLYMIND: compact
    let mut extras = pm_ui_server::UiExtras::default();
    extras.github = Some(pm_ui_server::GithubLogin::new(Arc::new(KeyringSecrets::new()), store.clone()));
    extras.media = Some(media); // POLYMIND: studio
    extras.knowledge = Some(knowledge); // POLYMIND: studio
    extras.artifacts_dir = Some(artifacts_dir); // POLYMIND: studio
    extras.checkpointer = Some(checkpointer); // POLYMIND: coding
    extras.council = Some(Arc::new(pm_council::CouncilEnv::default())); // POLYMIND: council (runner is completed by the adapter)
    extras.council_history_dir = Some(tmp.path().join("council-history")); // POLYMIND: council
    let deps = UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras };
    let server = UiServer::new(
        deps,
        UiConfig { static_dir: Some(static_dir), port, data_dir: Some(tmp.path().to_path_buf()), ..Default::default() },
    );
    server.start().await?;
    println!("Polymind UI dev server: {}", server.url_with_token());
    tokio::signal::ctrl_c().await?;
    server.stop().await;
    Ok(())
}
