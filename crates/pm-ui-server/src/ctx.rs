//! Shared server context: dependencies, configuration, derived state and the helpers every method uses.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use pm_engine::Engine;
use pm_gateway::Gateway;
use pm_mcp::McpManager;
use pm_router::Router;
use pm_types::*;
use serde_json::{json, Value};

use crate::convert::*;
use crate::gate::UiPermissionGate;
use crate::hub::{UiEventHub, OutFrame};
use crate::remote::{Confirmation, NullRemote, RemoteControl};
use crate::translate::{ApprovalInfo, RunState, SeqCache, SessionStatus};
use crate::wire::{now, RpcError};

pub const KV_MAIN: &str = "oc/main-session/";
pub const KV_EPOCH: &str = "oc/epoch/";
pub const KV_UNREAD: &str = "oc/unread/";
pub const KV_PREFS: &str = "oc/prefs/";
pub const KV_GROUPS: &str = "oc/groups";
pub const KV_SETTINGS: &str = "app/settings";

/// Everything the adapter needs from the rest of Polymind.
#[derive(Clone)]
pub struct UiDeps {
    pub engine: Arc<Engine>,
    pub router: Arc<Router>,
    pub store: Arc<dyn Store>,
    pub mcp: Arc<McpManager>,
    /// Optional: only used for channel health.
    pub gateway: Option<Arc<Gateway>>,
    /// Optional full tool registry (built-ins + MCP). Defaults to the MCP manager's tools.
    pub tools: Option<Arc<dyn ToolRegistry>>,
    /// The permission bridge. Pass `gate.clone() as Arc<dyn PermissionGate>` to the engine as well.
    pub gate: Arc<UiPermissionGate>,
    /// Feed it every `AgentEvent` (see [`UiEventHub::event_sink`]).
    pub hub: UiEventHub,
    /// Polymind-only services behind the `polymind.*` methods (all optional).
    pub extras: UiExtras,
}

/// Polymind features that have no OpenClaw counterpart. Each is optional: a missing service
/// makes its `polymind.*` methods answer "unavailable" instead of failing the connection.
#[derive(Clone, Default)]
pub struct UiExtras {
    /// AgentCouncil port (`polymind.council.*`).
    pub council: Option<Arc<pm_council::CouncilEnv>>,
    /// Where council session reports are written.
    pub council_history_dir: Option<PathBuf>,
    /// Media studio (`polymind.media.*`).
    pub media: Option<Arc<pm_media::MediaHub>>,
    /// Memory + knowledge library (`polymind.memory.*`, `polymind.knowledge.*`).
    pub knowledge: Option<Arc<pm_knowledge::KnowledgeStore>>,
    /// Output folder for generated documents (`polymind.artifacts.*`).
    pub artifacts_dir: Option<PathBuf>,
    /// Shadow-git checkpoints (`polymind.checkpoints.*`).
    pub checkpointer: Option<Arc<dyn Checkpointer>>,
    /// Native folder dialog supplied by the desktop shell (`polymind.projects.pickFolder`). // POLYMIND: coding
    pub folder_picker: Option<Arc<dyn FolderPicker>>,
    /// Optional GitHub sign-in (`polymind.github.*`).
    pub github: Option<Arc<crate::github::GithubLogin>>,
    /// Opens web addresses in the user's browser (`polymind.system.openUrl`), supplied by the desktop shell.
    pub url_opener: Option<Arc<dyn UrlOpener>>,
    /// In-app updates (`polymind.update.*`), supplied by the desktop shell.
    pub updater: Option<Arc<dyn AppUpdater>>,
}

/// What an update check found.
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current: String,
    /// `None` = already up to date.
    pub available: Option<String>,
    pub notes: Option<String>,
}

/// Checks for and installs new versions of the app, implemented by the host (the Tauri shell).
#[async_trait::async_trait]
pub trait AppUpdater: Send + Sync {
    /// Version of the running app.
    fn current_version(&self) -> String;
    async fn check(&self) -> Result<UpdateInfo, String>;
    /// Downloads, verifies the signature and installs the new version, reporting `(downloaded bytes, total bytes)` as the
    /// download goes. Does not restart: see [`AppUpdater::restart`].
    async fn install(&self, progress: UpdateProgressFn) -> Result<(), String>;
    /// Restarts the app into the version that [`AppUpdater::install`] put in place.
    fn restart(&self);
}

/// Download progress callback: `(downloaded bytes, total bytes when known)`.
pub type UpdateProgressFn = Arc<dyn Fn(u64, Option<u64>) + Send + Sync>;

/// Opens a web address in the system browser, implemented by the host (the Tauri shell).
pub trait UrlOpener: Send + Sync {
    fn open_url(&self, url: &str) -> Result<(), String>;
    /// Page zoom of the window: "in", "out" or "reset". Hosts without zoom keep the default.
    fn zoom(&self, _action: &str) -> Result<(), String> {
        Err("zoom is not supported here".into())
    }
}

/// Native "choose a folder" dialog, implemented by the host (the Tauri shell).
#[async_trait::async_trait]
pub trait FolderPicker: Send + Sync {
    /// `Ok(Some(path))` = chosen, `Ok(None)` = the user cancelled.
    async fn pick_folder(&self) -> Result<Option<PathBuf>, String>;
}

#[derive(Debug, Clone)]
pub struct UiConfig {
    /// Loopback address to bind (non-loopback addresses are rejected).
    pub bind: std::net::IpAddr,
    /// 0 = pick a free port.
    pub port: u16,
    /// Built UI (`index.html` + assets). `None` = serve only the WebSocket and the bootstrap JSON.
    pub static_dir: Option<PathBuf>,
    /// Fixed auth token (persist it in the keychain); `None` = random per start.
    pub token: Option<String>,
    pub assistant_name: String,
    pub server_version: String,
    /// Shown as `stateDir` / used for the `configPath` display.
    pub data_dir: Option<PathBuf>,
    /// Extra browser origins allowed to open the WebSocket (e.g. a Vite dev server).
    pub allowed_origins: Vec<String>,
    pub tick_interval_ms: u64,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            static_dir: None,
            token: None,
            assistant_name: "Polymind".into(),
            server_version: env!("CARGO_PKG_VERSION").into(),
            data_dir: None,
            allowed_origins: vec![],
            tick_interval_ms: 30_000,
        }
    }
}

pub(crate) struct QueuedSend {
    pub run_id: String,
    pub args: pm_engine::SendArgs,
    pub text: String,
    /// Temp folders holding this message's file attachments (removed once the engine read them).
    pub temp_dirs: Vec<PathBuf>,
    /// When it was queued (shown next to the waiting message).
    pub queued_at: i64,
}

/// Shared by the HTTP server, every connection and the event translator.
pub struct UiCtx {
    pub deps: UiDeps,
    pub cfg: UiConfig,
    pub token: String,
    pub started: Instant,
    pub boot_id: String,
    pub(crate) addr: Mutex<Option<SocketAddr>>,
    pub(crate) mains: RwLock<HashMap<String, String>>,
    pub(crate) epochs: RwLock<HashMap<String, u64>>,
    pub(crate) unread: RwLock<HashSet<String>>,
    pub(crate) runs: Mutex<HashMap<String, RunState>>,
    pub(crate) status: Mutex<HashMap<String, SessionStatus>>,
    /// Runs given to the engine and not seen in its events yet, by chat: (engine run id, the client's id for it).
    pub(crate) pending: Mutex<HashMap<String, VecDeque<(String, String)>>>,
    /// user message id -> `chat.send` idempotency key, so history rows match the optimistic bubble after a reload
    pub(crate) user_idem: Mutex<HashMap<String, String>>,
    pub(crate) queue: Mutex<HashMap<String, VecDeque<QueuedSend>>>,
    /// One `chat.send` at a time per session (session id -> lock), so two quick sends never both start a run.
    pub(crate) send_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// `(session id, idempotency key)` of `chat.send` calls being handled right now (claimed before the first await).
    pub(crate) sending: Mutex<HashSet<(String, String)>>,
    /// Sessions whose finished run is still being reported (its last events are on their way).
    pub(crate) finishing: Mutex<Vec<String>>,
    pub(crate) holds: Mutex<HashMap<String, Vec<OutFrame>>>,
    /// `(session id, idempotency key)` of runs that ended well.
    pub(crate) done_keys: Mutex<VecDeque<(String, String)>>,
    pub(crate) seq: Mutex<HashMap<String, SeqCache>>,
    pub(crate) approvals: Mutex<HashMap<String, ApprovalInfo>>,
    pub(crate) main_lock: tokio::sync::Mutex<()>,
    pub(crate) pref_lock: tokio::sync::Mutex<()>,
    pub(crate) config_lock: tokio::sync::Mutex<()>,
    pub(crate) conns: std::sync::atomic::AtomicUsize,
    /// Local sockets that have not proved the token yet.
    pub(crate) pre_auth: crate::conn::PreAuthSlots,
    /// Resolved approvals, newest first (the `approval.history` answer). The "Always allow" grants they minted are
    /// kept by the engine and its store.
    pub(crate) approval_log: Mutex<VecDeque<Value>>,
    /// Remote access service (`NullRemote` until `UiServer::attach_remote`).
    pub(crate) remote: RwLock<Arc<dyn RemoteControl>>,
    /// Dangerous approvals a phone wants to allow, waiting for the user at the computer (approval id -> confirmation).
    pub(crate) confirmations: Mutex<HashMap<String, Confirmation>>,
    /// How long a desktop confirmation waits before it is denied (default 2 minutes).
    pub(crate) confirm_timeout_ms: std::sync::atomic::AtomicU64,
    /// Open sessions of paired phones (separate from `conns`, which counts local windows).
    pub(crate) remote_conns: std::sync::atomic::AtomicUsize,
    /// `true` while `UiServer::stop` runs and after it: open connections (windows and phones) close, new ones are refused.
    pub(crate) closing: tokio::sync::watch::Sender<bool>,
}

pub(crate) fn lk<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Title the pinned Main session is created with (stored once, so it is shown in each window's language instead).
const MAIN_TITLE: &str = "Main";

/// "Main" in the user's language.
pub(crate) fn main_title(turkish: bool) -> &'static str {
    if turkish { "Ana oturum" } else { MAIN_TITLE }
}

/// What a chat without a name is called, in English and Turkish.
const UNNAMED: [&str; 2] = ["New chat", "Yeni sohbet"];
/// What a fork and a `/newtask` add to the name of the chat they come from: "(fork 2)", "(devamı)".
const COPY_MARKS: [[&str; 2]; 2] = [["fork", "çatal"], ["continued", "devamı"]];

/// The name the program gave a chat nobody has named ("New chat", "New chat (fork 2)", "Yeni sohbet (devamı)"), in the
/// language of the window: it is stored in the language of the window that made the chat. `None` for a title that is
/// not such a name, or reads the same in that language. What counts as one is decided as in pm-engine `title.rs`:
/// "Yeni sohbet" without a mark behind it is a name somebody typed.
pub(crate) fn seeded_title(title: &str, turkish: bool) -> Option<String> {
    let lang = usize::from(turkish);
    let mut base = title;
    let mut marks = Vec::new();
    while let Some((of, mark)) = base.strip_suffix(')').and_then(|t| t.rsplit_once(" (")) {
        let (word, number) = match mark.split_once(' ') {
            Some((w, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => (w, Some(n)),
            Some(_) => return None,
            None => (mark, None),
        };
        let names = COPY_MARKS.iter().find(|m| m.contains(&word))?;
        marks.push(number.map_or_else(|| format!(" ({})", names[lang]), |n| format!(" ({} {n})", names[lang])));
        base = of;
    }
    if base != UNNAMED[0] && (base != UNNAMED[1] || marks.is_empty()) {
        return None;
    }
    let shown = std::iter::once(UNNAMED[lang]).chain(marks.iter().rev().map(String::as_str)).collect::<String>();
    (shown != title).then_some(shown)
}

/// "session not found" with a stable `details.code` and the key cut to 80 characters (a huge key is not echoed back).
pub(crate) fn session_not_found(key: &str) -> RpcError {
    let shown: String = key.chars().take(80).collect();
    let shown = if shown.len() < key.len() { format!("{shown}…") } else { shown };
    RpcError::invalid(format!("session not found: {shown}")).with_detail_code("session_not_found")
}

impl UiCtx {
    pub fn new(deps: UiDeps, cfg: UiConfig, token: String) -> Arc<Self> {
        let ctx = Arc::new(Self {
            deps,
            cfg,
            token,
            started: Instant::now(),
            boot_id: new_id(),
            addr: Mutex::new(None),
            mains: RwLock::new(HashMap::new()),
            epochs: RwLock::new(HashMap::new()),
            unread: RwLock::new(HashSet::new()),
            runs: Mutex::new(HashMap::new()),
            status: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            user_idem: Mutex::new(HashMap::new()),
            queue: Mutex::new(HashMap::new()),
            send_locks: Mutex::new(HashMap::new()),
            sending: Mutex::new(HashSet::new()),
            finishing: Mutex::new(Vec::new()),
            holds: Mutex::new(HashMap::new()),
            done_keys: Mutex::new(VecDeque::new()),
            seq: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
            main_lock: tokio::sync::Mutex::new(()),
            pref_lock: tokio::sync::Mutex::new(()),
            config_lock: tokio::sync::Mutex::new(()),
            conns: std::sync::atomic::AtomicUsize::new(0),
            pre_auth: Default::default(),
            approval_log: Mutex::new(VecDeque::new()),
            remote: RwLock::new(Arc::new(NullRemote)),
            confirmations: Mutex::new(HashMap::new()),
            confirm_timeout_ms: std::sync::atomic::AtomicU64::new(crate::remote::CONFIRM_TIMEOUT_MS),
            remote_conns: std::sync::atomic::AtomicUsize::new(0),
            closing: tokio::sync::watch::Sender::new(false),
        });
        // Here and not with the first window: an automation can start a sub-agent before one is open.
        let weak = Arc::downgrade(&ctx);
        ctx.deps.engine.set_before_child_run(move |id| {
            let weak = weak.clone();
            async move {
                match weak.upgrade() {
                    Some(ctx) => crate::methods::feat_access::roles::before_child_run(&ctx, &id).await,
                    None => Err(PmError::Other("the app is closing".into())),
                }
            }
        });
        let weak = Arc::downgrade(&ctx);
        ctx.deps.engine.set_before_continued_run(move |id| {
            let weak = weak.clone();
            async move {
                match weak.upgrade() {
                    Some(ctx) => crate::methods::feat_access::roles::before_run(&ctx, &id).await.map_err(|e| PmError::Other(e.message)),
                    None => Err(PmError::Other("the app is closing".into())),
                }
            }
        });
        crate::methods::feat_access::roles::settle_new_children(&ctx);
        ctx
    }

    /// Load persisted adapter state (main sessions, epochs, unread flags).
    pub async fn load_state(&self) {
        let store = &self.deps.store;
        if let Ok(list) = store.kv_list(KV_MAIN).await {
            let mut m = self.mains.write().unwrap_or_else(|e| e.into_inner());
            for (k, v) in list {
                if let (Some(agent), Some(id)) = (k.strip_prefix(KV_MAIN), v.as_str()) {
                    m.insert(agent.to_string(), id.to_string());
                }
            }
        }
        if let Ok(list) = store.kv_list(KV_EPOCH).await {
            let mut m = self.epochs.write().unwrap_or_else(|e| e.into_inner());
            for (k, v) in list {
                if let (Some(id), Some(n)) = (k.strip_prefix(KV_EPOCH), v.as_u64()) {
                    m.insert(id.to_string(), n);
                }
            }
        }
        if let Ok(list) = store.kv_list(KV_UNREAD).await {
            let mut s = self.unread.write().unwrap_or_else(|e| e.into_inner());
            for (k, v) in list {
                if let (Some(id), Some(true)) = (k.strip_prefix(KV_UNREAD), v.as_bool()) {
                    s.insert(id.to_string());
                }
            }
        }
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        *lk(&self.addr)
    }

    /// The attached remote-access service (a `NullRemote` that answers "not available" until one is attached).
    pub fn remote(&self) -> Arc<dyn RemoteControl> {
        self.remote.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    // ------------------------------------------------------------ emission

    /// Broadcast a frame; run frames are buffered while the `chat.send` ack for that run is pending.
    pub fn emit(&self, frame: OutFrame) {
        if let Some(k) = &frame.run_key {
            let mut h = lk(&self.holds);
            if let Some(buf) = h.get_mut(k) {
                buf.push(frame);
                return;
            }
        }
        self.deps.hub.broadcast(frame);
    }

    pub fn emit_event(&self, event: &str, payload: Value) {
        self.emit(OutFrame::new(event, payload));
    }

    /// Start holding back frames of run `key`; they are released by [`release_hold`].
    pub(crate) fn hold(self: &Arc<Self>, key: &str) {
        // two chats may use the same key: the second hold must not drop the frames of the first
        lk(&self.holds).entry(key.to_string()).or_default();
        // Safety net: never hold frames forever if the connection dies before the ack is written.
        let me = Arc::downgrade(self);
        let k = key.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            if let Some(c) = me.upgrade() {
                c.release_hold(&k);
            }
        });
    }

    pub(crate) fn release_hold(&self, key: &str) {
        let buf = lk(&self.holds).remove(key);
        for f in buf.unwrap_or_default() {
            self.deps.hub.broadcast(f);
        }
    }

    // --------------------------------------------------------------- agents

    pub async fn load_agents(&self) -> Vec<AgentProfile> {
        self.deps.store.list_agents().await.unwrap_or_default()
    }

    pub fn agent_id_of(&self, meta: &SessionMeta, agents: &[AgentProfile]) -> String {
        if let Some(pid) = &meta.agent_profile_id {
            if let Some(a) = agents.iter().find(|a| &a.id == pid) {
                return sanitize_agent_id(&a.handle);
            }
        }
        // Main sessions of non-default agents.
        if let Some((agent, _)) = self.mains.read().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, id)| **id == meta.id) {
            return agent.clone();
        }
        MAIN_AGENT.to_string()
    }

    pub fn is_main(&self, session_id: &str) -> bool {
        self.mains.read().unwrap_or_else(|e| e.into_inner()).values().any(|id| id == session_id)
    }

    pub fn key_of(&self, meta: &SessionMeta, agents: &[AgentProfile]) -> String {
        let agent = self.agent_id_of(meta, agents);
        session_key_for(meta, &agent, self.is_main(&meta.id))
    }

    pub async fn key_for_id(&self, session_id: &str) -> String {
        match self.deps.store.get_session(session_id).await {
            Ok(Some(m)) => {
                let agents = self.load_agents().await;
                self.key_of(&m, &agents)
            }
            _ => format!("agent:{MAIN_AGENT}:dashboard:{}", to_dashed(session_id)),
        }
    }

    /// Wire `sessionId` (physical transcript id, rotates on reset).
    pub fn wire_session_id(&self, id: &str) -> String {
        let e = self.epochs.read().unwrap_or_else(|e| e.into_inner()).get(id).copied().unwrap_or(0);
        if e == 0 {
            id.to_string()
        } else {
            format!("{id}-{e}")
        }
    }

    pub async fn bump_epoch(&self, id: &str) {
        let n = {
            let mut m = self.epochs.write().unwrap_or_else(|e| e.into_inner());
            let n = m.get(id).copied().unwrap_or(0) + 1;
            m.insert(id.to_string(), n);
            n
        };
        let _ = self.deps.store.kv_set(&format!("{KV_EPOCH}{id}"), &json!(n)).await;
    }

    pub async fn set_unread(&self, id: &str, unread: bool) {
        let changed = {
            let mut s = self.unread.write().unwrap_or_else(|e| e.into_inner());
            if unread {
                s.insert(id.to_string())
            } else {
                s.remove(id)
            }
        };
        if changed {
            let st = &self.deps.store;
            if unread {
                let _ = st.kv_set(&format!("{KV_UNREAD}{id}"), &json!(true)).await;
            } else {
                let _ = st.kv_delete(&format!("{KV_UNREAD}{id}")).await;
            }
        }
    }

    pub fn is_unread(&self, id: &str) -> bool {
        self.unread.read().unwrap_or_else(|e| e.into_inner()).contains(id)
    }

    pub fn default_agent_id(&self) -> &'static str {
        MAIN_AGENT
    }

    /// `agent:<handle>` -> profile.
    pub fn find_profile<'a>(&self, agents: &'a [AgentProfile], agent_id: &str) -> Option<&'a AgentProfile> {
        agents.iter().find(|a| sanitize_agent_id(&a.handle) == agent_id)
    }

    // ------------------------------------------------------------- sessions

    pub async fn create_main_session(&self, agent: &str) -> Result<SessionMeta, RpcError> {
        let _g = self.main_lock.lock().await;
        let known = self.mains.read().unwrap_or_else(|e| e.into_inner()).get(agent).cloned();
        if let Some(id) = known {
            if let Some(m) = self.deps.store.get_session(&id).await? {
                return Ok(m);
            }
        }
        let agents = self.load_agents().await;
        let profile_id = if agent == MAIN_AGENT { None } else { self.find_profile(&agents, agent).map(|a| a.id.clone()) };
        if agent != MAIN_AGENT && profile_id.is_none() {
            return Err(RpcError::invalid(format!("unknown agent: {agent}")));
        }
        let meta = self
            .deps
            .engine
            .create_session(pm_engine::CreateSessionArgs { title: Some(MAIN_TITLE.into()), agent_profile_id: profile_id, ..Default::default() })
            .await?;
        // its agent may have a role: it is on before anybody can send to this chat
        crate::methods::feat_access::roles::apply_to_new_session(self, &meta.id).await;
        let meta = self.deps.store.get_session(&meta.id).await?.unwrap_or(meta);
        self.mains.write().unwrap_or_else(|e| e.into_inner()).insert(agent.to_string(), meta.id.clone());
        self.deps.store.kv_set(&format!("{KV_MAIN}{agent}"), &json!(meta.id)).await?;
        Ok(meta)
    }

    /// Canonical key / bare key / `main` / `global` -> session. `main` creates the pinned Main session lazily.
    pub async fn resolve_session(&self, key: &str, agent_hint: Option<&str>, create_main: bool) -> Result<SessionMeta, RpcError> {
        let parsed = parse_key(key);
        let agent = parsed
            .agent
            .clone()
            .or_else(|| agent_hint.map(sanitize_agent_id))
            .unwrap_or_else(|| MAIN_AGENT.to_string());
        match id_from_rest(&parsed.rest) {
            None => {
                let existing = self.mains.read().unwrap_or_else(|e| e.into_inner()).get(&agent).cloned();
                if let Some(id) = existing {
                    if let Some(m) = self.deps.store.get_session(&id).await? {
                        return Ok(m);
                    }
                    // in the middle of a reset (see below): a second Main session must not be made
                    drop(self.deps.engine.lock_session_rows().await);
                    if let Some(m) = self.deps.store.get_session(&id).await? {
                        return Ok(m);
                    }
                }
                if create_main {
                    self.create_main_session(&agent).await
                } else {
                    Err(session_not_found(key))
                }
            }
            Some(id) => {
                if let Some(m) = self.deps.store.get_session(&id).await? {
                    return Ok(m);
                }
                // A reset takes the record out and puts it back: wait for it, then look again. (Never called with the
                // records locked.)
                drop(self.deps.engine.lock_session_rows().await);
                if let Some(m) = self.deps.store.get_session(&id).await? {
                    return Ok(m);
                }
                // tolerate "<id>-<epoch>" wire session ids
                if let Some((base, e)) = id.rsplit_once('-') {
                    if e.chars().all(|c| c.is_ascii_digit()) {
                        if let Some(m) = self.deps.store.get_session(base).await? {
                            return Ok(m);
                        }
                    }
                }
                Err(session_not_found(key))
            }
        }
    }

    // ------------------------------------------------------------------ rows

    /// The runs going on in a chat, by the ids the client knows, oldest first. A run the engine has started counts
    /// before its first event was handled, so a chat reads as running as soon as `chat.send` answers (S2-228).
    pub fn active_runs_of(&self, session_id: &str) -> Vec<String> {
        // `runs` stays locked over all of it (then `pending`, the order `ensure_run` uses): the end of a run cannot be
        // handled in between, which would list a run that is gone
        let runs = lk(&self.runs);
        let mut seen: Vec<&RunState> = runs.values().filter(|r| r.session_id == session_id && !r.terminal_sent).collect();
        seen.sort_by_key(|r| r.started_at);
        let mut out: Vec<String> = seen.into_iter().map(|r| r.oc_run_id.clone()).collect();
        let unseen: Vec<String> = self.deps.engine.active_runs().into_iter().filter(|(e, s)| s == session_id && !runs.contains_key(e)).map(|(e, _)| e).collect();
        if !unseen.is_empty() {
            let pending = lk(&self.pending);
            let waiting = pending.get(session_id);
            out.extend(unseen.into_iter().map(|e| waiting.and_then(|q| q.iter().find(|(k, _)| *k == e)).map_or(e, |(_, oc)| oc.clone())));
        }
        out
    }

    pub fn session_status_of(&self, session_id: &str) -> (Option<&'static str>, Option<String>, Option<String>) {
        if !self.active_runs_of(session_id).is_empty() {
            return (Some("running"), None, None);
        }
        match lk(&self.status).get(session_id) {
            Some(s) => (Some(s.status), Some(s.run_id.clone()), s.error.clone()),
            None => (None, None, None),
        }
    }

    pub fn global_auto_approve(&self) -> AutoApprove {
        self.deps.engine.config().auto_approve
    }

    /// The title of a chat for a reader of Turkish or English: a name the program gave ("Main", "New chat (fork 2)")
    /// follows the language, a name the user gave stays as typed.
    pub(crate) fn shown_title(&self, meta: &SessionMeta, turkish: bool) -> String {
        if meta.title == MAIN_TITLE && self.is_main(&meta.id) {
            main_title(turkish).to_string()
        } else {
            seeded_title(&meta.title, turkish).unwrap_or_else(|| meta.title.clone())
        }
    }

    /// Full session row (`SessionRowSchema`, additionalProperties:true).
    pub fn row(&self, meta: &SessionMeta, agents: &[AgentProfile], parent_key: Option<String>) -> Value {
        let agent = self.agent_id_of(meta, agents);
        let is_main = self.is_main(&meta.id);
        let key = session_key_for(meta, &agent, is_main);
        let (provider, model) = target_to_ref(&meta.target);
        let active = self.active_runs_of(&meta.id);
        let (status, last_run, last_err) = self.session_status_of(&meta.id);
        let aa = self.global_auto_approve();
        let title = self.shown_title(meta, crate::translate::prefers_turkish(self));
        let mut r = json!({
            "key": key,
            "kind": "direct",
            "agentId": agent,
            "sessionId": self.wire_session_id(&meta.id),
            "hasMessages": meta.updated_at > meta.created_at || meta.total_tokens > 0,
            "displayName": title,
            "derivedTitle": title,
            // the seeded "New chat" is no label the user gave: the UI shows `displayName` (in its language) instead
            "label": if is_main || meta.title == UNNAMED[0] { Value::Null } else { json!(title) },
            "updatedAt": meta.updated_at,
            "createdAt": meta.created_at,
            "hasActiveRun": !active.is_empty(),
            "activeRunIds": active,
            "model": model,
            "modelProvider": provider,
            "modelOverrideSource": "user",
            "isMain": is_main,
            "archived": meta.archived,
            "pinned": meta.pinned,
            "unread": self.is_unread(&meta.id),
            "totalTokens": meta.total_tokens,
            "permissionMode": permission_mode(meta, &aa),
            // The chat has no rules of its own and follows the global ones ("Agent default" in the picker). Always there:
            // a window merges rows, and a missing field would leave the old value.
            "permissionModeInherited": meta.auto_approve.is_none() && meta.mode != AgentMode::Plan,
            "titlePending": false,
            "polymindKind": serde_json::to_value(meta.kind).unwrap_or(Value::Null),
        });
        if is_main {
            r["label"] = Value::Null;
        }
        if let Some(s) = status {
            r["status"] = json!(s);
        }
        if let Some(l) = last_run {
            r["lastRunId"] = json!(l);
        }
        if let Some(e) = last_err {
            r["lastRunError"] = json!(e);
        }
        if let Some(p) = &meta.project_id {
            r["projectId"] = json!(p);
        }
        if let Some(c) = &meta.cwd {
            r["workspaceDir"] = json!(c.display().to_string());
        }
        if meta.parent_id.is_some() {
            let pk = parent_key.unwrap_or_else(|| format!("agent:{MAIN_AGENT}:dashboard:{}", to_dashed(meta.parent_id.as_deref().unwrap_or(""))));
            r["spawnedBy"] = json!(pk);
            r["parentSessionKey"] = json!(pk);
            if meta.kind == SessionKind::SubAgent {
                r["subagentRole"] = json!(agent);
            }
        }
        r
    }

    /// Row for one session (loads agents and the parent's key).
    pub async fn row_for(&self, meta: &SessionMeta) -> Value {
        let agents = self.load_agents().await;
        let pk = match &meta.parent_id {
            Some(p) => match self.deps.store.get_session(p).await {
                Ok(Some(pm)) => Some(self.key_of(&pm, &agents)),
                _ => None,
            },
            None => None,
        };
        self.row(meta, &agents, pk)
    }

    /// Minimal row used inside run/message events. `updatedAt` is the stored time, as in the full rows: the UI refuses a
    /// row older than the one it holds, so the time of the event would make it refuse later rows (a changed model).
    pub async fn row_snapshot(&self, session_id: &str, key: &str, agent: &str) -> Value {
        let stored = self.deps.store.get_session(session_id).await.ok().flatten().map(|m| m.updated_at);
        let active = self.active_runs_of(session_id);
        let (status, last_run, last_err) = self.session_status_of(session_id);
        let mut r = json!({
            "key": key,
            "kind": "direct",
            "agentId": agent,
            "sessionId": self.wire_session_id(session_id),
            "hasActiveRun": !active.is_empty(),
            "activeRunIds": active,
        });
        if let Some(t) = stored {
            r["updatedAt"] = json!(t);
        }
        if let Some(s) = status {
            r["status"] = json!(s);
        }
        if let Some(l) = last_run {
            r["lastRunId"] = json!(l);
        }
        if let Some(e) = last_err {
            r["lastRunError"] = json!(e);
        }
        r
    }

    /// `sessions.changed` for a session whose row exists.
    pub async fn emit_session_changed(&self, meta: &SessionMeta, reason: &str) {
        let row = self.row_for(meta).await;
        self.emit_session_row(meta, &row, reason);
    }

    /// `sessions.changed` with the row of `meta` (made in this task, so in the language [`prefers_turkish`] gives here).
    /// Windows in the other language get the name the program gave the chat in theirs (S2-77, S2-260).
    ///
    /// [`prefers_turkish`]: crate::translate::prefers_turkish
    pub(crate) fn emit_session_row(&self, meta: &SessionMeta, row: &Value, reason: &str) {
        let frame = OutFrame::new(
            "sessions.changed",
            json!({
                "sessionKey": row["key"],
                "sessionId": row["sessionId"],
                "agentId": row["agentId"],
                "reason": reason,
                "session": row,
                "ts": now(),
            }),
        );
        let tr = crate::translate::prefers_turkish(self);
        let other = self.shown_title(meta, !tr);
        self.emit(crate::translate::in_both(frame, tr, |p| {
            let s = &mut p["session"];
            if !s["label"].is_null() {
                s["label"] = json!(other);
            }
            s["displayName"] = json!(other);
            s["derivedTitle"] = json!(other);
        }));
    }

    pub fn is_default_gateway(&self) -> bool {
        self.deps.gateway.is_some()
    }

    // ---------------------------------------------------- idempotency helpers

    /// Is a run of this session with this OpenClaw run id (idempotency key) currently active?
    pub fn run_active(&self, session_id: &str, oc_run_id: &str) -> bool {
        lk(&self.runs).values().any(|r| r.session_id == session_id && r.oc_run_id == oc_run_id && !r.terminal_sent)
    }

    pub fn run_known_done(&self, session_id: &str, oc_run_id: &str) -> bool {
        lk(&self.done_keys).iter().any(|(s, k)| s == session_id && k == oc_run_id)
    }

    pub(crate) fn remember_done(&self, session_id: &str, oc_run_id: &str) {
        let mut d = lk(&self.done_keys);
        d.push_back((session_id.to_string(), oc_run_id.to_string()));
        while d.len() > 512 {
            d.pop_front();
        }
    }

    /// Engine run id of an active run with this OpenClaw id.
    pub fn engine_run_of(&self, oc_run_id: &str) -> Option<String> {
        lk(&self.runs).iter().find(|(_, r)| r.oc_run_id == oc_run_id).map(|(k, _)| k.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_found_is_coded_and_short() {
        let e = session_not_found(&"k".repeat(5000));
        assert!(e.message.chars().count() < 120, "{}", e.message);
        assert_eq!(e.details.unwrap()["code"], "session_not_found");
        assert_eq!(session_not_found("abc").message, "session not found: abc");
        assert_eq!((main_title(false), main_title(true)), ("Main", "Ana oturum"));
        assert_eq!(seeded_title("New chat", true).as_deref(), Some("Yeni sohbet"));
        assert_eq!(seeded_title("New chat", false), None);
        assert_eq!(seeded_title("My plan", true), None);
    }

    #[test]
    fn the_name_of_an_unnamed_copy_follows_the_language() {
        for (en, tr) in [
            ("New chat (fork)", "Yeni sohbet (çatal)"),
            ("New chat (fork 2)", "Yeni sohbet (çatal 2)"),
            ("New chat (continued)", "Yeni sohbet (devamı)"),
            ("New chat (fork 12) (continued)", "Yeni sohbet (çatal 12) (devamı)"),
        ] {
            assert_eq!((seeded_title(en, true).as_deref(), seeded_title(en, false)), (Some(tr), None), "{en}");
            assert_eq!((seeded_title(tr, false).as_deref(), seeded_title(tr, true)), (Some(en), None), "{tr}");
        }
        // half in one language, as the engine alone names the fork of such a chat
        assert_eq!(seeded_title("Yeni sohbet (fork)", true).as_deref(), Some("Yeni sohbet (çatal)"));
        // names somebody gave
        for t in ["", "Yeni sohbet", "Plan (fork)", "Plan (çatal 2)", "New chat (2)", "New chat (forked)", "New chat (fork x)", "New chat (fork )", "New chat fork", "new chat (fork)", "My New chat (fork)", "(fork)", " (fork)", ")"] {
            assert_eq!((seeded_title(t, true), seeded_title(t, false)), (None, None), "{t:?}");
        }
    }
}
