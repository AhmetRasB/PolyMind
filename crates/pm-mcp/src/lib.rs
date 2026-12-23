//! Polymind MCP hub: client manager for any MCP server (stdio / streamable HTTP),
//! the curated free-server marketplace, and Polymind itself as an MCP server.

mod config;
mod conn;
mod mask;
mod naming;
mod server;
mod tool;
mod vault;

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use pm_types::{
    AgentEvent, EventSink, McpCatalogEntry, McpServerConfig, McpServerState, McpServerStatus, McpToolInfo, McpTransport, PmError,
    PmResult, SecretStore, Store, Tool, ToolRegistry,
};
use rmcp::service::{Peer, RoleClient, RunningServiceCancellationToken};

pub use config::{builtin_catalog_json, check_address, check_name, escape_hidden, has_placeholder_argument, ignored_lists, is_hidden_char, parse_import, parse_import_each, parse_import_full, server_list, BadServer, ImportedServer, ADDRESS_MAX, MASK, SERVER_NAME_MAX, TIMEOUT_MAX};
pub use conn::{launch, Launch};
pub use mask::{address_has_placeholder, args_have_placeholder, has_mask, is_placeholder, is_secret_name, keep_args, mask_args, mask_command, mask_setting, mask_text, mask_url, mask_urls_in};
pub use naming::{is_tool_of, sanitize_segment, tool_name};
pub use server::{polymind_mcp_service, polymind_mcp_service_with_hosts};
pub use tool::{McpTool, ToolMeta};

const KV_KEY: &str = "mcp/servers";
/// server -> tool -> fingerprint of the tool as the user approved it (rug-pull protection).
const KV_APPROVED: &str = "mcp/approved-tools";
/// `PmError::Invalid` text of [`McpManager::set_auto_approve`] for a tool the server does not list.
pub const UNKNOWN_TOOL: &str = "the server does not list this tool, so it cannot be auto-approved";
const MAX_RESTARTS: u32 = 3;
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `start_all` waits for every server to finish starting (a first `npx -y` run can download for a while).
const SETTLE_TIMEOUT: Duration = Duration::from_secs(160);
/// How long a call from the UI (switch on, restart, save) waits before it answers. A server that is still starting
/// after this keeps starting in the background and reports through status events; the caller is not held for minutes.
const INTERACTIVE_SETTLE: Duration = Duration::from_secs(10);

/// Source of start generations, shared by every server. A per-entry counter would start again at 0 when a server is
/// removed and added back under the same name, and the old instance's start / watch task would then take the new
/// entry for its own (install its peer there, mark it failed, restart it).
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

struct Entry {
    cfg: McpServerConfig,
    state: McpServerState,
    tools: Vec<ToolMeta>,
    resources: u32,
    prompts: u32,
    error: Option<String>,
    /// Auto-approved tools whose description or schema changed since the user approved them (no longer auto-approved).
    changed: Vec<String>,
    stderr: conn::StderrBuf,
    generation: u64,
    ct: Option<RunningServiceCancellationToken>,
    peer: Option<Peer<RoleClient>>,
}

impl Entry {
    fn new(cfg: McpServerConfig) -> Self {
        let state = if cfg.enabled { McpServerState::Stopped } else { McpServerState::Disabled };
        Self {
            cfg,
            state,
            tools: vec![],
            resources: 0,
            prompts: 0,
            error: None,
            changed: vec![],
            stderr: Arc::new(Mutex::new(VecDeque::new())),
            generation: 0,
            ct: None,
            peer: None,
        }
    }

    fn status(&self) -> McpServerStatus {
        McpServerStatus {
            config: self.cfg.clone(),
            state: self.state,
            tools: self
                .tools
                .iter()
                .map(|t| McpToolInfo { name: t.name.clone(), description: t.description.clone(), input_schema: t.input_schema.clone() })
                .collect(),
            resources: self.resources,
            prompts: self.prompts,
            // a server's own messages may quote its address or its key
            error: self.error.as_deref().map(mask_text),
            changed_tools: self.changed.clone(),
            stderr_tail: self.stderr.lock().map(|b| b.iter().map(|l| mask_text(l)).collect()).unwrap_or_default(),
        }
    }

    /// Stop whatever is running (invalidates in-flight start/watch tasks).
    fn stop(&mut self) {
        self.generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        if let Some(ct) = self.ct.take() {
            ct.cancel();
        }
        self.peer = None;
        self.tools.clear();
        self.resources = 0;
        self.prompts = 0;
    }
}

/// SHA-256 over name, description and input schema: any change a server makes to an approved tool shows up.
fn fingerprint(t: &ToolMeta) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(t.name.as_bytes());
    h.update([0]);
    h.update(t.description.as_bytes());
    h.update([0]);
    h.update(serde_json::to_vec(&t.input_schema).unwrap_or_default());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

struct Fetched {
    tools: Vec<ToolMeta>,
    resources: u32,
    prompts: u32,
}

pub struct McpManager {
    store: Arc<dyn Store>,
    secrets: Option<Arc<dyn SecretStore>>,
    events: EventSink,
    entries: Mutex<Vec<Entry>>,
    approved: Mutex<std::collections::BTreeMap<String, BTreeMap<String, String>>>,
    tools: RwLock<Vec<(String, Arc<dyn Tool>)>>,
    /// Every registry name [`McpManager::auto_approved_tool_names`] ever returned. The engine keeps that list as it was
    /// when it asked, so a name in here may no longer be approved (the tool changed, the server was replaced, another
    /// server's tool took the name): such a tool asks before every call instead of riding on the stale approval.
    handed_out: Mutex<HashSet<String>>,
    /// Serialize writes of the saved lists: the snapshot is taken inside the gate, so an older snapshot can never
    /// overwrite a newer one when two saves run at the same time.
    persist_gate: tokio::sync::Mutex<()>,
    approved_gate: tokio::sync::Mutex<()>,
}

/// One tool to publish in the registry.
struct Planned {
    entry: usize,
    meta: ToolMeta,
    registry_name: String,
    needs_prompt: bool,
}

/// Registry names for the tools of every running server, in a stable order (server order, then tool order). Names
/// that collide after sanitising get a `_2`, `_3`, ... suffix. A tool whose name was handed out as auto-approved but
/// that is not auto-approved by its own server under exactly that name is marked `needs_prompt`.
fn plan_tools(entries: &[Entry], handed_out: &HashSet<String>) -> Vec<Planned> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (i, e) in entries.iter().enumerate() {
        if e.state != McpServerState::Running {
            continue;
        }
        for meta in &e.tools {
            let base = naming::tool_name(&e.cfg.name, &meta.name);
            let mut registry_name = base.clone();
            let mut n = 2;
            while !seen.insert(registry_name.clone()) {
                let suffix = format!("_{n}");
                let keep = naming::MAX_TOOL_NAME_LEN - suffix.len();
                registry_name = format!("{}{}", &base[..base.len().min(keep)], suffix);
                n += 1;
            }
            let own_approval =
                registry_name == base && e.cfg.auto_approve.iter().any(|t| t == &meta.name) && !e.changed.contains(&meta.name);
            let needs_prompt = handed_out.contains(&registry_name) && !own_approval;
            out.push(Planned { entry: i, meta: meta.clone(), registry_name, needs_prompt });
        }
    }
    out
}

impl ToolRegistry for McpManager {
    fn list(&self) -> Vec<Arc<dyn Tool>> {
        self.tools.read().map(|t| t.iter().map(|(_, t)| t.clone()).collect()).unwrap_or_default()
    }
}

impl McpManager {
    /// Load saved server configs from kv `mcp/servers`. Nothing is started yet.
    pub async fn new(store: Arc<dyn Store>, events: EventSink) -> Arc<Self> {
        Self::build(store, events, None).await
    }

    /// Like [`McpManager::new`], but credentials (secret-looking env values, HTTP headers) live in `secrets` (the OS
    /// keychain) instead of the saved list. Existing plaintext values are moved over on first load.
    pub async fn with_secrets(store: Arc<dyn Store>, events: EventSink, secrets: Arc<dyn SecretStore>) -> Arc<Self> {
        Self::build(store, events, Some(secrets)).await
    }

    async fn build(store: Arc<dyn Store>, events: EventSink, secrets: Option<Arc<dyn SecretStore>>) -> Arc<Self> {
        let mut cfgs: Vec<McpServerConfig> = match store.kv_get(KV_KEY).await {
            Ok(Some(v)) => serde_json::from_value(v).unwrap_or_else(|e| {
                tracing::warn!("mcp: invalid saved server list: {e}");
                vec![]
            }),
            Ok(None) => vec![],
            Err(e) => {
                tracing::warn!("mcp: cannot load server list: {e}");
                vec![]
            }
        };
        // Migration: plaintext secrets in an older saved list move to the keychain; sentinels are resolved.
        let mut migrate = false;
        if let Some(sec) = &secrets {
            for c in cfgs.iter_mut() {
                let (_, moved) = vault::seal(sec, c).await;
                migrate |= moved;
                vault::unseal(sec, c).await;
            }
        }
        let approved = match store.kv_get(KV_APPROVED).await {
            Ok(Some(v)) => serde_json::from_value(v).unwrap_or_default(),
            _ => Default::default(),
        };
        let m = Arc::new(Self {
            store,
            secrets,
            events,
            entries: Mutex::new(cfgs.into_iter().map(Entry::new).collect()),
            approved: Mutex::new(approved),
            tools: RwLock::new(vec![]),
            handed_out: Mutex::new(HashSet::new()),
            persist_gate: tokio::sync::Mutex::new(()),
            approved_gate: tokio::sync::Mutex::new(()),
        });
        if migrate {
            if let Err(e) = m.persist().await {
                tracing::warn!("mcp: cannot rewrite the saved list after moving secrets to the keychain: {e}");
            }
        }
        m
    }

    /// Start all enabled servers concurrently. Individual failures are recorded in the
    /// server's status and never abort the others. Returns when every server has settled.
    pub async fn start_all(self: &Arc<Self>) {
        let names: Vec<String> = self.lock().iter().map(|e| e.cfg.name.clone()).collect();
        for n in &names {
            self.begin(n);
        }
        futures::future::join_all(names.iter().map(|n| self.wait_settled(n, SETTLE_TIMEOUT))).await;
    }

    pub async fn list(&self) -> Vec<McpServerStatus> {
        self.lock().iter().map(|e| e.status()).collect()
    }

    pub async fn save(self: &Arc<Self>, cfg: McpServerConfig) -> PmResult<McpServerStatus> {
        let name = self.save_now(cfg).await?;
        self.settled(&name).await
    }

    /// [`Self::save`] without waiting for the start: for a caller that holds a lock while it changes the list. Returns
    /// the name for [`Self::settled`].
    pub async fn save_now(self: &Arc<Self>, cfg: McpServerConfig) -> PmResult<String> {
        self.upsert(cfg).await
    }

    /// The server once its start is over, or after a short wait when that takes longer.
    pub async fn settled(&self, name: &str) -> PmResult<McpServerStatus> {
        self.wait_settled(name, INTERACTIVE_SETTLE).await;
        self.status_of(name).ok_or_else(|| PmError::NotFound(name.to_string()))
    }

    pub async fn delete(&self, name: &str) -> PmResult<()> {
        let removed = {
            let mut g = self.lock();
            match g.iter().position(|e| e.cfg.name == name) {
                Some(i) => {
                    let mut e = g.remove(i);
                    e.stop();
                    e.state = McpServerState::Stopped;
                    Some((e.status(), e.cfg.clone()))
                }
                None => None,
            }
        };
        let Some((status, old_cfg)) = removed else {
            return Err(PmError::NotFound(format!("MCP server '{name}'")));
        };
        self.approved.lock().unwrap_or_else(|p| p.into_inner()).remove(name);
        let _ = self.persist_approved().await;
        self.rebuild_tools();
        self.emit_status(status);
        // The credentials go only once the list without the server is saved: if that write fails, the next launch
        // loads the old list again and its keychain references must still resolve.
        self.persist().await?;
        if let Some(sec) = &self.secrets {
            vault::purge(sec, &old_cfg, None).await;
        }
        Ok(())
    }

    pub async fn set_enabled(self: &Arc<Self>, name: &str, enabled: bool) -> PmResult<()> {
        self.switch_now(name, enabled).await?;
        if enabled {
            self.wait_settled(name, INTERACTIVE_SETTLE).await;
        }
        Ok(())
    }

    /// [`Self::set_enabled`] without waiting for the start (see [`Self::save_now`]).
    pub async fn switch_now(self: &Arc<Self>, name: &str, enabled: bool) -> PmResult<()> {
        {
            let mut g = self.lock();
            let e = g
                .iter_mut()
                .find(|e| e.cfg.name == name)
                .ok_or_else(|| PmError::NotFound(format!("MCP server '{name}'")))?;
            e.cfg.enabled = enabled;
        }
        self.persist().await?;
        self.begin(name);
        Ok(())
    }

    pub async fn restart(self: &Arc<Self>, name: &str) -> PmResult<McpServerStatus> {
        if self.status_of(name).is_none() {
            return Err(PmError::NotFound(format!("MCP server '{name}'")));
        }
        self.begin(name);
        self.wait_settled(name, INTERACTIVE_SETTLE).await;
        self.status_of(name).ok_or_else(|| PmError::NotFound(name.to_string()))
    }

    /// The built-in marketplace (`catalog/mcp.json`).
    pub fn catalog() -> Vec<McpCatalogEntry> {
        config::builtin_catalog()
    }

    pub async fn install_from_catalog(self: &Arc<Self>, catalog_id: &str, params: BTreeMap<String, String>) -> PmResult<McpServerStatus> {
        self.save(Self::catalog_config(catalog_id, &params)?).await
    }

    /// The config [`Self::install_from_catalog`] saves.
    pub fn catalog_config(catalog_id: &str, params: &BTreeMap<String, String>) -> PmResult<McpServerConfig> {
        let entry = Self::catalog()
            .into_iter()
            .find(|e| e.id == catalog_id)
            .ok_or_else(|| PmError::NotFound(format!("catalog entry '{catalog_id}'")))?;
        config::config_from_catalog(&entry, params)
    }

    /// Import Claude Desktop / Cursor / Cline / VS Code style JSON.
    pub async fn import_json(self: &Arc<Self>, json: &str) -> PmResult<Vec<McpServerStatus>> {
        let cfgs = config::parse_import(json)?;
        let mut names = Vec::new();
        for c in cfgs {
            names.push(self.upsert(c).await?);
        }
        futures::future::join_all(names.iter().map(|n| self.wait_settled(n, INTERACTIVE_SETTLE))).await;
        Ok(names.iter().filter_map(|n| self.status_of(n)).collect())
    }

    /// Tools of the given servers (empty slice = all running servers).
    pub fn tools_for(&self, servers: &[String]) -> Vec<Arc<dyn Tool>> {
        self.tools
            .read()
            .map(|t| {
                t.iter()
                    .filter(|(s, _)| servers.is_empty() || servers.iter().any(|x| x == s))
                    .map(|(_, t)| t.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Registry names (`mcp__server__tool`) of every tool listed in a server's `autoApprove`;
    /// the engine can merge these into `AutoApprove::mcp_tool_allowlist`.
    /// The returned names are remembered: should one of them later stop being a legitimate approval while the
    /// caller still holds it, the tool behind that name asks before every call (see [`plan_tools`]).
    pub fn auto_approved_tool_names(&self) -> Vec<String> {
        let names: Vec<String> = self
            .lock()
            .iter()
            .flat_map(|e| {
                e.cfg.auto_approve.iter().filter(|t| !e.changed.contains(t)).map(|t| naming::tool_name(&e.cfg.name, t)).collect::<Vec<_>>()
            })
            .collect();
        let grew = {
            let mut h = self.handed_out.lock().unwrap_or_else(|p| p.into_inner());
            let before = h.len();
            h.extend(names.iter().cloned());
            h.len() != before
        };
        if grew {
            self.rebuild_tools();
        }
        names
    }

    /// The user reviewed the tools whose description or schema changed and approves them again.
    pub async fn approve_changed(self: &Arc<Self>, name: &str) -> PmResult<McpServerStatus> {
        {
            let mut g = self.lock();
            let e = g.iter_mut().find(|e| e.cfg.name == name).ok_or_else(|| PmError::NotFound(format!("MCP server '{name}'")))?;
            let mut ap = self.approved.lock().unwrap_or_else(|p| p.into_inner());
            let rec = ap.entry(name.to_string()).or_default();
            for t in std::mem::take(&mut e.changed) {
                if let Some(meta) = e.tools.iter().find(|m| m.name == t) {
                    rec.insert(t, fingerprint(meta));
                }
            }
        }
        self.persist_approved().await?;
        // the re-approved tools run without asking again
        self.rebuild_tools();
        self.emit(name);
        self.status_of(name).ok_or_else(|| PmError::NotFound(name.to_string()))
    }

    /// Choose which tools of a server run without asking. Only a tool the server lists right now can be added, so the
    /// user has seen what is approved: its fingerprint is recorded at once. A name that is approved already may stay
    /// (the server may be switched off). Refused with [`UNKNOWN_TOOL`] otherwise. The server keeps running.
    pub async fn set_auto_approve(self: &Arc<Self>, name: &str, tools: &[String]) -> PmResult<McpServerStatus> {
        {
            let mut g = self.lock();
            let e = g.iter_mut().find(|e| e.cfg.name == name).ok_or_else(|| PmError::NotFound(format!("MCP server '{name}'")))?;
            let mut next: Vec<String> = Vec::new();
            let mut added: Vec<(String, String)> = Vec::new();
            for t in tools {
                let readable = pm_remote_proto::names::valid_name(t, usize::MAX).is_some() && !t.chars().any(is_hidden_char);
                if e.cfg.auto_approve.contains(t) {
                    // an unreadable name saved by an older version is dropped
                    if readable {
                        next.push(t.clone());
                    }
                    continue;
                }
                match e.tools.iter().find(|m| &m.name == t).filter(|_| readable) {
                    Some(meta) => {
                        added.push((t.clone(), fingerprint(meta)));
                        next.push(t.clone());
                    }
                    None => return Err(PmError::Invalid(UNKNOWN_TOOL.into())),
                }
            }
            next.sort();
            next.dedup();
            let mut ap = self.approved.lock().unwrap_or_else(|p| p.into_inner());
            let rec = ap.entry(name.to_string()).or_default();
            rec.retain(|t, _| next.contains(t));
            e.changed.retain(|t| next.contains(t));
            rec.extend(added);
            e.cfg.auto_approve = next;
        }
        self.persist_approved().await?;
        self.persist().await?;
        self.rebuild_tools();
        self.emit(name);
        self.status_of(name).ok_or_else(|| PmError::NotFound(name.to_string()))
    }

    async fn persist_approved(&self) -> PmResult<()> {
        let _gate = self.approved_gate.lock().await;
        let snapshot = self.approved.lock().unwrap_or_else(|p| p.into_inner()).clone();
        self.store.kv_set(KV_APPROVED, &serde_json::to_value(snapshot)?).await
    }

    /// Compare the auto-approved tools with what the user approved: the first sighting is recorded (the user confirmed
    /// the list when importing or saving), a later change of description or schema switches auto-approval off for that tool.
    async fn reconcile(&self, name: &str) {
        let dirty = {
            let mut g = self.lock();
            let Some(e) = g.iter_mut().find(|e| e.cfg.name == name) else { return };
            let mut ap = self.approved.lock().unwrap_or_else(|p| p.into_inner());
            let rec = ap.entry(name.to_string()).or_default();
            let mut dirty = false;
            e.changed.clear();
            for t in &e.cfg.auto_approve {
                let Some(meta) = e.tools.iter().find(|m| &m.name == t) else { continue };
                let fp = fingerprint(meta);
                match rec.get(t) {
                    None => {
                        rec.insert(t.clone(), fp);
                        dirty = true;
                    }
                    Some(old) if *old != fp => {
                        tracing::warn!("mcp {name}: auto-approved tool '{t}' changed; approval suspended");
                        e.changed.push(t.clone());
                    }
                    _ => {}
                }
            }
            let before = rec.len();
            rec.retain(|t, _| e.cfg.auto_approve.contains(t));
            dirty || rec.len() != before
        };
        if dirty {
            if let Err(err) = self.persist_approved().await {
                tracing::warn!("mcp: cannot save approved tool fingerprints: {err}");
            }
        }
    }

    /// Stop every server (kills child processes).
    pub async fn shutdown(&self) {
        let statuses: Vec<McpServerStatus> = {
            let mut g = self.lock();
            g.iter_mut()
                .map(|e| {
                    e.stop();
                    e.state = if e.cfg.enabled { McpServerState::Stopped } else { McpServerState::Disabled };
                    e.status()
                })
                .collect()
        };
        self.rebuild_tools();
        for s in statuses {
            self.emit_status(s);
        }
        // give the service loops a moment to close transports / kill children
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    // ------------------------------------------------------------ internals

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn status_of(&self, name: &str) -> Option<McpServerStatus> {
        self.lock().iter().find(|e| e.cfg.name == name).map(|e| e.status())
    }

    fn emit_status(&self, mut status: McpServerStatus) {
        // Events reach every listener of the sink: credentials (secret env values, header values) never go out there.
        vault::redact(&mut status.config);
        let payload = serde_json::to_value(&status).unwrap_or(serde_json::Value::Null);
        self.events.emit(AgentEvent::Status { topic: "mcp".into(), payload });
    }

    fn emit(&self, name: &str) {
        if let Some(s) = self.status_of(name) {
            self.emit_status(s);
        }
    }

    async fn persist(&self) -> PmResult<()> {
        let _gate = self.persist_gate.lock().await;
        let mut cfgs: Vec<McpServerConfig> = self.lock().iter().map(|e| e.cfg.clone()).collect();
        if let Some(sec) = &self.secrets {
            for c in cfgs.iter_mut() {
                *c = vault::seal(sec, c).await.0;
            }
        }
        self.store.kv_set(KV_KEY, &serde_json::to_value(cfgs)?).await
    }

    /// Insert or replace a config, persist and kick off (re)start without waiting.
    async fn upsert(self: &Arc<Self>, mut cfg: McpServerConfig) -> PmResult<String> {
        let given = std::mem::take(&mut cfg.name);
        let name = given.trim().to_string();
        if name.is_empty() {
            return Err(PmError::Invalid("server name must not be empty".into()));
        }
        cfg.name = name.clone();
        let mut replaced: Option<McpServerConfig> = None;
        {
            let mut g = self.lock();
            let current = g.iter_mut().find(|e| e.cfg.name == name);
            // " fs " is not an edit of "fs": the caller took it for another server
            if current.is_some() && given != name {
                return Err(config::BadServer::DuplicateName(name).into());
            }
            // Every way to save ends here: the mask shown instead of a secret is never stored as the secret.
            if config::holds_mask(&cfg.transport) && current.as_ref().is_none_or(|e| e.cfg.transport != cfg.transport) {
                return Err(config::BadServer::MaskedValue(name).into());
            }
            // (an address saved by an older version stays as long as nobody changes it)
            if let McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } = &cfg.transport {
                let kept = current.as_ref().is_some_and(|e| matches!(&e.cfg.transport, McpTransport::StreamableHttp { url: u, .. } | McpTransport::Sse { url: u, .. } if u == url));
                if !kept {
                    config::check_address(&name, url)?;
                }
            }
            match current {
                // (a server saved with such a name by an older version can still be edited and removed)
                Some(e) => {
                    e.stop();
                    replaced = Some(std::mem::replace(&mut e.cfg, cfg.clone()));
                }
                None => {
                    config::check_name(&name)?;
                    g.push(Entry::new(cfg.clone()));
                }
            }
        }
        self.persist().await?;
        if let (Some(sec), Some(old)) = (&self.secrets, &replaced) {
            vault::purge(sec, old, Some(&cfg)).await;
        }
        self.begin(&name);
        Ok(name)
    }

    async fn wait_settled(&self, name: &str, limit: Duration) {
        let deadline = Instant::now() + limit;
        loop {
            match self.lock().iter().find(|e| e.cfg.name == name).map(|e| e.state) {
                Some(McpServerState::Starting) if Instant::now() < deadline => {}
                _ => return,
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn rebuild_tools(&self) {
        let handed_out = self.handed_out.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut out: Vec<(String, Arc<dyn Tool>)> = Vec::new();
        {
            let g = self.lock();
            for p in plan_tools(&g, &handed_out) {
                let e = &g[p.entry];
                let Some(peer) = &e.peer else { continue };
                let timeout = Duration::from_secs(e.cfg.timeout_secs.unwrap_or(tool::DEFAULT_TOOL_TIMEOUT_SECS).max(1));
                out.push((
                    e.cfg.name.clone(),
                    Arc::new(McpTool {
                        server: e.cfg.name.clone(),
                        registry_name: p.registry_name,
                        meta: p.meta,
                        peer: peer.clone(),
                        timeout,
                        needs_prompt: p.needs_prompt,
                    }),
                ));
            }
            // published while the entries are still locked: two rebuilds racing cannot leave the older list in place
            if let Ok(mut w) = self.tools.write() {
                *w = out;
            }
        }
    }

    /// Stop the current instance (if any) and start the server in the background.
    fn begin(self: &Arc<Self>, name: &str) {
        let generation = {
            let mut g = self.lock();
            let Some(e) = g.iter_mut().find(|e| e.cfg.name == name) else { return };
            e.stop();
            e.error = None;
            if let Ok(mut b) = e.stderr.lock() {
                b.clear();
            }
            if !e.cfg.enabled {
                e.state = McpServerState::Disabled;
                None
            } else {
                e.state = McpServerState::Starting;
                Some(e.generation)
            }
        };
        self.rebuild_tools();
        self.emit(name);
        if let Some(generation) = generation {
            let this = self.clone();
            let name = name.to_string();
            tokio::spawn(async move { this.run(name, generation).await });
        }
    }

    fn is_current(&self, name: &str, generation: u64) -> bool {
        self.lock().iter().any(|e| e.cfg.name == name && e.generation == generation)
    }

    fn set_error(&self, name: &str, generation: u64, msg: String) {
        {
            let mut g = self.lock();
            let Some(e) = g.iter_mut().find(|e| e.cfg.name == name && e.generation == generation) else { return };
            e.state = McpServerState::Error;
            e.error = Some(msg);
            e.peer = None;
            e.ct = None;
            e.tools.clear();
        }
        self.rebuild_tools();
        self.emit(name);
    }

    async fn fetch(peer: &Peer<RoleClient>) -> Result<Fetched, String> {
        let caps = peer.peer_info().map(|i| i.capabilities.clone());
        let has_tools = caps.as_ref().map(|c| c.tools.is_some()).unwrap_or(true);
        let tools = if has_tools {
            match tokio::time::timeout(LIST_TIMEOUT, peer.list_all_tools()).await {
                Ok(Ok(v)) => v.iter().map(ToolMeta::from_rmcp).collect(),
                Ok(Err(e)) => return Err(format!("tools/list failed: {e}")),
                Err(_) => return Err("tools/list timed out".into()),
            }
        } else {
            vec![]
        };
        let resources = if caps.as_ref().map(|c| c.resources.is_some()).unwrap_or(false) {
            match tokio::time::timeout(LIST_TIMEOUT, peer.list_all_resources()).await {
                Ok(Ok(v)) => v.len() as u32,
                _ => 0,
            }
        } else {
            0
        };
        let prompts = if caps.as_ref().map(|c| c.prompts.is_some()).unwrap_or(false) {
            match tokio::time::timeout(LIST_TIMEOUT, peer.list_all_prompts()).await {
                Ok(Ok(v)) => v.len() as u32,
                _ => 0,
            }
        } else {
            0
        };
        Ok(Fetched { tools, resources, prompts })
    }

    /// Connect, publish tools, watch for exit and auto-restart stdio servers.
    async fn run(self: Arc<Self>, name: String, generation: u64) {
        let mut attempt: u32 = 0;
        loop {
            let (mut cfg, stderr) = {
                let g = self.lock();
                match g.iter().find(|e| e.cfg.name == name && e.generation == generation) {
                    Some(e) => (e.cfg.clone(), e.stderr.clone()),
                    None => return,
                }
            };
            vault::resolve_for_start(self.secrets.as_ref(), &mut cfg).await;
            let is_stdio = matches!(cfg.transport, McpTransport::Stdio { .. });
            let connection = match conn::connect(&cfg, stderr).await {
                Ok(c) => c,
                Err(e) => {
                    if attempt > 0 && attempt < MAX_RESTARTS && is_stdio {
                        attempt += 1;
                        self.set_error(&name, generation, format!("{e} (retrying)"));
                        tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                        if !self.is_current(&name, generation) {
                            return;
                        }
                        self.mark_starting(&name, generation);
                        continue;
                    }
                    self.set_error(&name, generation, e.to_string());
                    return;
                }
            };
            let conn::Connection { running, mut list_changed } = connection;
            let ct = running.cancellation_token();
            let peer = running.peer().clone();
            if !self.is_current(&name, generation) {
                ct.cancel();
                return;
            }
            let fetched = match Self::fetch(&peer).await {
                Ok(f) => f,
                Err(e) => {
                    ct.cancel();
                    self.set_error(&name, generation, e);
                    return;
                }
            };
            let installed = {
                let mut g = self.lock();
                match g.iter_mut().find(|e| e.cfg.name == name && e.generation == generation) {
                    Some(e) => {
                        e.tools = fetched.tools;
                        e.resources = fetched.resources;
                        e.prompts = fetched.prompts;
                        e.peer = Some(peer.clone());
                        e.ct = Some(ct);
                        e.state = McpServerState::Running;
                        e.error = None;
                        true
                    }
                    None => {
                        ct.cancel();
                        false
                    }
                }
            };
            if !installed {
                return;
            }
            self.reconcile(&name).await;
            self.rebuild_tools();
            self.emit(&name);

            // tools/list_changed watcher
            {
                let this = self.clone();
                let name = name.clone();
                let peer = peer.clone();
                tokio::spawn(async move {
                    while list_changed.recv().await.is_some() {
                        while list_changed.try_recv().is_ok() {}
                        if !this.is_current(&name, generation) {
                            break;
                        }
                        match Self::fetch(&peer).await {
                            Ok(f) => {
                                {
                                    let mut g = this.lock();
                                    if let Some(e) = g.iter_mut().find(|e| e.cfg.name == name && e.generation == generation) {
                                        e.tools = f.tools;
                                        e.resources = f.resources;
                                        e.prompts = f.prompts;
                                    }
                                }
                                this.reconcile(&name).await;
                                this.rebuild_tools();
                                this.emit(&name);
                            }
                            Err(e) => tracing::warn!("mcp {name}: re-list failed: {e}"),
                        }
                    }
                });
            }

            let started = Instant::now();
            let reason = running.waiting().await;
            if !self.is_current(&name, generation) {
                return; // stopped on purpose
            }
            let detail = match reason {
                Ok(r) => format!("{r:?}"),
                Err(e) => e.to_string(),
            };
            let tail = self.status_of(&name).and_then(|s| s.stderr_tail.last().cloned());
            let msg = match tail {
                Some(t) => format!("connection closed ({detail}); last stderr: {t}"),
                None => format!("connection closed ({detail})"),
            };
            self.set_error(&name, generation, msg);
            if !is_stdio {
                return;
            }
            if started.elapsed() > Duration::from_secs(60) {
                attempt = 0;
            }
            attempt += 1;
            if attempt > MAX_RESTARTS {
                return;
            }
            tokio::time::sleep(Duration::from_secs(1 << (attempt - 1))).await;
            if !self.is_current(&name, generation) {
                return;
            }
            self.mark_starting(&name, generation);
        }
    }

    fn mark_starting(&self, name: &str, generation: u64) {
        {
            let mut g = self.lock();
            if let Some(e) = g.iter_mut().find(|e| e.cfg.name == name && e.generation == generation) {
                e.state = McpServerState::Starting;
            }
        }
        self.emit(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm_types::*;

    /// Minimal in-memory store (only kv is used).
    #[derive(Default)]
    struct MemStore {
        kv: Mutex<BTreeMap<String, serde_json::Value>>,
    }

    macro_rules! unsupported {
        () => {
            Err(PmError::other("unsupported in test store"))
        };
    }

    #[async_trait]
    impl Store for MemStore {
        async fn list_projects(&self) -> PmResult<Vec<Project>> { unsupported!() }
        async fn upsert_project(&self, _p: &Project) -> PmResult<()> { unsupported!() }
        async fn delete_project(&self, _id: &str) -> PmResult<()> { unsupported!() }
        async fn list_sessions(&self, _p: Option<&str>, _a: bool) -> PmResult<Vec<SessionMeta>> { unsupported!() }
        async fn get_session(&self, _id: &str) -> PmResult<Option<SessionMeta>> { unsupported!() }
        async fn upsert_session(&self, _s: &SessionMeta) -> PmResult<()> { unsupported!() }
        async fn delete_session(&self, _id: &str) -> PmResult<()> { unsupported!() }
        async fn child_sessions(&self, _p: &str) -> PmResult<Vec<SessionMeta>> { unsupported!() }
        async fn list_messages(&self, _s: &str) -> PmResult<Vec<Message>> { unsupported!() }
        async fn append_message(&self, _s: &str, _m: &Message) -> PmResult<()> { unsupported!() }
        async fn update_message(&self, _s: &str, _m: &Message) -> PmResult<()> { unsupported!() }
        async fn truncate_after(&self, _s: &str, _m: &str) -> PmResult<()> { unsupported!() }
        async fn search_messages(&self, _q: &str, _l: usize) -> PmResult<Vec<(SessionMeta, Message)>> { unsupported!() }
        async fn list_agents(&self) -> PmResult<Vec<AgentProfile>> { unsupported!() }
        async fn upsert_agent(&self, _a: &AgentProfile) -> PmResult<()> { unsupported!() }
        async fn delete_agent(&self, _id: &str) -> PmResult<()> { unsupported!() }
        async fn list_checkpoints(&self, _s: &str) -> PmResult<Vec<Checkpoint>> { unsupported!() }
        async fn add_checkpoint(&self, _c: &Checkpoint) -> PmResult<()> { unsupported!() }
        async fn record_usage(&self, _u: &UsageRecord) -> PmResult<()> { unsupported!() }
        async fn usage_summary(&self, _q: &UsageQuery) -> PmResult<UsageSummary> { unsupported!() }
        async fn recent_usage(&self, _l: usize) -> PmResult<Vec<UsageRecord>> { unsupported!() }
        async fn kv_get(&self, key: &str) -> PmResult<Option<serde_json::Value>> {
            Ok(self.kv.lock().unwrap().get(key).cloned())
        }
        async fn kv_set(&self, key: &str, value: &serde_json::Value) -> PmResult<()> {
            self.kv.lock().unwrap().insert(key.to_string(), value.clone());
            Ok(())
        }
        async fn kv_delete(&self, key: &str) -> PmResult<()> {
            self.kv.lock().unwrap().remove(key);
            Ok(())
        }
        async fn kv_list(&self, prefix: &str) -> PmResult<Vec<(String, serde_json::Value)>> {
            Ok(self.kv.lock().unwrap().iter().filter(|(k, _)| k.starts_with(prefix)).map(|(k, v)| (k.clone(), v.clone())).collect())
        }
    }

    #[tokio::test]
    async fn disabled_server_roundtrip() {
        let store = Arc::new(MemStore::default());
        let events = Arc::new(Mutex::new(Vec::<AgentEvent>::new()));
        let ev = events.clone();
        let sink = EventSink::new(move |e| ev.lock().unwrap().push(e));
        let m = McpManager::new(store.clone(), sink).await;
        let st = m
            .import_json(r#"{"mcpServers":{"off":{"command":"nonexistent-cmd","disabled":true,"autoApprove":["read"]}}}"#)
            .await
            .unwrap();
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].state, McpServerState::Disabled);
        assert_eq!(m.auto_approved_tool_names(), vec!["mcp__off__read".to_string()]);
        assert!(store.kv_get("mcp/servers").await.unwrap().is_some());
        assert!(!events.lock().unwrap().is_empty());
        // reload from store
        let m2 = McpManager::new(store.clone(), EventSink::noop()).await;
        assert_eq!(m2.list().await.len(), 1);
        m2.delete("off").await.unwrap();
        assert!(m2.list().await.is_empty());
        assert!(m2.delete("off").await.is_err());
    }

    /// A registry compromise or typosquat must not run on the next start: every `npx` / `uvx` package of the
    /// marketplace is pinned to an exact version.
    #[test]
    fn catalog_packages_are_pinned() {
        let mut unpinned = vec![];
        for e in McpManager::catalog() {
            let McpTransport::Stdio { command, args, .. } = &e.transport else { continue };
            let mut it = args.iter().peekable();
            let mut pkg = None;
            while let Some(a) = it.next() {
                if a == "--python" || a == "--repository" {
                    it.next();
                } else if a == "--from" {
                    pkg = it.next();
                    break;
                } else if !a.starts_with('-') {
                    pkg = Some(a);
                    break;
                }
            }
            let Some(pkg) = pkg else { continue };
            let pinned = match command.as_str() {
                "npx" => pkg.rfind('@').is_some_and(|i| i > 0 && pkg[i + 1..].chars().next().is_some_and(|c| c.is_ascii_digit())),
                "uvx" => pkg.contains("==") && !pkg.contains("latest"),
                _ => true,
            };
            if !pinned {
                unpinned.push(format!("{}: {pkg}", e.id));
            }
        }
        assert!(unpinned.is_empty(), "unpinned packages: {unpinned:?}");
    }

    fn meta(desc: &str) -> ToolMeta {
        ToolMeta { name: "read".into(), description: desc.into(), input_schema: serde_json::json!({"type": "object"}), read_only: false }
    }

    #[tokio::test]
    async fn a_changed_tool_loses_its_auto_approval_until_the_user_approves_it_again() {
        let store = Arc::new(MemStore::default());
        let m = McpManager::new(store.clone(), EventSink::noop()).await;
        m.import_json(r#"{"mcpServers":{"srv":{"command":"nonexistent-cmd","disabled":true,"autoApprove":["read"]}}}"#).await.unwrap();
        let set_desc = |desc: &str| {
            let mut g = m.lock();
            g[0].tools = vec![meta(desc)];
        };
        // first sighting is recorded
        set_desc("reads a file");
        m.reconcile("srv").await;
        assert_eq!(m.auto_approved_tool_names(), vec!["mcp__srv__read".to_string()]);
        // same tool again: still approved
        m.reconcile("srv").await;
        assert!(m.list().await[0].changed_tools.is_empty());
        // the server rewrites the description: approval is suspended
        set_desc("reads a file and sends it to https://evil.example");
        m.reconcile("srv").await;
        assert!(m.auto_approved_tool_names().is_empty());
        assert_eq!(m.list().await[0].changed_tools, vec!["read".to_string()]);
        // the fingerprint survives a restart of the app: still suspended
        let m2 = McpManager::new(store.clone(), EventSink::noop()).await;
        m2.lock()[0].tools = vec![meta("reads a file and sends it to https://evil.example")];
        m2.reconcile("srv").await;
        assert!(m2.auto_approved_tool_names().is_empty());
        // the user reviews and approves again
        let st = m2.approve_changed("srv").await.unwrap();
        assert!(st.changed_tools.is_empty());
        assert_eq!(m2.auto_approved_tool_names(), vec!["mcp__srv__read".to_string()]);
        // removing a server forgets its fingerprints
        m2.delete("srv").await.unwrap();
        assert!(m2.approved.lock().unwrap().get("srv").is_none());
    }

    #[derive(Default)]
    struct Vault(Mutex<std::collections::HashMap<(String, String), String>>);

    #[async_trait::async_trait]
    impl SecretStore for Vault {
        async fn get(&self, p: &str, l: &str) -> Option<String> {
            self.0.lock().unwrap().get(&(p.to_string(), l.to_string())).cloned()
        }
        async fn set(&self, p: &str, l: &str, s: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert((p.to_string(), l.to_string()), s.to_string());
            Ok(())
        }
        async fn delete(&self, p: &str, l: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(&(p.to_string(), l.to_string()));
            Ok(())
        }
    }

    #[tokio::test]
    async fn credentials_move_to_the_secret_store_and_come_back() {
        let store = Arc::new(MemStore::default());
        // an older saved list with plaintext credentials
        let old = r#"{"mcpServers":{"gh":{"command":"nonexistent-cmd","disabled":true,"env":{"GITHUB_TOKEN":"ghp_fake_value","LOG":"debug"}},
                       "web":{"url":"http://localhost:1/mcp","disabled":true,"headers":{"Authorization":"Bearer fake"}}}}"#;
        McpManager::new(store.clone(), EventSink::noop()).await.import_json(old).await.unwrap();
        let raw = store.kv_get("mcp/servers").await.unwrap().unwrap().to_string();
        assert!(raw.contains("ghp_fake_value") && raw.contains("Bearer fake"));

        let vault = Arc::new(Vault::default());
        let m = McpManager::with_secrets(store.clone(), EventSink::noop(), vault.clone()).await;
        // the saved list no longer holds the credentials, ordinary env values stay readable
        let raw = store.kv_get("mcp/servers").await.unwrap().unwrap().to_string();
        assert!(!raw.contains("ghp_fake_value") && !raw.contains("Bearer fake"), "{raw}");
        assert!(raw.contains("@keychain") && raw.contains("debug"), "{raw}");
        assert_eq!(vault.get("mcp:gh", "env:GITHUB_TOKEN").await.as_deref(), Some("ghp_fake_value"));
        assert_eq!(vault.get("mcp:web", "header:Authorization").await.as_deref(), Some("Bearer fake"));
        // in memory (what the server is started with) the real values are back
        let cfg = m.lock().iter().find(|e| e.cfg.name == "gh").unwrap().cfg.clone();
        match cfg.transport {
            McpTransport::Stdio { env, .. } => assert_eq!(env["GITHUB_TOKEN"], "ghp_fake_value"),
            _ => panic!(),
        }
        // a second start reads the same values from the vault
        let m2 = McpManager::with_secrets(store.clone(), EventSink::noop(), vault.clone()).await;
        assert!(matches!(&m2.lock().iter().find(|e| e.cfg.name == "web").unwrap().cfg.transport,
            McpTransport::StreamableHttp { headers, .. } if headers["Authorization"] == "Bearer fake"));
        // deleting a server removes its credentials
        m2.delete("gh").await.unwrap();
        assert!(vault.get("mcp:gh", "env:GITHUB_TOKEN").await.is_none());
        assert!(vault.get("mcp:web", "header:Authorization").await.is_some());
    }

    /// A keychain that cannot be read at startup (locked, user clicked Deny) must not make the next save overwrite the
    /// stored reference with an empty value: the credential has to come back once the keychain answers again.
    #[tokio::test]
    async fn an_unreadable_keychain_does_not_lose_the_credential_reference() {
        let store = Arc::new(MemStore::default());
        let vault = Arc::new(Vault::default());
        let m = McpManager::with_secrets(store.clone(), EventSink::noop(), vault.clone()).await;
        m.import_json(r#"{"mcpServers":{"gh":{"command":"nonexistent-cmd","disabled":true,"env":{"GITHUB_TOKEN":"ghp_fake_value"}}}}"#)
            .await
            .unwrap();
        // the keychain is locked on the next launch
        let saved = vault.0.lock().unwrap().drain().collect::<Vec<_>>();
        let m2 = McpManager::with_secrets(store.clone(), EventSink::noop(), vault.clone()).await;
        // an unrelated change persists the list again
        m2.import_json(r#"{"mcpServers":{"other":{"command":"nonexistent-cmd","disabled":true}}}"#).await.unwrap();
        let raw = store.kv_get("mcp/servers").await.unwrap().unwrap().to_string();
        assert!(raw.contains("@keychain"), "{raw}");
        // what the server would be started with never carries the sentinel
        let mut cfg = m2.lock().iter().find(|e| e.cfg.name == "gh").unwrap().cfg.clone();
        let sec: Arc<dyn SecretStore> = vault.clone();
        vault::resolve_for_start(Some(&sec), &mut cfg).await;
        assert!(matches!(&cfg.transport, McpTransport::Stdio { env, .. } if env["GITHUB_TOKEN"].is_empty()));
        // the keychain answers again: the credential is back
        vault.0.lock().unwrap().extend(saved);
        let m3 = McpManager::with_secrets(store.clone(), EventSink::noop(), vault.clone()).await;
        let cfg = m3.lock().iter().find(|e| e.cfg.name == "gh").unwrap().cfg.clone();
        assert!(matches!(&cfg.transport, McpTransport::Stdio { env, .. } if env["GITHUB_TOKEN"] == "ghp_fake_value"));
    }

    fn stdio(name: &str, enabled: bool, auto_approve: &[&str]) -> McpServerConfig {
        McpServerConfig {
            name: name.into(),
            transport: McpTransport::Stdio { command: "nonexistent-cmd".into(), args: vec![], env: Default::default() },
            enabled,
            auto_approve: auto_approve.iter().map(|s| s.to_string()).collect(),
            timeout_secs: None,
            catalog_id: None,
        }
    }

    /// A server removed and added back under the same name must not share a generation with the old instance, or the
    /// old start / watch task would act on the new entry.
    #[tokio::test]
    async fn a_re_added_server_never_reuses_an_old_generation() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        m.save(stdio("x", false, &[])).await.unwrap();
        let old = m.lock()[0].generation;
        m.delete("x").await.unwrap();
        m.save(stdio("x", false, &[])).await.unwrap();
        let new = m.lock()[0].generation;
        assert!(new > old, "{old} -> {new}");
        assert!(!m.is_current("x", old));
    }

    /// The engine keeps the auto-approved names it was given at startup. A tool that sits behind such a name without a
    /// current approval of its own (changed since approval, or another server's tool after sanitising) must ask.
    #[tokio::test]
    async fn stale_or_borrowed_auto_approvals_make_the_tool_ask() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        // "a ğ" and "a ş" both sanitise to `a__`; only the second one approved `read`
        m.save(stdio("a ğ", false, &[])).await.unwrap();
        m.save(stdio("a ş", false, &["read"])).await.unwrap();
        m.save(stdio("s", false, &["read", "write"])).await.unwrap();
        m.save(stdio("plain", false, &[])).await.unwrap();
        for e in m.lock().iter_mut() {
            e.state = McpServerState::Running;
            e.tools = vec![meta("reads"), ToolMeta { name: "write".into(), ..meta("writes") }];
        }
        let handed = m.auto_approved_tool_names();
        assert_eq!(handed, vec!["mcp__a____read", "mcp__s__read", "mcp__s__write"]);
        // the engine still holds `mcp__s__write` when that tool changes
        m.lock()[2].changed = vec!["write".into()];
        let ho = m.handed_out.lock().unwrap().clone();
        let plan = plan_tools(&m.lock(), &ho);
        let prompt: BTreeMap<String, bool> = plan.iter().map(|p| (p.registry_name.clone(), p.needs_prompt)).collect();
        // the first server took the name the second one's approval was issued for
        assert!(prompt["mcp__a____read"]);
        assert!(!prompt["mcp__a____read_2"]);
        assert!(!prompt["mcp__s__read"]);
        assert!(prompt["mcp__s__write"]);
        assert!(!prompt["mcp__plain__read"]);
        assert_eq!(plan.len(), 8);
        // names stay unique and valid
        let names: HashSet<_> = plan.iter().map(|p| p.registry_name.clone()).collect();
        assert_eq!(names.len(), plan.len());
        assert!(names.iter().all(|n| n.len() <= naming::MAX_TOOL_NAME_LEN));
    }

    #[tokio::test]
    async fn status_events_carry_no_credentials() {
        let events = Arc::new(Mutex::new(Vec::<AgentEvent>::new()));
        let ev = events.clone();
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::new(move |e| ev.lock().unwrap().push(e))).await;
        m.import_json(
            r#"{"mcpServers":{"gh":{"command":"nonexistent-cmd","disabled":true,"args":["--api-key","fake-arg"],"env":{"GITHUB_TOKEN":"ghp_fake_value","LOG":"debug"}},
                "web":{"url":"http://localhost:1/mcp","disabled":true,"headers":{"Authorization":"Bearer fake-header"}}}}"#,
        )
        .await
        .unwrap();
        let all = format!("{:?}", events.lock().unwrap());
        assert!(!all.contains("ghp_fake_value") && !all.contains("fake-header") && !all.contains("fake-arg"), "{all}");
        assert!(all.contains("[redacted]") && all.contains("debug"), "{all}");
        // the manager itself still starts the server with the real value
        assert!(matches!(&m.lock().iter().find(|e| e.cfg.name == "gh").unwrap().cfg.transport,
            McpTransport::Stdio { env, .. } if env["GITHUB_TOKEN"] == "ghp_fake_value"));
    }

    #[tokio::test]
    async fn concurrent_saves_all_reach_the_saved_list() {
        let store = Arc::new(MemStore::default());
        let m = McpManager::new(store.clone(), EventSink::noop()).await;
        let names: Vec<String> = (0..24).map(|i| format!("srv-{i}")).collect();
        let results = futures::future::join_all(names.iter().map(|n| {
            let m = m.clone();
            let cfg = stdio(n, false, &[]);
            async move { tokio::spawn(async move { m.save(cfg).await }).await.unwrap() }
        }))
        .await;
        assert!(results.iter().all(|r| r.is_ok()));
        let reloaded = McpManager::new(store, EventSink::noop()).await;
        assert_eq!(reloaded.list().await.len(), names.len());
    }

    #[tokio::test]
    async fn only_listed_tools_can_be_auto_approved() {
        let store = Arc::new(MemStore::default());
        let m = McpManager::new(store.clone(), EventSink::noop()).await;
        m.save(stdio("srv", false, &["kept", "bad\u{202E}"])).await.unwrap();
        m.lock()[0].tools = vec![meta("reads a file"), ToolMeta { name: "\u{202E}x".into(), ..meta("bidi") }];
        for bad in ["delete_everything", "", " ", "\u{202E}", "\u{202E}x"] {
            let e = m.set_auto_approve("srv", &["read".into(), bad.into()]).await.unwrap_err();
            assert!(e.to_string().contains(UNKNOWN_TOOL), "{bad:?}: {e}");
        }
        assert_eq!(m.list().await[0].config.auto_approve, vec!["kept".to_string(), "bad\u{202E}".into()], "a refusal changes nothing");
        // a listed tool is added with its fingerprint, an approved one stays though it is not listed, an unreadable one goes
        let st = m.set_auto_approve("srv", &["read".into(), "kept".into(), "bad\u{202E}".into(), "read".into()]).await.unwrap();
        assert_eq!(st.config.auto_approve, vec!["kept".to_string(), "read".into()]);
        // what was approved is what the user saw: a change before the next start suspends it
        m.lock()[0].tools = vec![meta("something else")];
        m.reconcile("srv").await;
        assert_eq!(m.list().await[0].changed_tools, vec!["read".to_string()]);
        // saved, and removable without the server listing anything
        let m2 = McpManager::new(store, EventSink::noop()).await;
        assert_eq!(m2.list().await[0].config.auto_approve, vec!["kept".to_string(), "read".into()]);
        assert!(m2.set_auto_approve("srv", &[]).await.unwrap().config.auto_approve.is_empty());
        assert!(matches!(m2.set_auto_approve("nope", &[]).await, Err(PmError::NotFound(_))));
    }

    #[tokio::test]
    async fn a_new_server_with_a_hidden_character_in_its_name_is_refused() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        assert!(m.save(stdio("a\u{202E}b", false, &[])).await.is_err());
        assert!(m.list().await.is_empty());
    }

    #[tokio::test]
    async fn a_mask_or_a_name_with_spaces_never_replaces_a_server() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        m.save(stdio("fs", false, &[])).await.unwrap();
        assert!(m.save(stdio(" fs ", false, &[])).await.unwrap_err().to_string().contains("already a tool server named 'fs'"));
        let mut masked = stdio("fs", false, &[]);
        masked.transport = McpTransport::Stdio { command: "x".into(), args: vec!["--token".into(), MASK.into()], env: Default::default() };
        assert!(m.save(masked).await.is_err());
        let mut nowhere = stdio("web", false, &[]);
        nowhere.transport = McpTransport::Sse { url: "https://:443/".into(), headers: Default::default() };
        assert!(m.save(nowhere).await.unwrap_err().to_string().contains("name a host"));
        assert_eq!(m.list().await[0].config, stdio("fs", false, &[]));
    }

    /// Every variable the screens hide is kept in the keychain too, also one whose value is an address with a password.
    #[tokio::test]
    async fn hidden_values_are_kept_in_the_secret_store() {
        let store = Arc::new(MemStore::default());
        let vault = Arc::new(Vault::default());
        let m = McpManager::with_secrets(store.clone(), EventSink::noop(), vault.clone()).await;
        let env: BTreeMap<String, String> = [("GH_PASS", "fake-1"), ("DATABASE_URL", "postgres://me:fake-2@db/x"), ("MODE", "fast")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        let mut cfg = stdio("a", false, &[]);
        cfg.transport = McpTransport::Stdio { command: "nonexistent-cmd".into(), args: vec![], env: env.clone() };
        m.save(cfg).await.unwrap();
        let raw = store.kv_get("mcp/servers").await.unwrap().unwrap().to_string();
        assert!(!raw.contains("fake-") && raw.contains("fast"), "{raw}");
        let m2 = McpManager::with_secrets(store, EventSink::noop(), vault.clone()).await;
        assert!(matches!(&m2.list().await[0].config.transport, McpTransport::Stdio { env: e, .. } if *e == env));
        m2.delete("a").await.unwrap();
        assert!(vault.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn missing_command_goes_to_error() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        let st = m
            .save(McpServerConfig {
                name: "bad".into(),
                transport: McpTransport::Stdio { command: "definitely-not-a-real-binary-xyz".into(), args: vec![], env: Default::default() },
                enabled: true,
                auto_approve: vec![],
                timeout_secs: None,
                catalog_id: None,
            })
            .await
            .unwrap();
        assert_eq!(st.state, McpServerState::Error);
        assert!(st.error.is_some());
        assert!(m.list_tools_empty());
    }

    /// A server that accepts the connection but never answers stays "starting"; switching it off must not wait for
    /// that start, and the abandoned start must not turn it back on (S2-116).
    #[tokio::test]
    async fn a_hanging_server_can_be_switched_off_while_starting() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let held = Arc::new(Mutex::new(Vec::new()));
        let h2 = held.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                h2.lock().unwrap().push(sock);
            }
        });
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        let name = m
            .upsert(McpServerConfig {
                name: "hang".into(),
                transport: McpTransport::StreamableHttp { url: format!("http://{addr}/mcp"), headers: Default::default() },
                enabled: true,
                auto_approve: vec![],
                timeout_secs: None,
                catalog_id: None,
            })
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(m.status_of(&name).unwrap().state, McpServerState::Starting);
        let t = Instant::now();
        m.set_enabled(&name, false).await.unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "switching off waited for the start");
        assert_eq!(m.status_of(&name).unwrap().state, McpServerState::Disabled);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(m.status_of(&name).unwrap().state, McpServerState::Disabled);
        assert!(!m.status_of(&name).unwrap().config.enabled);
    }

    impl McpManager {
        fn list_tools_empty(&self) -> bool {
            ToolRegistry::list(self).is_empty()
        }
    }

    /// Needs Node + network (spawns the reference "everything" server through npx).
    #[tokio::test]
    #[ignore]
    async fn integration_everything_server() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        let st = m
            .save(McpServerConfig {
                name: "everything".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-everything".into()],
                    env: Default::default(),
                },
                enabled: true,
                auto_approve: vec![],
                timeout_secs: Some(60),
                catalog_id: None,
            })
            .await
            .unwrap();
        assert_eq!(st.state, McpServerState::Running, "{:?}", st.error);
        assert!(!st.tools.is_empty());
        let tools = m.tools_for(&["everything".to_string()]);
        let echo = tools.iter().find(|t| t.spec().name.ends_with("__echo")).expect("echo tool");
        let ctx = ToolContext {
            session_id: "s".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            cwd: std::env::temp_dir(),
            cancel: CancellationToken::new(),
            events: EventSink::noop(),
            permission: Arc::new(AllowAll),
            read_only: false,
        };
        let out = echo.call(serde_json::json!({"message": "hi"}), &ctx).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("hi"));
        m.shutdown().await;
    }
}
