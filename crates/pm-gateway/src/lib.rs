//! Polymind gateway: local OpenAI/Anthropic-compatible API server, messaging
//! channels (Telegram / Discord / Slack / webhook) and automations.

mod anthropic;
mod channels;
mod common;
mod folders;
mod http;
mod openai;
mod outbound;
mod routing;
mod sched;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_support;

use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_types::*;
use tokio::sync::{Notify, RwLock};
use tokio::task::JoinHandle;

/// `AgentEvent::Status` topic of the outcome of an automation with app notification delivery:
/// `{id, name, text, failed}` (`text` is the reason when `failed`).
pub const AUTOMATION_NOTICE: &str = "automation_notice";

pub use channels::{ChannelTest, PairingInfo};
pub use folders::{FolderLookup, FolderState};
pub use routing::{parse_single as parse_model_id, target_from as route_target_from};
pub use sched::{compute_next, in_active_hours, next_cron_in, parse_active_hours, validate_schedule};

/// Runs one agent turn headlessly (implemented by the desktop app on top of the engine).
#[async_trait]
pub trait HeadlessRunner: Send + Sync {
    /// Returns `(session_id, final_text)`.
    async fn run(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
    ) -> PmResult<(String, String)>;

    /// Like [`HeadlessRunner::run`] with the automation's permission profile (`Automation::permissions`).
    /// `None` = the restricted headless default (read inside the project only, no network). The default
    /// implementation ignores the profile and uses `run` (which must itself apply the restricted default).
    async fn run_with_policy(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<(String, String)> {
        let _ = policy;
        self.run(prompt, target, agent_profile_id, cwd, session_id).await
    }

    /// Like [`HeadlessRunner::run_with_policy`], and says whether the run was stopped before it finished (the
    /// engine's own outcome, `Engine::run_headless_outcome`). The default cannot tell and reports `cancelled: false`.
    async fn run_outcome(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<HeadlessRunOutcome> {
        let (session_id, text) = self.run_with_policy(prompt, target, agent_profile_id, cwd, session_id, policy).await?;
        Ok(HeadlessRunOutcome { session_id, text, cancelled: false })
    }

    /// Like [`HeadlessRunner::run_outcome`], and calls `on_session` with the run's chat id as soon as the run is
    /// registered (`Engine::run_headless_outcome_reporting`), before the answer. The scheduler uses it to tell which
    /// windowless run belongs to which automation. The default can only report the chat once the run has ended.
    #[allow(clippy::too_many_arguments)]
    async fn run_outcome_reporting(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
        on_session: SessionReport,
    ) -> PmResult<HeadlessRunOutcome> {
        let out = self.run_outcome(prompt, target, agent_profile_id, cwd, session_id, policy).await?;
        on_session(&out.session_id);
        Ok(out)
    }
}

/// Called once with the chat id of a headless run ([`HeadlessRunner::run_outcome_reporting`]).
pub type SessionReport = Box<dyn FnOnce(&str) + Send>;

/// What one headless run produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadlessRunOutcome {
    pub session_id: String,
    /// The final answer (a partial one when `cancelled`).
    pub text: String,
    /// The run was stopped before it finished.
    pub cancelled: bool,
}

struct ServerHandle {
    cancel: CancellationToken,
    task: JoinHandle<()>,
    url: String,
}

pub struct Gateway {
    pub(crate) router: Arc<dyn ModelRouter>,
    pub(crate) store: Arc<dyn Store>,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) events: EventSink,
    pub(crate) runner: Arc<dyn HeadlessRunner>,
    pub(crate) http: reqwest::Client,
    /// Client of outgoing webhooks: public addresses only, checked when sending (S2-173, outbound.rs).
    pub(crate) webhook_http: Mutex<reqwest::Client>,
    pub(crate) cfg: RwLock<GatewayConfig>,
    extra: Mutex<Option<axum::Router>>,
    server: tokio::sync::Mutex<Option<ServerHandle>>,
    last_error: Mutex<Option<String>>,
    pub(crate) requests: AtomicU64,
    pub(crate) channels: Mutex<std::collections::HashMap<String, Arc<channels::ChanCtx>>>,
    pub(crate) automations: Mutex<BTreeMap<String, Automation>>,
    pub(crate) sched_notify: Notify,
    sched: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
    pub(crate) running_auto: Mutex<HashSet<String>>,
    /// When each currently running automation started (unix ms).
    pub(crate) auto_started: Mutex<std::collections::HashMap<String, i64>>,
    /// The chat each currently running automation works in, once the runner reported it.
    pub(crate) auto_sessions: Arc<Mutex<std::collections::HashMap<String, String>>>,
    /// Serialises automation map changes with their store writes, so the saved row always matches the latest
    /// in-memory state (a run finishing while the user saves or deletes cannot write back an older copy).
    pub(crate) auto_persist: tokio::sync::Mutex<()>,
    pub(crate) folders: folders::Folders,
}

const CFG_KEY: &str = "gateway/config";

impl Gateway {
    /// Send one outgoing webhook (JSON body) to a public address; a private one is refused, also when a public name
    /// resolves to it at send time.
    pub(crate) async fn post_webhook(&self, url: &str, body: &serde_json::Value) -> PmResult<()> {
        outbound::check_url(url)?;
        let client = self.webhook_http.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let resp = client.post(url).timeout(Duration::from_secs(20)).json(body).send().await.map_err(outbound::send_error)?;
        if !resp.status().is_success() {
            return Err(PmError::Other(format!("webhook returned {}", resp.status())));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_webhook_lookup(&self, lookup: Arc<dyn outbound::Lookup>) {
        *self.webhook_http.lock().unwrap() = outbound::webhook_client(lookup);
    }
}
/// The API keys of the local server live in the secret store (OS keychain), not in the SQLite config row.
const KEYS_PROVIDER: &str = "gateway";
const KEYS_LABEL: &str = "api-keys";

impl Gateway {
    pub fn new(
        router: Arc<dyn ModelRouter>,
        store: Arc<dyn Store>,
        secrets: Arc<dyn SecretStore>,
        events: EventSink,
        runner: Arc<dyn HeadlessRunner>,
    ) -> Arc<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .user_agent("polymind-gateway")
            .build()
            .unwrap_or_default();
        Arc::new(Self {
            router,
            store,
            secrets,
            events,
            runner,
            http,
            webhook_http: Mutex::new(outbound::webhook_client(Arc::new(outbound::SystemLookup))),
            cfg: RwLock::new(GatewayConfig::default()),
            extra: Mutex::new(None),
            server: tokio::sync::Mutex::new(None),
            last_error: Mutex::new(None),
            requests: AtomicU64::new(0),
            channels: Mutex::new(Default::default()),
            automations: Mutex::new(BTreeMap::new()),
            sched_notify: Notify::new(),
            sched: Mutex::new(None),
            running_auto: Mutex::new(HashSet::new()),
            auto_started: Mutex::new(Default::default()),
            auto_sessions: Arc::new(Mutex::new(Default::default())),
            auto_persist: tokio::sync::Mutex::new(()),
            folders: Default::default(),
        })
    }

    /// Load channels + automations from the store, start enabled channels and the scheduler.
    pub async fn init(self: &Arc<Self>) -> PmResult<()> {
        if let Some(v) = self.store.kv_get(CFG_KEY).await? {
            if let Ok(mut c) = serde_json::from_value::<GatewayConfig>(v) {
                if c.api_keys.is_empty() {
                    // the normal case: keys are in the keychain
                    if let Some(j) = self.secrets.get(KEYS_PROVIDER, KEYS_LABEL).await {
                        c.api_keys = serde_json::from_str(&j).unwrap_or_default();
                    }
                } else {
                    // older config (or a keychain that refused the write): move the keys now, keep them if that fails
                    let _ = self.persist_cfg(&c).await;
                }
                *self.cfg.write().await = c;
            }
        }
        self.load_channels().await?;
        self.load_automations().await?;
        self.start_scheduler();
        Ok(())
    }

    /// Write the config row; the API keys go to the secret store. If that fails the keys stay in the row, so they are never lost.
    async fn persist_cfg(&self, cfg: &GatewayConfig) -> PmResult<()> {
        let mut row = cfg.clone();
        if cfg.api_keys.is_empty() {
            let _ = self.secrets.delete(KEYS_PROVIDER, KEYS_LABEL).await;
        } else {
            let json = serde_json::to_string(&cfg.api_keys)?;
            match self.secrets.set(KEYS_PROVIDER, KEYS_LABEL, &json).await {
                Ok(()) => row.api_keys.clear(),
                Err(e) => tracing::warn!("gateway: keychain refused the API keys, keeping them in the saved config: {e}"),
            }
        }
        self.store.kv_set(CFG_KEY, &serde_json::to_value(&row)?).await
    }

    /// (Re)bind the HTTP server and persist the config.
    pub async fn start(self: &Arc<Self>, cfg: GatewayConfig, extra: Option<axum::Router>) -> PmResult<GatewayStatus> {
        self.persist_cfg(&cfg).await?;
        *self.cfg.write().await = cfg.clone();
        if let Some(e) = extra {
            *self.extra.lock().unwrap() = Some(e);
        }
        self.stop().await;
        if !cfg.enabled {
            return Ok(self.status().await);
        }
        let addr = format!("{}:{}", cfg.host, cfg.port);
        let listener = match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => l,
            Err(e) => {
                let msg = format!("cannot bind {addr}: {e}");
                *self.last_error.lock().unwrap() = Some(msg.clone());
                return Err(PmError::Other(msg));
            }
        };
        let local = listener.local_addr().map_err(PmError::Io)?;
        *self.last_error.lock().unwrap() = None;
        let extra = self.extra.lock().unwrap().clone().filter(|_| cfg.mcp_server);
        let app = http::build_app(self.clone(), extra);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        let me = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            let res = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move { c2.cancelled().await })
                .await;
            if let Err(e) = res {
                if let Some(gw) = me.upgrade() {
                    *gw.last_error.lock().unwrap() = Some(format!("server stopped: {e}"));
                }
            }
        });
        let url = format!("http://{local}");
        *self.server.lock().await = Some(ServerHandle { cancel, task, url });
        Ok(self.status().await)
    }

    pub async fn stop(&self) {
        let h = self.server.lock().await.take();
        if let Some(h) = h {
            h.cancel.cancel();
            let mut task = h.task;
            if tokio::time::timeout(Duration::from_secs(3), &mut task).await.is_err() {
                task.abort();
            }
        }
    }

    pub async fn status(&self) -> GatewayStatus {
        let guard = self.server.lock().await;
        GatewayStatus {
            running: guard.is_some(),
            url: guard.as_ref().map(|h| h.url.clone()),
            requests_served: self.requests.load(Ordering::Relaxed),
            error: self.last_error.lock().unwrap().clone(),
        }
    }

    pub async fn config(&self) -> GatewayConfig {
        self.cfg.read().await.clone()
    }

    /// Replace the API keys of the local API and save them (keychain), without restarting the server: the
    /// request guard reads the keys on every call, so open connections keep working. POLYMIND: access
    pub async fn set_api_keys(&self, keys: Vec<String>) -> PmResult<()> {
        let mut cfg = self.cfg.read().await.clone();
        cfg.api_keys = keys;
        self.persist_cfg(&cfg).await?;
        *self.cfg.write().await = cfg;
        Ok(())
    }

    // ------------------------------------------------------ channels ----

    pub async fn list_channels(&self) -> Vec<ChannelStatus> {
        let ctxs: Vec<_> = self.channels.lock().unwrap().values().cloned().collect();
        let mut v: Vec<ChannelStatus> = ctxs.iter().map(|c| c.status()).collect();
        v.sort_by(|a, b| a.config.name.cmp(&b.config.name).then(a.config.id.cmp(&b.config.id)));
        v
    }

    pub async fn save_channel(self: &Arc<Self>, cfg: ChannelConfig, secret: Option<String>) -> PmResult<ChannelStatus> {
        self.save_channel_impl(cfg, secret).await
    }

    pub async fn delete_channel(&self, id: &str) -> PmResult<()> {
        self.delete_channel_impl(id).await
    }

    pub async fn approve_pairing(&self, channel_id: &str, code: &str) -> PmResult<()> {
        self.approve_pairing_impl(channel_id, code).await
    }

    /// Whether a folder is there, with a time limit.
    pub async fn folder_state(&self, dir: &std::path::Path) -> FolderState {
        self.folders.state(dir).await
    }

    /// For tests: another way to look folders up, and its time limit.
    #[doc(hidden)]
    pub fn set_folder_lookup(&self, look: FolderLookup, limit: Duration) {
        self.folders.set(look, limit);
    }

    // --------------------------------------------------- automations ----

    pub async fn list_automations(&self) -> Vec<Automation> {
        self.automations.lock().unwrap().values().cloned().collect()
    }

    pub async fn save_automation(self: &Arc<Self>, a: Automation) -> PmResult<Automation> {
        self.save_automation_impl(a).await
    }

    pub async fn delete_automation(&self, id: &str) -> PmResult<()> {
        self.delete_automation_impl(id).await
    }

    pub async fn run_automation_now(self: &Arc<Self>, id: &str) -> PmResult<String> {
        let a = self
            .automations
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| PmError::NotFound(format!("automation {id}")))?;
        self.run_automation(a, None, true).await
    }

    /// Stop everything: HTTP server, scheduler and channel tasks.
    pub async fn shutdown(&self) {
        self.stop().await;
        if let Some((c, t)) = self.sched.lock().unwrap().take() {
            c.cancel();
            t.abort();
        }
        let ctxs: Vec<_> = self.channels.lock().unwrap().drain().map(|(_, c)| c).collect();
        for c in ctxs {
            c.stop();
        }
    }

    // -------------------------------------------------------- internal ----

    pub(crate) fn set_sched(&self, v: Option<(CancellationToken, JoinHandle<()>)>) {
        if let Some((c, t)) = std::mem::replace(&mut *self.sched.lock().unwrap(), v) {
            c.cancel();
            t.abort();
        }
    }

    pub(crate) fn has_sched(&self) -> bool {
        self.sched.lock().unwrap().is_some()
    }
}
