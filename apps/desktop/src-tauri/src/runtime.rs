//! Composition root of the desktop shell: builds the Polymind core (same wiring as
//! `pm-ui-server/examples/ui_dev.rs`, but with a persistent data dir) and serves the OpenClaw-based UI
//! through the loopback `pm-ui-server` server.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer, FolderPicker};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_gateway::{Gateway, HeadlessRunner};
use pm_router::{KeyringSecrets, Router};
use pm_types::*;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

/// Port tried first so the webview origin (and with it the UI's localStorage) stays stable between runs.
const PREFERRED_PORT: u16 = 17890;
/// How many fixed ports after the preferred one are tried before a random one.
const FIXED_FALLBACKS: u16 = 9;

/// The preferred port, then the fixed fallbacks, in order.
fn fallback_ports() -> impl Iterator<Item = u16> {
    PREFERRED_PORT..=PREFERRED_PORT + FIXED_FALLBACKS
}

pub struct Core {
    pub server: Arc<UiServer>,
    pub remote: Arc<pm_remote::RemoteLink>,
    pub gateway: Arc<Gateway>,
    pub mcp: Arc<pm_mcp::McpManager>,
    pub gate: Arc<UiPermissionGate>,
}

/// Native folder dialog through `tauri-plugin-dialog`.
struct NativeFolderPicker {
    app: AppHandle,
}

#[async_trait::async_trait]
impl FolderPicker for NativeFolderPicker {
    async fn pick_folder(&self) -> Result<Option<PathBuf>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.app.dialog().file().set_title("Polymind").pick_folder(move |p| {
            let _ = tx.send(p);
        });
        match rx.await.map_err(|_| "dialog closed unexpectedly".to_string())? {
            None => Ok(None),
            Some(p) => p.into_path().map(Some).map_err(|e| e.to_string()),
        }
    }
}

/// Opens links in the system browser through `tauri-plugin-opener`.
struct NativeUrlOpener {
    app: AppHandle,
}

impl pm_ui_server::UrlOpener for NativeUrlOpener {
    fn open_url(&self, url: &str) -> Result<(), String> {
        use tauri_plugin_opener::OpenerExt;
        self.app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
    }

    fn zoom(&self, action: &str) -> Result<(), String> {
        crate::apply_zoom(&self.app, action);
        Ok(())
    }
}

/// In-app updates through `tauri-plugin-updater` (signed releases on GitHub).
struct NativeUpdater {
    app: AppHandle,
}

impl NativeUpdater {
    async fn find(&self) -> Result<Option<tauri_plugin_updater::Update>, String> {
        use tauri_plugin_updater::UpdaterExt;
        let app = self.app.clone();
        self.app
            .updater_builder()
            // Windows only: the plugin starts the installer and ends the process at once, so `RunEvent::Exit` never
            // comes. Stop channel bots, MCP servers and the relay link first, as a normal quit does (the plugin's own
            // default hook only did the window cleanup, which is kept).
            .on_before_exit(move || {
                app.cleanup_before_exit();
                shutdown_before_forced_exit(&app);
            })
            .build()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| e.to_string())
    }
}

#[async_trait::async_trait]
impl pm_ui_server::AppUpdater for NativeUpdater {
    fn current_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    async fn check(&self) -> Result<pm_ui_server::UpdateInfo, String> {
        let found = self.find().await?;
        Ok(pm_ui_server::UpdateInfo {
            current: self.current_version(),
            available: found.as_ref().map(|u| u.version.clone()),
            notes: found.and_then(|u| u.body),
        })
    }

    /// Downloads, verifies the minisign signature (the plugin refuses a bad one) and installs. Restarts only on `restart`.
    async fn install(&self, progress: pm_ui_server::UpdateProgressFn) -> Result<(), String> {
        let Some(update) = self.find().await? else { return Err("already up to date".into()) };
        let mut downloaded: u64 = 0;
        let on_chunk = progress.clone();
        update
            .download_and_install(
                move |chunk, total| {
                    downloaded += chunk as u64;
                    on_chunk(downloaded, total);
                },
                || {},
            )
            .await
            .map_err(|e| e.to_string())
    }

    /// Goes through the normal exit (`RunEvent::Exit` shuts the core down cleanly) and then relaunches. `restart()`
    /// would park the calling server task forever when called off the main thread, so the reply to the UI never
    /// went out and the shutdown waited on that request until its timeout.
    fn restart(&self) {
        self.app.request_restart()
    }
}

/// Runs from inside a server request (the update install), so the server itself is left alone: stopping it would wait
/// for that very request. Bounded, so a stuck MCP server cannot hold up the update.
fn shutdown_before_forced_exit(app: &AppHandle) {
    use tauri::Manager;
    let Some(core) = app.try_state::<Arc<Core>>().map(|c| c.inner().clone()) else { return };
    // A plain thread: this hook is called on a runtime worker, where blocking on the runtime would panic.
    let worker = std::thread::spawn(move || {
        tauri::async_runtime::block_on(async move {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), core.shutdown_services()).await;
        })
    });
    let _ = worker.join();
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

    /// The engine says itself whether the run was stopped, so the scheduler records a stopped automation as
    /// cancelled without matching sessions or titles.
    async fn run_outcome(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<pm_gateway::HeadlessRunOutcome> {
        let o = self.engine.run_headless_outcome(prompt, target, agent_profile_id, cwd, session_id, policy).await?;
        Ok(pm_gateway::HeadlessRunOutcome { session_id: o.session_id, text: o.text, cancelled: o.cancelled })
    }

    /// Same run, and the chat it uses is reported as soon as the run is registered, so Background runs can name a
    /// running automation before it ends.
    #[allow(clippy::too_many_arguments)] // mirrors the HeadlessRunner trait method
    async fn run_outcome_reporting(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
        on_session: pm_gateway::SessionReport,
    ) -> PmResult<pm_gateway::HeadlessRunOutcome> {
        let o = self.engine.run_headless_outcome_reporting(prompt, target, agent_profile_id, cwd, session_id, policy, on_session).await?;
        Ok(pm_gateway::HeadlessRunOutcome { session_id: o.session_id, text: o.text, cancelled: o.cancelled })
    }
}

/// Build the core and start the loopback server. `static_dir` must contain the built UI (`index.html`).
pub async fn start(app: AppHandle, data_dir: &Path, static_dir: PathBuf) -> anyhow::Result<Core> {
    if !static_dir.join("index.html").is_file() {
        anyhow::bail!("UI bundle not found: no index.html in {}", static_dir.display());
    }
    std::fs::create_dir_all(data_dir)?;

    let sqlite = pm_store::SqliteStore::open(&data_dir.join("polymind.db"))?;
    let store: Arc<dyn Store> = sqlite.clone();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let secrets: Arc<dyn SecretStore> = Arc::new(KeyringSecrets::new());

    let router = Router::new(store.clone(), secrets.clone(), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await?;
    router.set_event_sink(hub.event_sink());
    let mcp = pm_mcp::McpManager::with_secrets(store.clone(), hub.event_sink(), secrets.clone()).await;

    // Studio: media hub, knowledge library, generated documents.
    let media = pm_media::MediaHub::new(store.clone(), secrets.clone(), data_dir.join("media"), hub.event_sink());
    let knowledge = Arc::new(pm_knowledge::KnowledgeStore::open(data_dir.join("knowledge.db"))?);
    let artifacts_dir = data_dir.join("documents");
    let mut tool_sets: Vec<Arc<dyn ToolRegistry>> = vec![
        Arc::new(pm_tools::builtin_tools(pm_tools::ToolsConfig::default())),
        mcp.clone(),
        pm_ui_server::library_tools(knowledge.clone(), store.clone()),
        pm_ui_server::document_tools(artifacts_dir.clone()),
    ];
    let tools: Arc<dyn ToolRegistry> = Arc::new(CompositeTools(std::mem::take(&mut tool_sets)));

    let checkpointer: Arc<dyn Checkpointer> = Arc::new(pm_tools::GitCheckpointer::new(data_dir.join("checkpoints")));
    let cfg = EngineConfig {
        default_target: RouteTarget::Auto { tags: vec!["free".into()] },
        checkpoints_enabled: true,
        aliases: Router::default_aliases(),
        extra_auto_approved: mcp.auto_approved_tool_names(),
        ..Default::default()
    };
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: Some(checkpointer.clone()), permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );
    engine.set_home_dir(Some(data_dir.join("home")));
    // Token saver: originals of compacted tool output are mirrored to disk so `recover_output` still works after a restart.
    let mut compact_cfg = pm_compact::CompactConfig::free_tier();
    compact_cfg.persist_dir = Some(data_dir.join("compact").to_string_lossy().into_owned());
    engine.set_compaction(Some((pm_compact::Compactor::from_config(&compact_cfg), pm_compact::CompactSettings::default())));

    let runner: Arc<dyn HeadlessRunner> = Arc::new(EngineRunner { engine: engine.clone() });
    let gateway = Gateway::new(router.clone(), store.clone(), secrets.clone(), hub.event_sink(), runner);

    let extras = UiExtras {
        media: Some(media),
        knowledge: Some(knowledge),
        artifacts_dir: Some(artifacts_dir),
        checkpointer: Some(checkpointer),
        council: Some(Arc::new(pm_council::CouncilEnv::default())),
        council_history_dir: Some(data_dir.join("council-history")),
        url_opener: Some(Arc::new(NativeUrlOpener { app: app.clone() })),
        updater: Some(Arc::new(NativeUpdater { app: app.clone() })),
        folder_picker: Some(Arc::new(NativeFolderPicker { app })),
        github: Some(pm_ui_server::GithubLogin::new(secrets.clone(), store.clone())),
    };
    let deps = UiDeps { engine, router: router.clone(), store, mcp: mcp.clone(), gateway: Some(gateway.clone()), tools: Some(tools), gate: gate.clone(), hub, extras };

    let base = UiConfig { static_dir: Some(static_dir), data_dir: Some(data_dir.to_path_buf()), ..Default::default() };
    // The window's storage (language, text size, theme, setup state) belongs to its origin, so the port must stay
    // the same from run to run. When the preferred port is taken by another program, the next few fixed ports keep
    // the origin stable (the same fallback is picked every time); only when all of them are busy does a random port
    // (a fresh, empty storage) get used.
    let mut started = None;
    for port in fallback_ports() {
        let server = UiServer::new(deps.clone(), UiConfig { port, ..base.clone() });
        if server.start().await.is_ok() {
            if port != PREFERRED_PORT {
                tracing::warn!("port {PREFERRED_PORT} is busy; Polymind uses port {port}");
            }
            started = Some(server);
            break;
        }
    }
    let server = match started {
        Some(server) => server,
        None => {
            tracing::warn!("ports {PREFERRED_PORT}-{} are busy; using a random port (UI settings start empty)", PREFERRED_PORT + FIXED_FALLBACKS);
            let server = UiServer::new(deps, UiConfig { port: 0, ..base });
            server.start().await?;
            server
        }
    };

    let server = Arc::new(server);

    // Remote access: the desktop's outbound link to the relay. Nothing connects until the user signs in and switches it on.
    let remote = pm_remote::RemoteLink::start(sqlite, secrets.clone()).await;
    server.attach_remote(remote.clone());
    remote.attach_server(&server);
    remote.resume().await;

    // Background startup: MCP servers and the local gateway.
    let m = mcp.clone();
    tauri::async_runtime::spawn(async move { m.start_all().await });
    let (gw, r) = (gateway.clone(), router);
    tauri::async_runtime::spawn(async move {
        if let Err(e) = gw.init().await {
            tracing::warn!("gateway init failed: {e}");
        }
        let cfg = gw.config().await;
        if cfg.enabled {
            if let Err(e) = gw.start(cfg, Some(pm_mcp::polymind_mcp_service(r))).await {
                tracing::warn!("gateway start failed: {e}");
            }
        }
    });

    Ok(Core { server, remote, gateway, mcp, gate })
}

impl Core {
    /// Everything that talks to the outside or owns child processes: the relay link, pending approvals, channel bots
    /// and automations, MCP servers.
    pub async fn shutdown_services(&self) {
        self.remote.shutdown().await;
        self.gate.cancel_all();
        self.gateway.shutdown().await;
        self.mcp.shutdown().await;
    }

    pub async fn shutdown(&self) {
        self.shutdown_services().await;
        self.server.stop().await;
    }
}

#[cfg(test)]
mod port_tests {
    use super::{fallback_ports, FIXED_FALLBACKS, PREFERRED_PORT};

    #[test]
    fn preferred_port_first_then_the_same_fixed_fallbacks() {
        let ports: Vec<u16> = fallback_ports().collect();
        assert_eq!(ports.first(), Some(&PREFERRED_PORT));
        assert_eq!(ports.len(), usize::from(FIXED_FALLBACKS) + 1);
        assert!(ports.windows(2).all(|w| w[1] == w[0] + 1));
        assert_eq!(ports, fallback_ports().collect::<Vec<_>>());
    }
}
