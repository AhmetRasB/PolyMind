//! Application state and composition root.

use std::path::PathBuf;
use std::sync::Arc;

use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_gateway::{Gateway, HeadlessRunner};
use pm_mcp::McpManager;
use pm_media::MediaHub;
use pm_router::{KeyringSecrets, Router};
use pm_store::SqliteStore;
use pm_tools::{builtin_tools, GitCheckpointer, ToolsConfig};
use pm_types::*;
use tokio::sync::RwLock;

use crate::permission::UiPermissionGate;
use crate::settings::AppSettings;

pub struct AppState {
    pub store: Arc<SqliteStore>,
    pub router: Arc<Router>,
    pub mcp: Arc<McpManager>,
    pub engine: Arc<Engine>,
    pub media: Arc<MediaHub>,
    pub gateway: Arc<Gateway>,
    pub checkpointer: Arc<GitCheckpointer>,
    pub settings: RwLock<AppSettings>,
    pub permission: Arc<UiPermissionGate>,
    pub data_dir: PathBuf,
    pub events: EventSink,
}

/// Adapter so the gateway (channels, automations, HTTP) can run agent turns.
struct EngineRunner {
    engine: Arc<Engine>,
}

#[async_trait::async_trait]
impl HeadlessRunner for EngineRunner {
    async fn run(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
    ) -> PmResult<(String, String)> {
        self.engine.run_headless(prompt, target, agent_profile_id, cwd, session_id).await
    }

    async fn run_with_policy(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<(String, String)> {
        self.engine.run_headless_with(prompt, target, agent_profile_id, cwd, session_id, policy).await
    }
}

impl AppState {
    pub async fn build(data_dir: PathBuf, events: EventSink) -> PmResult<Arc<Self>> {
        std::fs::create_dir_all(&data_dir)?;
        let store = SqliteStore::open(&data_dir.join("polymind.db"))?;
        let store_dyn: Arc<dyn Store> = store.clone();
        let settings = AppSettings::load(store_dyn.as_ref()).await;

        let secrets: Arc<dyn SecretStore> = Arc::new(KeyringSecrets::new());
        let factory: Arc<dyn ProviderFactory> = Arc::new(pm_providers::DefaultProviderFactory);
        let router = Router::new(store_dyn.clone(), secrets.clone(), factory, Router::builtin_catalog()).await?;
        router.set_event_sink(events.clone());
        let router_dyn: Arc<dyn ModelRouter> = router.clone();

        let mcp = McpManager::new(store_dyn.clone(), events.clone()).await;
        let builtin: Arc<dyn ToolRegistry> = Arc::new(builtin_tools(ToolsConfig::default()));
        let mcp_tools: Arc<dyn ToolRegistry> = mcp.clone();
        let tools: Arc<dyn ToolRegistry> = Arc::new(CompositeTools(vec![builtin, mcp_tools]));

        let checkpointer = Arc::new(GitCheckpointer::new(data_dir.clone()));
        let permission = Arc::new(UiPermissionGate::new());

        let mut engine_cfg = settings.apply_to(EngineConfig::default());
        engine_cfg.extra_auto_approved = mcp.auto_approved_tool_names();
        let engine = Engine::new(
            EngineDeps {
                router: router_dyn.clone(),
                tools,
                store: store_dyn.clone(),
                checkpointer: Some(checkpointer.clone() as Arc<dyn Checkpointer>),
                permission: permission.clone() as Arc<dyn PermissionGate>,
                events: events.clone(),
            },
            engine_cfg,
        );

        let media_dir = settings
            .media_output_dir
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("media"));
        let _ = std::fs::create_dir_all(&media_dir);
        let media = MediaHub::new(store_dyn.clone(), secrets.clone(), media_dir, events.clone());

        let runner: Arc<dyn HeadlessRunner> = Arc::new(EngineRunner { engine: engine.clone() });
        let gateway = Gateway::new(router_dyn, store_dyn, secrets, events.clone(), runner);

        Ok(Arc::new(Self {
            store,
            router,
            mcp,
            engine,
            media,
            gateway,
            checkpointer,
            settings: RwLock::new(settings),
            permission,
            data_dir,
            events,
        }))
    }

    /// Background startup work: refresh models, start MCP servers, start the gateway.
    pub fn start_background(self: &Arc<Self>) {
        let s = self.clone();
        tauri::async_runtime::spawn(async move {
            s.mcp.start_all().await;
        });
        let s = self.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = s.gateway.init().await {
                tracing::warn!("gateway init failed: {e}");
            }
            let cfg = s.gateway.config().await;
            if cfg.enabled {
                if let Err(e) = s.gateway.start(cfg, Some(s.mcp_service())).await {
                    tracing::warn!("gateway start failed: {e}");
                }
            }
        });
    }

    /// Push the MCP servers' `autoApprove` tool names into the engine (call after MCP config changes).
    pub fn sync_mcp_approvals(&self) {
        let mut cfg = self.engine.config();
        cfg.extra_auto_approved = self.mcp.auto_approved_tool_names();
        self.engine.update_config(cfg);
    }

    pub fn mcp_service(&self) -> axum::Router {
        pm_mcp::polymind_mcp_service(self.router.clone())
    }

    pub async fn shutdown(&self) {
        self.permission.cancel_all();
        self.gateway.shutdown().await;
        self.mcp.shutdown().await;
    }
}
