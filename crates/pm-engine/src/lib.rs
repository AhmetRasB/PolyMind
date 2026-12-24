//! Polymind engine: agent loop, Plan/Act, sub-agents, teams, mentions, compaction.
//!
//! Depends only on `pm-types`; the router, tools, store, checkpointer and permission gate are
//! injected as trait objects through [`EngineDeps`].

mod agentloop;
mod budget;
mod compact;
mod context;
mod mentions;
pub mod msgmeta;
mod orchestrate;
mod prompt;
mod slash;
/// Fixed English texts of slash command answers that the UI layer translates.
pub mod slash_text {
    pub use crate::slash::{is_stop_command, NOTHING_TO_STOP, NO_PROJECT, STOPPED, UNKNOWN_COMMAND, UNKNOWN_MODEL};
}
pub mod skills; // POLYMIND: skills (Agent Skills + plugins)
mod title;
pub use title::safe_title;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};

use pm_types::*;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_AGENT_DEPTH: u32 = 3;
/// Attachments are clipped to 100 000 bytes; reading a little more keeps the "[truncated]" marker accurate.
const MAX_ATTACHMENT_READ: u64 = 400_000;
/// Most notices whose chat is remembered until somebody asks (see [`Engine::take_notice_origin`]).
const MAX_NOTICE_ORIGINS: usize = 64;

/// Default permission profile of headless runs (channels, webhooks, automations, gateway): read inside the
/// project only. No network, no edits, no commands, no MCP, never YOLO. An automation may opt in to more
/// (`Automation::permissions`); `yolo` is always ignored for headless runs.
pub fn headless_default_policy() -> AutoApprove {
    AutoApprove {
        read_project: true,
        read_all: false,
        edit_project: false,
        edit_all: false,
        execute_safe: false,
        execute_all: false,
        browser: false,
        network: false,
        mcp: false,
        mcp_tool_allowlist: vec![],
        notify: false,
        yolo: false,
    }
}

/// Scratch working directory for headless runs that were not given a project folder (never the process cwd).
pub fn headless_scratch_dir() -> PathBuf {
    let d = std::env::temp_dir().join("polymind-headless");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
pub struct EngineDeps {
    pub router: Arc<dyn ModelRouter>,
    pub tools: Arc<dyn ToolRegistry>,
    pub store: Arc<dyn Store>,
    pub checkpointer: Option<Arc<dyn Checkpointer>>,
    pub permission: Arc<dyn PermissionGate>,
    pub events: EventSink,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineConfig {
    pub default_target: RouteTarget,
    pub default_plan_target: Option<RouteTarget>,
    pub routing: RoutingPrefs,
    pub auto_approve: AutoApprove,
    pub aliases: Vec<ModelAlias>,
    pub global_instructions: String,
    pub checkpoints_enabled: bool,
    pub max_turns: u32,
    pub title_model: Option<RouteTarget>,
    /// Extra tool names (e.g. `McpManager::auto_approved_tool_names()`) that never need approval.
    pub extra_auto_approved: Vec<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            default_target: RouteTarget::Auto { tags: vec!["free".into()] },
            default_plan_target: None,
            routing: RoutingPrefs::default(),
            auto_approve: AutoApprove::default(),
            aliases: vec![],
            global_instructions: String::new(),
            checkpoints_enabled: true,
            max_turns: 60,
            title_model: None,
            extra_auto_approved: vec![],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInput {
    pub media_type: String,
    pub data_base64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendArgs {
    pub session_id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<String>,
    #[serde(default)]
    pub images: Vec<ImageInput>,
    #[serde(default)]
    pub target: Option<RouteTarget>,
    #[serde(default)]
    pub mode: Option<AgentMode>,
    /// The sender reads Turkish: names a command makes up (`/newtask`: "X (devamı)") follow it.
    #[serde(default)]
    pub turkish: bool,
}

impl SendArgs {
    pub fn text(session_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self { session_id: session_id.into(), text: text.into(), attachments: vec![], images: vec![], target: None, mode: None, turkish: false }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionArgs {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub parent_message_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<SessionKind>,
    #[serde(default)]
    pub target: Option<RouteTarget>,
    #[serde(default)]
    pub compare_models: Vec<ModelRef>,
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TeamMode {
    Parallel,
    Council,
    Pipeline,
    Coordinator,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunTeamArgs {
    pub session_id: String,
    pub task: String,
    /// Agent profile ids / handles, or `model:<provider/model>` entries.
    pub members: Vec<String>,
    pub mode: TeamMode,
    #[serde(default)]
    pub synthesizer: Option<RouteTarget>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    /// builtin | workflow | skill | mcp
    pub source: String,
    #[serde(default)]
    pub template: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: String,
    pub enabled: bool,
}

/// Largest attachment text put into a message (characters, roughly).
const MAX_ATTACHMENT_TEXT: usize = 100_000;

/// The text of an attached file as the model sees it. A binary file (a PDF, an archive, an image sent as a file) is
/// not dumped as garbage: the model is told what it is and that its content is not included. A file that is cut says
/// so, with its real size.
pub(crate) fn attachment_text(buf: &[u8], total: u64) -> String {
    let head = &buf[..buf.len().min(8192)];
    let kind = if head.starts_with(b"%PDF") {
        Some("a PDF document")
    } else if head.starts_with(b"PK\x03\x04") {
        Some("a ZIP archive (or an Office document)")
    } else if head.starts_with(&[0x1f, 0x8b]) {
        Some("a gzip archive")
    } else if head.contains(&0) || std::str::from_utf8(head).is_err() && String::from_utf8_lossy(head).matches('\u{FFFD}').count() > head.len() / 20 + 1 {
        Some("binary data")
    } else {
        None
    };
    let size = total.max(buf.len() as u64);
    if let Some(k) = kind {
        return format!("[This file is {k} ({size} bytes). Its content cannot be read as text, so it is not included. Ask the user for a text version if you need it.]");
    }
    let text = String::from_utf8_lossy(buf);
    if size > buf.len() as u64 || text.len() > MAX_ATTACHMENT_TEXT {
        let mut end = text.len().min(MAX_ATTACHMENT_TEXT);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return format!("{}\n[This file was cut: it has {size} bytes and only the first {end} are included.]", &text[..end]);
    }
    text.into_owned()
}

/// What a headless run ([`Engine::run_headless_outcome`]) ended with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessOutcome {
    pub session_id: String,
    /// The final answer (a partial one when `cancelled`).
    pub text: String,
    /// The run was stopped before it finished (Stop on the Workboard, cancel of the session or the run).
    pub cancelled: bool,
    pub run_id: String,
}

/// Store key of a standing grant's use count.
fn grant_use_key(session_id: &str, key: &str) -> String {
    format!("grant-use/{session_id}/{key}")
}

/// One of several answers side by side: the model, its agent profile and the label its messages carry.
pub(crate) type FanTarget = (RouteTarget, Option<AgentProfile>, String);

/// What the host does with a chat made under another one (see [`Engine::set_on_child_made`]).
type OnChildMade = Arc<dyn Fn(String) -> futures::future::BoxFuture<'static, PmResult<()>> + Send + Sync>;

/// Bookkeeping for a live run.
#[derive(Clone)]
pub(crate) struct RunInfo {
    pub session_id: String,
    pub depth: u32,
    pub cancel: CancellationToken,
    pub headless: bool,
    pub target: RouteTarget,
}

/// The chat, and the run in it when there is one, a notice belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeOrigin {
    pub session_id: String,
    pub run_id: Option<String>,
}

pub struct Engine {
    pub(crate) deps: EngineDeps,
    cfg: RwLock<EngineConfig>,
    pub(crate) runs: Mutex<HashMap<String, RunInfo>>,
    /// Remembered "allow always" grants (standing grants) per session, keyed `tool|risk|scope` (see
    /// `Tool::grant_scope`). Mirrored in the store so they survive a restart; read back once, on first use.
    pub(crate) session_allow: Mutex<HashMap<String, HashMap<String, SessionGrant>>>,
    /// Set once the stored grants have been merged into `session_allow`.
    grants_loaded: tokio::sync::OnceCell<()>,
    /// How often each standing grant let a call through, and when last (`session|grant key` -> (count, ms)).
    grant_use: Mutex<HashMap<String, (u64, i64)>>,
    /// Permission policy of live headless runs (by run id). Headless runs never use the interactive
    /// auto-approve settings or YOLO.
    pub(crate) headless_policy: Mutex<HashMap<String, AutoApprove>>,
    /// Which chat (and run) the notices sent so far belong to, oldest first (see [`Engine::take_notice_origin`]).
    notice_origins: Mutex<VecDeque<(String, NoticeOrigin)>>,
    /// Held while a chat's stored record is read, changed and written back (see [`Engine::update_session`]).
    session_rows: tokio::sync::Mutex<()>,
    /// See [`Engine::rules_lock`].
    rules: tokio::sync::Mutex<()>,
    on_child_made: Mutex<Option<OnChildMade>>,
    pub(crate) me: Weak<Engine>,
    home: Mutex<Option<PathBuf>>,
    /// Token saver (terse replies, tool-output compaction); `None` = off. POLYMIND: compact
    compaction: Mutex<Option<(Arc<pm_compact::Compactor>, pm_compact::CompactSettings)>>,
}

impl Engine {
    pub fn new(deps: EngineDeps, cfg: EngineConfig) -> Arc<Self> {
        Arc::new_cyclic(|me| Engine {
            deps,
            cfg: RwLock::new(cfg),
            runs: Mutex::new(HashMap::new()),
            session_allow: Mutex::new(HashMap::new()),
            grants_loaded: tokio::sync::OnceCell::new(),
            grant_use: Mutex::new(HashMap::new()),
            headless_policy: Mutex::new(HashMap::new()),
            notice_origins: Mutex::new(VecDeque::new()),
            session_rows: tokio::sync::Mutex::new(()),
            rules: tokio::sync::Mutex::new(()),
            on_child_made: Mutex::new(None),
            me: me.clone(),
            home: Mutex::new(context::default_home()),
            compaction: Mutex::new(None),
        })
    }

    pub fn update_config(&self, cfg: EngineConfig) {
        *self.cfg.write().unwrap_or_else(|e| e.into_inner()) = cfg;
    }

    pub fn config(&self) -> EngineConfig {
        self.cfg.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Override the home directory used for global rules / skills / workflows (default: user home).
    pub fn set_home_dir(&self, home: Option<PathBuf>) {
        *lock(&self.home) = home;
    }

    /// Turn the token saver on (or off with `None`). See `crates/pm-compact/README.md`. POLYMIND: compact
    pub fn set_compaction(&self, c: Option<(Arc<pm_compact::Compactor>, pm_compact::CompactSettings)>) {
        *lock(&self.compaction) = c;
    }

    /// Savings so far, for the usage page.
    pub fn compaction_report(&self) -> Option<pm_compact::SavingsReport> {
        lock(&self.compaction).as_ref().map(|(c, _)| c.report())
    }

    /// Compactor + effective config for a request routed to `target`. Provider tier is derived from the
    /// model info: CLI bridges are subscriptions, free/local models are the free tier (smallest quotas), the rest paid.
    pub(crate) async fn compaction_for(&self, target: &RouteTarget) -> Option<(Arc<pm_compact::Compactor>, pm_compact::CompactConfig)> {
        let (compactor, settings) = lock(&self.compaction).clone()?;
        let info = match target {
            RouteTarget::Model { model, .. } => self.deps.router.get_model(model).await,
            _ => None,
        };
        let (provider, tier) = match &info {
            Some(i) if i.provider.ends_with("-cli") => (i.provider.as_str(), ProviderTier::Subscription),
            Some(i) if i.free => (i.provider.as_str(), ProviderTier::Free),
            Some(i) => (i.provider.as_str(), ProviderTier::Paid),
            None => ("", ProviderTier::Free), // `Auto` routes to free models first
        };
        let cfg = settings.resolve(provider, tier);
        if cfg.is_noop() {
            return None;
        }
        Some((compactor, cfg))
    }

    pub(crate) fn home(&self) -> Option<PathBuf> {
        lock(&self.home).clone()
    }

    /// Home directory used for `~/.polymind` (skills, plugins, workflows). POLYMIND: skills
    pub fn home_dir(&self) -> Option<PathBuf> {
        self.home()
    }

    pub(crate) fn emit(&self, e: AgentEvent) {
        self.deps.events.emit(e);
    }

    /// A notice about one chat, and the run it belongs to when there is one. `AgentEvent::Notice` has no field for
    /// either, so they are kept aside for [`Engine::take_notice_origin`]. Noted and sent under one lock: two chats that
    /// raise the same text at the same moment keep their order.
    pub(crate) fn notice(&self, session_id: &str, run_id: Option<&str>, level: NoticeLevel, message: impl Into<String>) {
        let message = message.into();
        let mut origins = lock(&self.notice_origins);
        // a host that never asks (the command line) must not make the list grow
        if origins.len() >= MAX_NOTICE_ORIGINS {
            origins.pop_front();
        }
        origins.push_back((message.clone(), NoticeOrigin { session_id: session_id.to_string(), run_id: run_id.map(str::to_string) }));
        self.emit(AgentEvent::Notice { level, message });
    }

    /// The chat and run the oldest not yet asked for notice with this text belongs to. `None` = the engine did not
    /// raise it (the scheduler, the MCP manager). Never call it from inside an event sink: the sink runs under the
    /// lock this takes; hand the event to another task first.
    pub fn take_notice_origin(&self, message: &str) -> Option<NoticeOrigin> {
        let mut origins = lock(&self.notice_origins);
        let at = origins.iter().position(|(m, _)| m == message)?;
        origins.remove(at).map(|(_, o)| o)
    }

    pub(crate) async fn load_session(&self, id: &str) -> PmResult<SessionMeta> {
        self.deps.store.get_session(id).await?.ok_or_else(|| PmError::NotFound(format!("session {id}")))
    }

    /// Change one chat's stored record. The record is read, changed and written back as one step, so two changes at the
    /// same moment (two windows, or a window and a running reply) are both kept, and a deleted chat never comes back.
    /// `change` edits the current record; nothing is written when it changes nothing. `NotFound` when the chat is gone.
    /// Every write to an existing chat goes through here.
    pub async fn update_session<T: Send>(&self, id: &str, change: impl FnOnce(&mut SessionMeta) -> T + Send) -> PmResult<(SessionMeta, T)> {
        let _rows = self.session_rows.lock().await;
        let before = self.load_session(id).await?;
        let mut s = before.clone();
        let out = change(&mut s);
        if s != before {
            self.deps.store.upsert_session(&s).await?;
        }
        Ok((s, out))
    }

    /// Keep every chat record as it is while the guard lives: for a delete, or a rewrite of several records at once.
    /// Do not call [`Engine::update_session`] while holding it.
    pub async fn lock_session_rows(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.session_rows.lock().await
    }

    /// Held while the auto-approve rules of chats change together with what the host notes about them, and while a chat is
    /// made from another one: the copy has the rules from before such a change and is changed with the others, or those
    /// from after it. Taken before the lock of [`Engine::update_session`]. Do not make a chat with a parent, and do not
    /// wait for a run, while holding it.
    pub fn rules_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.rules
    }

    /// `hook` gets the id of every chat made under another one, before anybody hears of the chat. [`Engine::rules_lock`] is
    /// held from the copy of the parent's rules until the hook is done, so it must not take that lock itself. When it
    /// fails the chat is not made. A second call replaces the first. The hook must not keep the engine alive.
    pub fn set_on_child_made<F, Fut>(&self, hook: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = PmResult<()>> + Send + 'static,
    {
        *lock(&self.on_child_made) = Some(Arc::new(move |id| Box::pin(hook(id))));
    }

    /// The new chat `child` after the host's hook, if there is one. Call with [`Engine::rules_lock`] held.
    async fn child_made(&self, child: SessionMeta) -> PmResult<SessionMeta> {
        let hook = lock(&self.on_child_made).clone();
        let Some(hook) = hook else { return Ok(child) };
        if let Err(e) = hook(child.id.clone()).await {
            // it has a copy of rules nobody could check
            let _rows = self.session_rows.lock().await;
            if let Err(e) = self.deps.store.delete_session(&child.id).await {
                tracing::warn!("a chat whose rules could not be checked is still there: {e}");
            }
            return Err(e);
        }
        self.load_session(&child.id).await
    }

    pub(crate) async fn find_profile(&self, key: &str) -> Option<AgentProfile> {
        let k = key.trim().trim_start_matches('@').to_lowercase();
        if k.is_empty() {
            return None;
        }
        let agents = self.deps.store.list_agents().await.ok()?;
        agents
            .into_iter()
            .find(|a| a.id.to_lowercase() == k || a.handle.trim_start_matches('@').to_lowercase() == k)
    }

    /// "claude" / "@gpt" / "openai/gpt-4o" / "model:x/y" / "auto" / "preset/slug" / bare model id.
    pub(crate) async fn resolve_target_str(&self, s: &str) -> PmResult<RouteTarget> {
        let raw = s.trim();
        let raw = raw.strip_prefix("model:").unwrap_or(raw).trim();
        let h = raw.trim_start_matches('@');
        if h.is_empty() {
            return Err(PmError::Invalid("empty model".into()));
        }
        let cfg = self.config();
        if let Some(a) = cfg.aliases.iter().find(|a| a.handle.trim_start_matches('@').eq_ignore_ascii_case(h)) {
            return Ok(a.target.clone());
        }
        if let Some(slug) = h.strip_prefix("preset/") {
            return Ok(RouteTarget::Preset { slug: slug.to_string() });
        }
        if let Some((p, m)) = h.split_once('/') {
            if !p.is_empty() && !m.is_empty() {
                return Ok(RouteTarget::Model { model: ModelRef::new(p, m), fallbacks: vec![] });
            }
        }
        match h.to_lowercase().as_str() {
            "auto" => return Ok(RouteTarget::Auto { tags: vec![] }),
            "free" => return Ok(RouteTarget::Auto { tags: vec!["free".into()] }),
            "fast" => return Ok(RouteTarget::Auto { tags: vec!["free".into(), "fast".into()] }),
            _ => {}
        }
        let models = self.deps.router.list_models().await;
        let exact: Vec<_> = models.iter().filter(|m| m.id.eq_ignore_ascii_case(h)).collect();
        let found = if exact.len() == 1 {
            Some(exact[0].model_ref())
        } else {
            let part: Vec<_> = models.iter().filter(|m| m.id.to_lowercase().contains(&h.to_lowercase())).collect();
            if part.len() == 1 {
                Some(part[0].model_ref())
            } else {
                None
            }
        };
        match found {
            Some(m) => Ok(RouteTarget::Model { model: m, fallbacks: vec![] }),
            None => Err(PmError::Invalid(format!("unknown model or alias '{raw}' (use provider/model or an @alias)"))),
        }
    }

    // ---------------------------------------------------------------- sessions

    pub async fn create_session(&self, args: CreateSessionArgs) -> PmResult<SessionMeta> {
        let cfg = self.config();
        let _rules = match &args.parent_id {
            Some(_) => Some(self.rules.lock().await),
            None => None,
        };
        let parent = match &args.parent_id {
            Some(p) => Some(self.load_session(p).await?),
            None => None,
        };
        let mut cwd: Option<PathBuf> = args.cwd.as_deref().filter(|s| !s.is_empty()).map(PathBuf::from);
        let mut project_id = args.project_id.clone();
        if cwd.is_none() {
            if let Some(pid) = &project_id {
                cwd = self.deps.store.list_projects().await?.into_iter().find(|p| &p.id == pid).map(|p| p.path);
            }
        }
        if let Some(p) = &parent {
            if cwd.is_none() {
                cwd = p.cwd.clone();
            }
            if project_id.is_none() {
                project_id = p.project_id.clone();
            }
        }
        let kind = args.kind.unwrap_or(if !args.compare_models.is_empty() {
            SessionKind::Compare
        } else if parent.is_some() {
            SessionKind::SubChat
        } else {
            SessionKind::Chat
        });
        let now = now_ms();
        let s = SessionMeta {
            id: new_id(),
            project_id,
            parent_id: args.parent_id.clone(),
            parent_message_id: args.parent_message_id.clone(),
            title: args.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "New chat".into()),
            kind,
            cwd,
            target: args
                .target
                .clone()
                .or_else(|| parent.as_ref().map(|p| p.target.clone()))
                .unwrap_or(cfg.default_target.clone()),
            plan_target: parent.as_ref().and_then(|p| p.plan_target.clone()),
            compare_models: args.compare_models.clone(),
            agent_profile_id: args.agent_profile_id.clone(),
            mode: parent.as_ref().map(|p| p.mode).unwrap_or_default(),
            routing: parent.as_ref().map(|p| p.routing.clone()).unwrap_or_default(),
            auto_approve: parent.as_ref().and_then(|p| p.auto_approve.clone()),
            created_at: now,
            updated_at: now,
            archived: false,
            pinned: false,
            cost_usd: 0.0,
            total_tokens: 0,
        };
        {
            // a sub-chat is not made under a chat that was deleted since it was read above
            let _rows = self.session_rows.lock().await;
            if let Some(p) = &args.parent_id {
                self.load_session(p).await?;
            }
            self.deps.store.upsert_session(&s).await?;
        }
        let s = if parent.is_some() { self.child_made(s).await? } else { s };
        drop(_rules);
        self.emit(AgentEvent::SessionUpdated { session: s.clone() });
        Ok(s)
    }

    pub async fn set_mode(&self, session_id: &str, mode: AgentMode) -> PmResult<()> {
        self.change_mode(session_id, mode, None).await
    }

    /// Set the mode and the chat's own auto-approve rules (`None` = the global ones) in one step: two windows that pick
    /// a permission mode at once must not end with the mode of one and the rules of the other.
    pub async fn set_permissions(&self, session_id: &str, mode: AgentMode, auto_approve: Option<AutoApprove>) -> PmResult<()> {
        self.change_mode(session_id, mode, Some(auto_approve)).await
    }

    async fn change_mode(&self, session_id: &str, mode: AgentMode, auto_approve: Option<Option<AutoApprove>>) -> PmResult<()> {
        let (s, changed) = self
            .update_session(session_id, |s| {
                let changed = s.mode != mode;
                if changed {
                    s.mode = mode;
                    s.updated_at = now_ms();
                }
                if let Some(aa) = auto_approve {
                    s.auto_approve = aa;
                }
                changed
            })
            .await?;
        if changed {
            self.emit(AgentEvent::SessionUpdated { session: s });
        }
        self.emit(AgentEvent::ModeChanged { session_id: session_id.to_string(), mode });
        Ok(())
    }

    pub async fn fork(&self, session_id: &str, message_id: &str) -> PmResult<SessionMeta> {
        let parent = self.load_session(session_id).await?;
        let msgs = self.deps.store.list_messages(session_id).await?;
        let idx = msgs
            .iter()
            .position(|m| m.id == message_id)
            .ok_or_else(|| PmError::NotFound(format!("message {message_id}")))?;
        let child = self
            .create_session(CreateSessionArgs {
                project_id: parent.project_id.clone(),
                parent_id: Some(parent.id.clone()),
                parent_message_id: Some(message_id.to_string()),
                title: Some(format!("{} (fork)", parent.title)),
                kind: Some(SessionKind::SubChat),
                target: Some(parent.target.clone()),
                compare_models: parent.compare_models.clone(),
                agent_profile_id: parent.agent_profile_id.clone(),
                cwd: parent.cwd.as_ref().map(|p| p.display().to_string()),
            })
            .await?;
        // The marks of the messages ("Stopped", the model that answered instead, the numbers under a reply) go with them,
        // each before its message: whoever reads the message also sees the mark.
        let mut marks = msgmeta::load_session(&*self.deps.store, &parent.id).await;
        for m in &msgs[..=idx] {
            let mut c = m.clone();
            c.id = new_id();
            if let Some(serde_json::Value::Object(facts)) = marks.remove(&m.id) {
                for (field, value) in facts {
                    msgmeta::put(&*self.deps.store, &child.id, &c.id, &field, value).await;
                }
            }
            self.deps.store.append_message(&child.id, &c).await?;
        }
        let (child, ()) = self.update_session(&child.id, |c| c.updated_at = now_ms()).await?;
        self.emit(AgentEvent::SessionUpdated { session: child.clone() });
        Ok(child)
    }

    // ---------------------------------------------------------------- runs

    /// Stop a run. `false`: it had already ended (or never existed), so nothing was stopped and no mark is stored; do
    /// not tell the user that it was.
    pub fn cancel(&self, run_id: &str) -> bool {
        // under the lock: `settle_stop` decides there whether a run ended on its own
        let runs = lock(&self.runs);
        let run = runs.get(run_id);
        if let Some(r) = run {
            r.cancel.cancel();
        }
        run.is_some()
    }

    /// Merge the grants kept in the store into memory (once per engine; retried after a store error). Grants made
    /// before this ran stay.
    pub(crate) async fn ensure_grants_loaded(&self) {
        let r = self
            .grants_loaded
            .get_or_try_init(|| async {
                let stored = self.deps.store.list_session_grants().await?;
                let mut map = lock(&self.session_allow);
                for g in stored {
                    map.entry(g.session_id.clone()).or_default().entry(g.grant_key.clone()).or_insert(g);
                }
                Ok::<(), PmError>(())
            })
            .await;
        if let Err(e) = r {
            tracing::warn!("standing grants could not be read from the store: {e}");
        }
    }

    /// Remember an "always allow" decision for the session and keep it in the store.
    pub(crate) async fn add_session_grant(&self, grant: SessionGrant) {
        lock(&self.session_allow).entry(grant.session_id.clone()).or_default().insert(grant.grant_key.clone(), grant.clone());
        if let Err(e) = self.deps.store.put_session_grant(&grant).await {
            tracing::warn!("standing grant {} of session {} is kept for this run only: {e}", grant.grant_key, grant.session_id);
        }
    }

    /// Whether `key` is a remembered grant of the session.
    pub(crate) async fn has_session_grant(&self, session_id: &str, key: &str) -> bool {
        self.ensure_grants_loaded().await;
        lock(&self.session_allow).get(session_id).is_some_and(|s| s.contains_key(key))
    }

    /// Count one call a standing grant let through (kept in the store, so the count survives a restart).
    pub(crate) async fn note_grant_use(&self, session_id: &str, key: &str) {
        let id = format!("{session_id}|{key}");
        let known = lock(&self.grant_use).get(&id).copied();
        let base = match known {
            Some(v) => v.0,
            None => self.stored_grant_use(session_id, key).await.0,
        };
        let (count, at) = {
            let mut m = lock(&self.grant_use);
            // another call may have counted meanwhile: never go backwards
            let cur = m.get(&id).map(|v| v.0).unwrap_or(base).max(base);
            let v = (cur + 1, now_ms());
            m.insert(id, v);
            v
        };
        let _ = self.deps.store.kv_set(&grant_use_key(session_id, key), &serde_json::json!({ "count": count, "lastUsedAt": at })).await;
    }

    async fn stored_grant_use(&self, session_id: &str, key: &str) -> (u64, Option<i64>) {
        match self.deps.store.kv_get(&grant_use_key(session_id, key)).await {
            Ok(Some(v)) => (v["count"].as_u64().unwrap_or(0), v["lastUsedAt"].as_i64()),
            _ => (0, None),
        }
    }

    /// How often a standing grant let a call through, and when it last did.
    pub async fn grant_usage(&self, session_id: &str, key: &str) -> (u64, Option<i64>) {
        if let Some((c, at)) = lock(&self.grant_use).get(&format!("{session_id}|{key}")).copied() {
            return (c, Some(at));
        }
        self.stored_grant_use(session_id, key).await
    }

    /// "Always allow" grants remembered for a session, as raw keys (`tool|Risk|scope`).
    pub async fn session_grants(&self, session_id: &str) -> Vec<String> {
        self.ensure_grants_loaded().await;
        let mut v: Vec<String> = lock(&self.session_allow).get(session_id).map(|s| s.keys().cloned().collect()).unwrap_or_default();
        v.sort();
        v
    }

    /// Every standing grant of every session, oldest first.
    pub async fn standing_grants(&self) -> Vec<SessionGrant> {
        self.ensure_grants_loaded().await;
        let mut v: Vec<SessionGrant> = lock(&self.session_allow).values().flat_map(|s| s.values().cloned()).collect();
        v.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.session_id.cmp(&b.session_id)).then_with(|| a.grant_key.cmp(&b.grant_key)));
        v
    }

    /// Forget one remembered grant, in memory and in the store. Returns whether it existed.
    pub async fn revoke_session_grant(&self, session_id: &str, key: &str) -> bool {
        self.ensure_grants_loaded().await;
        let in_memory = {
            let mut map = lock(&self.session_allow);
            let removed = map.get_mut(session_id).is_some_and(|s| s.remove(key).is_some());
            if map.get(session_id).is_some_and(|s| s.is_empty()) {
                map.remove(session_id);
            }
            removed
        };
        lock(&self.grant_use).remove(&format!("{session_id}|{key}"));
        let _ = self.deps.store.kv_delete(&grant_use_key(session_id, key)).await;
        let stored = match self.deps.store.delete_session_grant(session_id, key).await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("standing grant {key} of session {session_id} could not be removed from the store: {e}");
                false
            }
        };
        in_memory || stored
    }

    /// Forget every remembered grant that `gone` picks, in memory and in the store: all of them or, with an error, none.
    /// Returns them.
    pub async fn revoke_session_grants(&self, gone: impl Fn(&SessionGrant) -> bool + Send + Sync) -> PmResult<Vec<SessionGrant>> {
        self.ensure_grants_loaded().await;
        let store = &self.deps.store;
        let mut grants: Vec<SessionGrant> = store.list_session_grants().await?.into_iter().filter(|g| gone(g)).collect();
        // the store first: one that stayed there would be back after a restart
        let removed = async {
            for g in &grants {
                store.delete_session_grant(&g.session_id, &g.grant_key).await?;
            }
            match store.list_session_grants().await?.iter().any(&gone) {
                true => Err(PmError::Other("a grant is still in the store".into())),
                false => Ok(()),
            }
        };
        if let Err(e) = removed.await {
            for g in &grants {
                if let Err(e) = store.put_session_grant(g).await {
                    tracing::warn!("standing grant {} of session {} could not be put back: {e}", g.grant_key, g.session_id);
                }
            }
            return Err(e);
        }
        {
            let mut map = lock(&self.session_allow);
            for g in map.values().flat_map(|s| s.values()).filter(|g| gone(g)) {
                if !grants.iter().any(|x| x.session_id == g.session_id && x.grant_key == g.grant_key) {
                    grants.push(g.clone());
                }
            }
            for s in map.values_mut() {
                s.retain(|_, g| !gone(g));
            }
            map.retain(|_, s| !s.is_empty());
        }
        for g in &grants {
            lock(&self.grant_use).remove(&format!("{}|{}", g.session_id, g.grant_key));
            let _ = store.kv_delete(&grant_use_key(&g.session_id, &g.grant_key)).await;
        }
        Ok(grants)
    }

    pub fn cancel_session(&self, session_id: &str) {
        for r in lock(&self.runs).values().filter(|r| r.session_id == session_id) {
            r.cancel.cancel();
        }
    }

    pub fn active_runs(&self) -> Vec<(String, String)> {
        lock(&self.runs).iter().map(|(k, v)| (k.clone(), v.session_id.clone())).collect()
    }

    /// Runs without a window attached (automations, channel replies, webhooks, gateway calls):
    /// `(run id, session id, sub-agent depth)`. POLYMIND: access
    pub fn headless_runs(&self) -> Vec<(String, String, u32)> {
        lock(&self.runs).iter().filter(|(_, v)| v.headless).map(|(k, v)| (k.clone(), v.session_id.clone(), v.depth)).collect()
    }

    pub(crate) fn register_run(&self, run_id: &str, session: &SessionMeta, depth: u32, cancel: &CancellationToken, headless: bool) {
        lock(&self.runs).insert(
            run_id.to_string(),
            RunInfo { session_id: session.id.clone(), depth, cancel: cancel.clone(), headless, target: session.target.clone() },
        );
    }

    /// Persist a user message built from SendArgs (files read, images inlined).
    async fn build_user_message(&self, args: &SendArgs, text: &str) -> Message {
        let mut parts = vec![ContentPart::text(text)];
        for path in &args.attachments {
            let p = path.clone();
            // Read a bounded prefix only: a huge attachment (a log, a disk image) must not be loaded whole just to be clipped.
            let content = tokio::task::spawn_blocking(move || {
                use std::io::Read;
                let mut buf = Vec::new();
                let f = std::fs::File::open(&p)?;
                let total = f.metadata().map(|m| m.len()).unwrap_or(0);
                f.take(MAX_ATTACHMENT_READ).read_to_end(&mut buf)?;
                Ok::<_, std::io::Error>((buf, total))
            })
                .await
                .ok()
                .and_then(|r| r.ok());
            let body = match content {
                Some((buf, total)) => attachment_text(&buf, total),
                None => "[could not read this file]".into(),
            };
            parts.push(ContentPart::File { path: path.clone(), text: body });
        }
        for im in &args.images {
            parts.push(ContentPart::Image { media_type: im.media_type.clone(), data_base64: im.data_base64.clone() });
        }
        Message::new(Role::User, parts)
    }

    /// Start a run in the background and return its id.
    pub(crate) fn launch(self: &Arc<Self>, session: &SessionMeta, mut rp: agentloop::RunParams) -> String {
        let run_id = rp.run_id.clone();
        self.register_run(&run_id, session, rp.depth, &rp.cancel, rp.headless);
        rp.session_id = session.id.clone();
        let e = self.clone();
        tokio::spawn(async move {
            e.run_agent(rp).await;
        });
        run_id
    }

    pub async fn send(self: &Arc<Self>, args: SendArgs) -> PmResult<String> {
        self.send_as(args, new_id()).await
    }

    /// [`Engine::send`] with a run id the caller chose ([`new_id`]), so it can tell this run's events from those of
    /// another run of the chat before `send` returned.
    pub async fn send_as(self: &Arc<Self>, args: SendArgs, run_id: String) -> PmResult<String> {
        let mut session = self.load_session(&args.session_id).await?;
        if let Some(m) = args.mode {
            if m != session.mode {
                self.set_mode(&session.id, m).await?;
                session.mode = m;
            }
        }
        let cancel = CancellationToken::new();
        let mut text = args.text.clone();

        // slash commands
        let mut action = None;
        if text.trim_start().starts_with('/') {
            match self.interpret_slash(&session, &text).await {
                slash::Slash::NotCommand => {}
                slash::Slash::Replace(t) => text = t,
                slash::Slash::Note(level, note) => {
                    // `/plan` and `/act` changed the stored mode: the run reports the mode the chat is in now
                    let fresh = self.load_session(&session.id).await.unwrap_or(session);
                    self.emit_instant_run(&run_id, &fresh, Some((level, note)));
                    return Ok(run_id);
                }
                slash::Slash::Action(a) => action = Some(a),
            }
        }
        if let Some(a) = action {
            let mut rp = agentloop::RunParams::new(run_id.clone(), session.id.clone(), cancel.clone());
            rp.depth = 0;
            self.register_run(&run_id, &session, 0, &cancel, false);
            let e = self.clone();
            let s = session.clone();
            let turkish = args.turkish;
            tokio::spawn(async move { e.run_slash_action(rp, s, a, turkish).await });
            return Ok(run_id);
        }

        let mut rp = agentloop::RunParams::new(run_id, session.id.clone(), cancel);
        rp.target_override = args.target.clone();
        let fan = self.who_answers(&session, &text, &mut rp).await;

        let user_msg = self.build_user_message(&args, &text).await;
        self.deps.store.append_message(&session.id, &user_msg).await?;
        self.emit(AgentEvent::MessageCompleted { session_id: session.id.clone(), message: user_msg });
        // only the time: `session` was read a while ago, and another window may have changed the chat since
        if let Ok((fresh, ())) = self.update_session(&session.id, |s| s.updated_at = now_ms()).await {
            session = fresh;
        }

        Ok(self.launch_for(&session, rp, fan))
    }

    /// Who answers the user message `text`: leading `@mentions` (one sets the model or agent of the run, several answer
    /// side by side), the models of a Compare chat, and a hint about models named later in the text. Fills `rp` and
    /// returns the side-by-side answers (none = one normal run). A new message and one that is answered again both
    /// pass here, so a retry asks the same models.
    async fn who_answers(&self, session: &SessionMeta, text: &str, rp: &mut agentloop::RunParams) -> Vec<FanTarget> {
        let agents = self.deps.store.list_agents().await.unwrap_or_default();
        let cfg = self.config();
        let mp = mentions::parse(text, &cfg.aliases, &agents);
        let mut fan: Vec<FanTarget> = Vec::new();
        let mut hints: Vec<String> = Vec::new();
        if mp.leading.len() >= 2 && !mentions::asks_to_consult(&mp.rest) {
            for m in &mp.leading {
                fan.push((m.target(), m.profile(), m.handle().to_string()));
            }
        } else if let Some(first) = mp.leading.first() {
            if rp.target_override.is_none() {
                rp.target_override = Some(first.target());
            }
            rp.profile = first.profile();
            for m in mp.leading.iter().skip(1) {
                hints.push(m.handle().to_string());
            }
        }
        if fan.is_empty() && session.kind == SessionKind::Compare && !session.compare_models.is_empty() && mp.leading.is_empty() {
            for m in &session.compare_models {
                fan.push((RouteTarget::Model { model: m.clone(), fallbacks: vec![] }, None, m.to_string()));
            }
        }
        for m in &mp.inline {
            hints.push(m.handle().to_string());
        }
        if !hints.is_empty() {
            let mut lines = vec!["The user mentioned other models/agents in this message. If the request involves them, consult them with `ask_model` (or `spawn_agent` for agents):".to_string()];
            for h in &hints {
                if let Some(m) = mentions::lookup(h, &cfg.aliases, &agents) {
                    lines.push(format!("- @{} -> {:?}", h, m.target()));
                }
            }
            rp.extra_system = Some(lines.join("\n"));
        }
        fan
    }

    /// [`Engine::launch`], or the side-by-side answers when `fan` names any.
    fn launch_for(self: &Arc<Self>, session: &SessionMeta, rp: agentloop::RunParams, fan: Vec<FanTarget>) -> String {
        if fan.is_empty() {
            return self.launch(session, rp);
        }
        let run_id = rp.run_id.clone();
        self.register_run(&run_id, session, 0, &rp.cancel, false);
        let (e, s) = (self.clone(), session.clone());
        tokio::spawn(async move { e.run_fanout(rp, s, fan).await });
        run_id
    }

    /// Drop everything after the user message `msgs[idx]`, which is about to be answered again.
    async fn rewind_to(&self, session_id: &str, msgs: &[Message], idx: usize) -> PmResult<()> {
        // A summary that covers messages about to be dropped would bring them back into the model's context.
        if let Some(sum) = compact::load_summary(&self.deps.store, session_id).await {
            if !msgs[..idx].iter().any(|m| m.id == sum.upto) {
                let _ = compact::clear_summary(&self.deps.store, session_id).await;
            }
        }
        self.deps.store.truncate_after(session_id, &msgs[idx].id).await?;
        msgmeta::clear_unanswered(&*self.deps.store, session_id, &msgs[idx].id).await;
        Ok(())
    }

    /// A run that only answers with a short note (slash command help, usage, errors). The note comes after the run
    /// started, so the UI attaches it to this run (and so to this chat), never to another chat's run.
    fn emit_instant_run(&self, run_id: &str, session: &SessionMeta, note: Option<(NoticeLevel, String)>) {
        self.emit(AgentEvent::RunStarted {
            run_id: run_id.to_string(),
            session_id: session.id.clone(),
            model: None,
            parent_run_id: None,
            agent: None,
            mode: session.mode,
        });
        if let Some((level, message)) = note {
            self.notice(&session.id, Some(run_id), level, message);
        }
        self.emit(AgentEvent::RunFinished {
            run_id: run_id.to_string(),
            session_id: session.id.clone(),
            stop_reason: StopReason::EndTurn,
            error: None,
            usage: None,
        });
    }

    pub async fn edit_and_resend(self: &Arc<Self>, session_id: &str, message_id: &str, text: &str) -> PmResult<String> {
        let session = self.load_session(session_id).await?;
        self.ensure_idle(session_id)?;
        let msgs = self.deps.store.list_messages(session_id).await?;
        let idx = msgs
            .iter()
            .position(|m| m.id == message_id)
            .ok_or_else(|| PmError::NotFound(format!("message {message_id}")))?;
        if msgs[idx].role != Role::User {
            return Err(PmError::Invalid("only user messages can be edited".into()));
        }
        // the new run's id is known before the warnings below, so they show in that run
        let run_id = new_id();
        // restore files to the state before the edited message
        let cfg = self.config();
        if let (true, Some(cp), Some(cwd)) = (cfg.checkpoints_enabled, &self.deps.checkpointer, &session.cwd) {
            let before: HashSet<&str> = msgs[..idx].iter().map(|m| m.id.as_str()).collect();
            let cps = self.deps.store.list_checkpoints(session_id).await.unwrap_or_default();
            if cps.iter().any(|c| !before.contains(c.message_id.as_str())) {
                // The state to go back to: the last snapshot before the edited message, else the "before <tool>"
                // baseline taken right before the first change after it (the first edit of a chat has no earlier one).
                let prev = cps.iter().filter(|c| before.contains(c.message_id.as_str())).max_by_key(|c| c.created_at).or_else(|| {
                    cps.iter()
                        .filter(|c| !before.contains(c.message_id.as_str()))
                        .min_by_key(|c| c.created_at)
                        .filter(|c| c.label.as_deref().is_some_and(|l| l.starts_with("before ")))
                });
                match prev {
                    Some(prev) => {
                        if let Err(e) = cp.restore(cwd, prev).await {
                            self.notice(session_id, Some(&run_id), NoticeLevel::Warn, format!("Could not restore files before edit: {e}"));
                        }
                    }
                    None => self.notice(session_id, Some(&run_id), NoticeLevel::Warn, "Files changed after this message were not restored: no checkpoint from before them exists."),
                }
            }
        }
        self.rewind_to(session_id, &msgs, idx).await?;
        let mut m = msgs[idx].clone();
        let mut parts = vec![ContentPart::text(text)];
        parts.extend(m.parts.iter().filter(|p| !matches!(p, ContentPart::Text { .. })).cloned());
        m.parts = parts;
        self.deps.store.update_message(session_id, &m).await?;
        self.emit(AgentEvent::MessageCompleted { session_id: session_id.to_string(), message: m });
        let mut rp = agentloop::RunParams::new(run_id, session_id.to_string(), CancellationToken::new());
        let fan = self.who_answers(&session, text, &mut rp).await;
        Ok(self.launch_for(&session, rp, fan))
    }

    /// Answer the last user message again: what follows it is dropped. The models it names (`@model`, a Compare chat,
    /// `/council`, a team) are asked again; `target` asks that one model instead. Nothing is dropped when a member of the
    /// team no longer exists.
    pub async fn regenerate(self: &Arc<Self>, session_id: &str, target: Option<RouteTarget>) -> PmResult<String> {
        self.regenerate_as(session_id, target, new_id()).await
    }

    /// [`Engine::regenerate`] with a run id the caller chose, like [`Engine::send_as`].
    pub async fn regenerate_as(self: &Arc<Self>, session_id: &str, target: Option<RouteTarget>, run_id: String) -> PmResult<String> {
        let session = self.load_session(session_id).await?;
        self.ensure_idle(session_id)?;
        let msgs = self.deps.store.list_messages(session_id).await?;
        let last_user = msgs
            .iter()
            .rposition(|m| m.role == Role::User)
            .ok_or_else(|| PmError::Invalid("nothing to regenerate".into()))?;
        let team = if target.is_none() { self.stored_team(session_id, &msgs[last_user]).await? } else { None };
        self.rewind_to(session_id, &msgs, last_user).await?;
        let mut rp = agentloop::RunParams::new(run_id, session_id.to_string(), CancellationToken::new());
        if target.is_some() {
            rp.target_override = target;
            return Ok(self.launch(&session, rp));
        }
        let text = msgs[last_user].text();
        let stored = Some(msgs[last_user].id.clone());
        // `/council` is the only command stored as it was typed; a team task has its team stored beside it
        let action = match (team, text.strip_prefix(slash::COUNCIL_PREFIX)) {
            (Some(args), _) => Some(slash::SlashAction::Team { args, stored }),
            (None, Some(question)) => Some(slash::SlashAction::Council { question: question.to_string(), stored }),
            (None, None) => None,
        };
        if let Some(action) = action {
            let run_id = rp.run_id.clone();
            self.register_run(&run_id, &session, 0, &rp.cancel, false);
            let e = self.clone();
            tokio::spawn(async move { e.run_slash_action(rp, session, action, false).await });
            return Ok(run_id);
        }
        let fan = self.who_answers(&session, &text, &mut rp).await;
        Ok(self.launch_for(&session, rp, fan))
    }

    /// Waits (bounded) until no run of the session is registered any more.
    pub async fn wait_session_idle(&self, session_id: &str, max: std::time::Duration) {
        let until = std::time::Instant::now() + max;
        while lock(&self.runs).values().any(|r| r.session_id == session_id) && std::time::Instant::now() < until {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    fn ensure_idle(&self, session_id: &str) -> PmResult<()> {
        if lock(&self.runs).values().any(|r| r.session_id == session_id) {
            return Err(PmError::Invalid("a run is still active in this session; cancel it first".into()));
        }
        Ok(())
    }

    pub async fn restore_checkpoint(&self, checkpoint_id: &str, session_id: &str, mode: RestoreMode) -> PmResult<()> {
        let session = self.load_session(session_id).await?;
        let cp = self
            .deps
            .store
            .list_checkpoints(session_id)
            .await?
            .into_iter()
            .find(|c| c.id == checkpoint_id)
            .ok_or_else(|| PmError::NotFound(format!("checkpoint {checkpoint_id}")))?;
        if matches!(mode, RestoreMode::Files | RestoreMode::FilesAndTask) {
            let (Some(cpr), Some(cwd)) = (&self.deps.checkpointer, &session.cwd) else {
                return Err(PmError::Invalid("checkpoints are not available for this session".into()));
            };
            cpr.restore(cwd, &cp).await?;
        }
        if matches!(mode, RestoreMode::Task | RestoreMode::FilesAndTask) {
            self.cancel_session(session_id);
            // A cancelled run still stores its partial answer on the way out; truncating before it has left would
            // leave that answer after the restored point.
            self.wait_session_idle(session_id, std::time::Duration::from_secs(5)).await;
            self.deps.store.truncate_after(session_id, &cp.message_id).await?;
            let _ = compact::clear_summary(&self.deps.store, session_id).await;
        }
        self.notice(session_id, None, NoticeLevel::Info, "Checkpoint restored");
        Ok(())
    }

    pub async fn slash_commands(&self, cwd: Option<&Path>) -> Vec<SlashCommand> {
        slash::all_commands(self, cwd.map(Path::to_path_buf)).await
    }

    pub async fn skills(&self, cwd: Option<&Path>) -> Vec<Skill> {
        let (c, h) = (cwd.map(Path::to_path_buf), self.home());
        tokio::task::spawn_blocking(move || context::discover_skills(c.as_deref(), h.as_deref())).await.unwrap_or_default()
    }

    /// Run a prompt without a UI (automations, channels, gateway) with the restricted
    /// [`headless_default_policy`] (read project only, no network).
    pub async fn run_headless(
        self: &Arc<Self>,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
    ) -> PmResult<(String, String)> {
        self.run_headless_with(prompt, target, agent_profile_id, cwd, session_id, None).await
    }

    /// Like [`Engine::run_headless`] with an explicit permission policy (an automation that opted in to
    /// more). `None` = [`headless_default_policy`]. `yolo` is ignored, `Dangerous` is always refused, and
    /// without a `cwd` the run works in a scratch directory, never in the process working directory.
    pub async fn run_headless_with(
        self: &Arc<Self>,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<(String, String)> {
        let out = self.run_headless_outcome(prompt, target, agent_profile_id, cwd, session_id, policy).await?;
        Ok((out.session_id, out.text))
    }

    /// Like [`Engine::run_headless_with`], and says whether the run was stopped (cancelled) before it finished: a
    /// stopped run is not a normal (empty or partial) answer.
    pub async fn run_headless_outcome(
        self: &Arc<Self>,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<HeadlessOutcome> {
        self.run_headless_outcome_reporting(prompt, target, agent_profile_id, cwd, session_id, policy, |_| {}).await
    }

    /// Like [`Engine::run_headless_outcome`], and calls `on_session` with the run's chat id once the run is registered
    /// (it shows in [`Engine::headless_runs`]) and before the model is asked, so a caller knows which windowless run
    /// is its own without matching titles (S2-139).
    #[allow(clippy::too_many_arguments)]
    pub async fn run_headless_outcome_reporting(
        self: &Arc<Self>,
        prompt: &str,
        target: Option<RouteTarget>,
        agent_profile_id: Option<&str>,
        cwd: Option<PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
        on_session: impl FnOnce(&str) + Send,
    ) -> PmResult<HeadlessOutcome> {
        let mut policy = policy.unwrap_or_else(headless_default_policy);
        policy.yolo = false;
        let cwd = cwd.filter(|p| !p.as_os_str().is_empty());
        let profile = match agent_profile_id {
            Some(k) => self.find_profile(k).await,
            None => None,
        };
        let session = match session_id {
            Some(id) => {
                self.load_session(&id).await?;
                self.before_continued_run(&id).await?;
                // (the hook may have changed its rules)
                self.load_session(&id).await?
            }
            None => {
                self.create_session(CreateSessionArgs {
                    // `None` (a sign of a secret in it): the neutral name stays
                    title: safe_title(prompt),
                    target: target.clone().or_else(|| profile.as_ref().map(|p| p.target.clone())),
                    agent_profile_id: profile.as_ref().map(|p| p.id.clone()),
                    cwd: cwd.map(|p| p.display().to_string()),
                    ..Default::default()
                })
                .await?
            }
        };
        let m = Message::user_text(prompt);
        self.deps.store.append_message(&session.id, &m).await?;
        let cancel = CancellationToken::new();
        let run_id = new_id();
        let mut rp = agentloop::RunParams::new(run_id.clone(), session.id.clone(), cancel.clone());
        rp.target_override = target.or_else(|| profile.as_ref().map(|p| p.target.clone()));
        rp.profile = profile;
        rp.headless = true;
        self.register_run(&run_id, &session, 0, &cancel, true);
        lock(&self.headless_policy).insert(run_id.clone(), policy);
        on_session(&session.id);
        let out = self.run_agent(rp).await;
        lock(&self.headless_policy).remove(&run_id);
        let cancelled = out.stop == StopReason::Cancelled;
        match out.error {
            Some(e) if out.text.is_empty() && !cancelled => Err(PmError::Other(e)),
            _ => Ok(HeadlessOutcome { session_id: session.id, text: out.text, cancelled, run_id }),
        }
    }
}
