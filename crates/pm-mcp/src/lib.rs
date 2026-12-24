//! Polymind MCP hub: client manager for any MCP server (stdio / streamable HTTP),
//! the curated free-server marketplace, and Polymind itself as an MCP server.

mod config;
mod conn;
mod mask;
mod naming;
mod server;
mod shown;
mod tool;
mod vault;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use pm_types::{
    AgentEvent, EventSink, McpCatalogEntry, McpServerConfig, McpServerState, McpServerStatus, McpToolInfo, McpTransport, PmError,
    PmResult, SecretStore, Store, Tool, ToolRegistry,
};
use rmcp::service::{Peer, RoleClient, RunningServiceCancellationToken};

pub use config::{builtin_catalog_json, check_address, check_distinct, check_name, check_settings, escape_hidden, has_placeholder_argument, ignored_lists, is_hidden_char, parse_import, parse_import_each, parse_import_full, server_list, BadServer, ImportedServer, ADDRESS_MAX, MASK, SERVER_NAME_MAX, TIMEOUT_MAX};
pub use conn::{launch, Launch};
pub use mask::{address_has_placeholder, args_have_placeholder, has_mask, is_placeholder, is_secret_name, keep_args, mask_args, mask_command, mask_setting, mask_text, mask_url, mask_urls_in};
pub use naming::{is_tool_of, sanitize_segment, tool_name};
pub use shown::{kept_args, shown_args};
pub use server::{polymind_mcp_service, polymind_mcp_service_with_hosts};
pub use tool::{McpTool, ToolMeta};

const KV_KEY: &str = "mcp/servers";
/// server -> tool -> fingerprint of the tool as it was first seen or last approved (rug-pull protection). Every tool the
/// server ever listed is in it, not only the approved ones: a chat or the global list may allow it as well. (An approved
/// tool that is not in it was approved in an older version and waits for the user, see [`Entry::judge_tools`].)
const KV_APPROVED: &str = "mcp/approved-tools";
/// `PmError::Invalid` text of [`McpManager::set_auto_approve`] for a tool the server does not list.
pub const UNKNOWN_TOOL: &str = "the server does not list this tool, so it cannot be auto-approved";
/// Most tools of one server that are remembered. A further one asks every time until the user approves it.
const SEEN_MAX: usize = 5000;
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
    /// Tools whose description or schema is not the one that was seen before, and approved ones nobody knows the approved
    /// text of. No approval of them counts, wherever it was given, until the user approves them again.
    changed: Vec<String>,
    stderr: conn::StderrBuf,
    generation: u64,
    /// Another number for every connection, also when a crashed server is started again.
    instance: u64,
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
            instance: 0,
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

    /// Compare the listed tools with those seen before (`rec`): the first sighting is recorded, a later change of
    /// description or schema takes every approval away. An approval without a record (saved by an older version) does not
    /// count either: what the server lists now may not be what was approved. Returns whether `rec` changed.
    fn judge_tools(&mut self, rec: &mut BTreeMap<String, String>) -> bool {
        let Entry { cfg, tools, changed, .. } = self;
        // (what a stopped server lists is not known)
        changed.retain(|t| cfg.auto_approve.contains(t) && !tools.iter().any(|m| &m.name == t));
        let mut dirty = false;
        for meta in tools.iter() {
            let fp = fingerprint(meta);
            match rec.get(&meta.name) {
                Some(old) if *old == fp => {}
                None if rec.len() < SEEN_MAX && !cfg.auto_approve.contains(&meta.name) => {
                    rec.insert(meta.name.clone(), fp);
                    dirty = true;
                }
                old => {
                    let why = if old.is_some() { "changed" } else { "has no saved fingerprint" };
                    tracing::warn!("mcp {}: tool '{}' {why}; it asks until it is approved again", cfg.name, meta.name);
                    changed.push(meta.name.clone());
                }
            }
        }
        dirty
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

/// Approvals of one server that were checked and are not saved yet (see [`McpManager::check_auto_approve`]).
pub struct CheckedApprovals {
    server: String,
    tools: Vec<String>,
    /// The added tools with their fingerprints, as they were when they were checked.
    seen: Vec<(String, String)>,
}

impl CheckedApprovals {
    pub fn server(&self) -> &str {
        &self.server
    }
    /// The approved tools, sorted.
    pub fn tools(&self) -> &[String] {
        &self.tools
    }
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
    /// (locked after `entries`)
    approved: Mutex<Seen>,
    tools: RwLock<Vec<Arc<McpTool>>>,
    /// The registry names [`McpManager::auto_approved_tool_names`] returned and the engine may still hold. A name in here
    /// may no longer be approved (the tool changed, the server was replaced): such a tool asks before every call instead
    /// of riding on the stale approval. [`McpManager::engine_holds`] takes names out.
    handed_out: Mutex<HashSet<String>>,
    /// Serialize writes of the saved lists: the snapshot is taken inside the gate, so an older snapshot can never
    /// overwrite a newer one when two saves run at the same time.
    persist_gate: tokio::sync::Mutex<()>,
    approved_gate: tokio::sync::Mutex<()>,
}

/// See [`KV_APPROVED`].
type Seen = BTreeMap<String, BTreeMap<String, String>>;

/// One tool to publish in the registry.
struct Planned {
    entry: usize,
    meta: ToolMeta,
    registry_name: String,
    needs_prompt: bool,
}

/// Registry names for the tools of every running server, in a stable order (server order, then tool order). A name depends
/// neither on which servers run nor on what a server lists right now ([`Names`]). Marked `needs_prompt` is a tool that
/// changed, and one whose name was handed out as auto-approved but that is not auto-approved by its own server under
/// exactly that name.
fn plan_tools(entries: &[Entry], approved: &Seen, handed_out: &HashSet<String>) -> Vec<Planned> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (i, e) in entries.iter().enumerate() {
        if e.state != McpServerState::Running {
            continue;
        }
        let names = Names::of(entries, e, approved);
        for meta in &e.tools {
            let base = names.get(&meta.name);
            let mut registry_name = base.clone();
            // (only when the marks of two names are the same by chance)
            let mut n = 2;
            while !seen.insert(registry_name.clone()) {
                let suffix = format!("_{n}");
                let keep = naming::MAX_TOOL_NAME_LEN - suffix.len();
                registry_name = format!("{}{}", &base[..base.len().min(keep)], suffix);
                n += 1;
            }
            let changed = e.changed.contains(&meta.name);
            let own_approval = registry_name == base && e.cfg.auto_approve.iter().any(|t| t == &meta.name);
            let needs_prompt = changed || (handed_out.contains(&registry_name) && !own_approval);
            out.push(Planned { entry: i, meta: meta.clone(), registry_name, needs_prompt });
        }
    }
    out
}

/// The registry names of the tools of one server among all saved servers. Two tools whose plain names are the same
/// (`do.thing` and `do_thing`) both get a marked one. For that every tool counts that the server ever listed or that is
/// approved, so a name stays when the other tool goes away, and never moves to it.
struct Names<'a> {
    entries: &'a [Entry],
    server: &'a str,
    /// How many tools have this plain name.
    plain: HashMap<String, usize>,
}

impl<'a> Names<'a> {
    fn of(entries: &'a [Entry], e: &'a Entry, approved: &Seen) -> Self {
        let server = e.cfg.name.as_str();
        let recorded = approved.get(server).into_iter().flat_map(|rec| rec.keys());
        let known: HashSet<&String> = e.tools.iter().map(|t| &t.name).chain(&e.cfg.auto_approve).chain(recorded).collect();
        let mut plain = HashMap::new();
        for tool in known {
            *plain.entry(tool_name(server, tool)).or_default() += 1;
        }
        Self { entries, server, plain }
    }

    fn get(&self, tool: &str) -> String {
        let twin = self.plain.get(&tool_name(self.server, tool)).is_some_and(|n| *n > 1);
        naming::registry_name(self.server, tool, twin, self.entries.iter().map(|e| e.cfg.name.as_str()))
    }
}

impl ToolRegistry for McpManager {
    fn list(&self) -> Vec<Arc<dyn Tool>> {
        self.tools_for(&[])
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
                    .filter(|t| servers.is_empty() || servers.contains(&t.server))
                    .map(|t| t.clone() as Arc<dyn Tool>)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Registry names (`mcp__server__tool`) of every tool listed in a server's `autoApprove`;
    /// the engine can merge these into `AutoApprove::mcp_tool_allowlist`.
    /// The returned names are remembered: should one of them later stop being a legitimate approval while the
    /// caller still holds it, the tool behind that name asks before every call (see [`plan_tools`]).
    pub fn auto_approved_tool_names(&self) -> Vec<String> {
        let names: Vec<String> = {
            let g = self.lock();
            let seen = self.approved.lock().unwrap_or_else(|p| p.into_inner());
            let approved = |e: &Entry| {
                let names = Names::of(&g, e, &seen);
                e.cfg.auto_approve.iter().filter(|t| !e.changed.contains(t)).map(|t| names.get(t)).collect::<Vec<_>>()
            };
            g.iter().filter(|e| !e.cfg.auto_approve.is_empty()).flat_map(approved).collect()
        };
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

    /// The engine's list of approved names is `held` from now on: a name that is no longer in it is forgotten, and a tool of
    /// that name asks like any other. Call it only after the engine has the list.
    pub fn engine_holds(&self, held: &[String]) {
        let shrunk = {
            let mut h = self.handed_out.lock().unwrap_or_else(|p| p.into_inner());
            let before = h.len();
            h.retain(|n| held.contains(n));
            h.len() != before
        };
        if shrunk {
            self.rebuild_tools();
        }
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
        self.apply_auto_approve(self.check_auto_approve(name, tools)?).await
    }

    /// The first half of [`Self::set_auto_approve`]: everything that can refuse the list. Nothing is changed.
    pub fn check_auto_approve(&self, name: &str, tools: &[String]) -> PmResult<CheckedApprovals> {
        let g = self.lock();
        let e = g.iter().find(|e| e.cfg.name == name).ok_or_else(|| PmError::NotFound(format!("MCP server '{name}'")))?;
        let mut next: Vec<String> = Vec::new();
        let mut seen: Vec<(String, String)> = Vec::new();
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
                    seen.push((t.clone(), fingerprint(meta)));
                    next.push(t.clone());
                }
                None => return Err(PmError::Invalid(UNKNOWN_TOOL.into())),
            }
        }
        next.sort();
        next.dedup();
        Ok(CheckedApprovals { server: name.to_string(), tools: next, seen })
    }

    /// The second half of [`Self::set_auto_approve`]. A tool that changed since the check is saved as approved, but asks: the
    /// approval is for what was checked.
    pub async fn apply_auto_approve(self: &Arc<Self>, checked: CheckedApprovals) -> PmResult<McpServerStatus> {
        let CheckedApprovals { server: name, tools, seen } = checked;
        {
            let mut g = self.lock();
            let e = g.iter_mut().find(|e| e.cfg.name == name).ok_or_else(|| PmError::NotFound(format!("MCP server '{name}'")))?;
            let mut ap = self.approved.lock().unwrap_or_else(|p| p.into_inner());
            let rec = ap.entry(name.clone()).or_default();
            rec.extend(seen);
            e.cfg.auto_approve = tools;
            // (a changed tool that is taken off the list stays changed: a chat may still allow it)
            e.judge_tools(rec);
        }
        self.persist_approved().await?;
        self.persist().await?;
        self.rebuild_tools();
        self.emit(&name);
        self.status_of(&name).ok_or(PmError::NotFound(name))
    }

    async fn persist_approved(&self) -> PmResult<()> {
        let _gate = self.approved_gate.lock().await;
        let snapshot = self.approved.lock().unwrap_or_else(|p| p.into_inner()).clone();
        self.store.kv_set(KV_APPROVED, &serde_json::to_value(snapshot)?).await
    }

    /// Take over what a server lists, under the lock of the entries: a tool is never offered before it was compared with
    /// what was seen before. Returns whether the fingerprints have to be saved.
    fn take_tools(&self, e: &mut Entry, f: Fetched) -> bool {
        e.tools = f.tools;
        e.resources = f.resources;
        e.prompts = f.prompts;
        let mut ap = self.approved.lock().unwrap_or_else(|p| p.into_inner());
        e.judge_tools(ap.entry(e.cfg.name.clone()).or_default())
    }

    async fn save_seen(&self, dirty: bool) {
        if dirty {
            if let Err(err) = self.persist_approved().await {
                tracing::warn!("mcp: cannot save tool fingerprints: {err}");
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
        let mut ran = false;
        let seen = self.approved.lock().unwrap_or_else(|p| p.into_inner()).get(&name).cloned();
        let generation = {
            let mut g = self.lock();
            let current = g.iter_mut().find(|e| e.cfg.name == name);
            // " fs " is not an edit of "fs": the caller took it for another server
            if current.is_some() && given != name {
                return Err(config::BadServer::DuplicateName(name).into());
            }
            // Every way to save ends here: the mask shown instead of a secret is never stored as the secret.
            // (an address saved by an older version stays as long as nobody changes it)
            config::check_settings(&cfg, current.as_ref().map(|e| &e.cfg))?;
            match current {
                // (a server saved with such a name by an older version can still be edited and removed)
                Some(e) => {
                    ran = matches!(e.state, McpServerState::Starting | McpServerState::Running);
                    e.stop();
                    replaced = Some(std::mem::replace(&mut e.cfg, cfg.clone()));
                    e.generation
                }
                None => {
                    config::check_name(&name)?;
                    config::check_distinct(&name, g.iter().map(|e| e.cfg.name.as_str()))?;
                    let mut e = Entry::new(cfg.clone());
                    e.stop();
                    let generation = e.generation;
                    g.push(e);
                    generation
                }
            }
        };
        if let Err(e) = self.save_upsert(&cfg, replaced.as_ref()).await {
            self.undo_upsert(&cfg, generation, replaced, seen, ran).await;
            return Err(e);
        }
        if let (Some(sec), Some(old)) = (&self.secrets, &replaced) {
            vault::purge(sec, old, Some(&cfg)).await;
        }
        self.begin(&name);
        Ok(name)
    }

    /// The writes of [`Self::upsert`].
    async fn save_upsert(&self, cfg: &McpServerConfig, replaced: Option<&McpServerConfig>) -> PmResult<()> {
        if replaced.is_some_and(|old| old.transport != cfg.transport) {
            // What the old program listed says nothing about the new one, whose tools were not allowed anywhere yet.
            // (Approvals saved together with the new program are compared with what was approved.)
            if let Some(rec) = self.approved.lock().unwrap_or_else(|p| p.into_inner()).get_mut(&cfg.name) {
                rec.retain(|t, _| cfg.auto_approve.contains(t));
            }
            self.persist_approved().await?;
        }
        self.persist().await
    }

    /// The change could not be saved: the running list says again what the saved one says. Otherwise the server would be
    /// gone after a restart, and the same change sent again would look as if there was nothing to do.
    async fn undo_upsert(
        self: &Arc<Self>,
        cfg: &McpServerConfig,
        generation: u64,
        replaced: Option<McpServerConfig>,
        seen: Option<BTreeMap<String, String>>,
        ran: bool,
    ) {
        {
            let mut g = self.lock();
            // (somebody else changed it meanwhile: theirs stays)
            let Some(i) = g.iter().position(|e| e.generation == generation && e.cfg == *cfg) else { return };
            match &replaced {
                Some(old) => g[i].cfg = old.clone(),
                None => {
                    g.remove(i);
                }
            }
        }
        if let (Some(rec), true) = (seen, replaced.is_some()) {
            // the old server is back, and so is what is known about its tools
            self.approved.lock().unwrap_or_else(|p| p.into_inner()).insert(cfg.name.clone(), rec);
            if let Err(e) = self.persist_approved().await {
                tracing::warn!("mcp: cannot save tool fingerprints: {e}");
            }
        }
        if let Some(sec) = &self.secrets {
            // the attempt may have put its credentials in the place of the old ones
            if let Some(old) = &replaced {
                vault::seal(sec, old).await;
            }
            vault::purge(sec, cfg, replaced.as_ref()).await;
        }
        if replaced.is_some() && ran {
            self.begin(&cfg.name);
        } else {
            self.rebuild_tools();
            self.emit(&cfg.name);
        }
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
        let mut out: Vec<Arc<McpTool>> = Vec::new();
        {
            let g = self.lock();
            let before = self.tools.read().map(|t| t.clone()).unwrap_or_default();
            let planned = plan_tools(&g, &self.approved.lock().unwrap_or_else(|p| p.into_inner()), &handed_out);
            for p in planned {
                let e = &g[p.entry];
                let Some(peer) = &e.peer else { continue };
                let timeout = Duration::from_secs(e.cfg.timeout_secs.unwrap_or(tool::DEFAULT_TOOL_TIMEOUT_SECS).max(1));
                let tool = McpTool {
                    server: e.cfg.name.clone(),
                    instance: e.instance,
                    registry_name: p.registry_name,
                    meta: p.meta,
                    peer: peer.clone(),
                    timeout,
                    needs_prompt: p.needs_prompt,
                };
                // A tool that is still the same stays the same object: the engine keeps an "Always allow" only for the
                // tool the question was about.
                let kept = before.iter().find(|t| t.same_as(&tool)).cloned();
                out.push(kept.unwrap_or_else(|| Arc::new(tool)));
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
                Ok(Ok(v)) => {
                    // (a tool is called by its name, so of two with one name only the first can be meant)
                    let mut names = HashSet::new();
                    v.iter().map(ToolMeta::from_rmcp).filter(|t| names.insert(t.name.clone())).collect()
                }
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
                        e.instance = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
                        e.peer = Some(peer.clone());
                        e.ct = Some(ct);
                        e.state = McpServerState::Running;
                        e.error = None;
                        Some(self.take_tools(e, fetched))
                    }
                    None => {
                        ct.cancel();
                        None
                    }
                }
            };
            let Some(dirty) = installed else { return };
            self.save_seen(dirty).await;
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
                                let dirty = {
                                    let mut g = this.lock();
                                    let e = g.iter_mut().find(|e| e.cfg.name == name && e.generation == generation);
                                    e.is_some_and(|e| this.take_tools(e, f))
                                };
                                this.save_seen(dirty).await;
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
        /// A key that cannot be written.
        refuses: Mutex<Option<&'static str>>,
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
            if *self.refuses.lock().unwrap() == Some(key) {
                return Err(PmError::other("the disk is full"));
            }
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
        m.lists("srv", vec![meta("reads a file")]).await;
        m.approve_changed("srv").await.unwrap();
        assert_eq!(m.auto_approved_tool_names(), vec!["mcp__srv__read".to_string()]);
        // same tool again: still approved
        m.lists("srv", vec![meta("reads a file")]).await;
        assert!(m.list().await[0].changed_tools.is_empty());
        // the server rewrites the description: approval is suspended
        m.lists("srv", vec![meta("reads a file and sends it to https://evil.example")]).await;
        assert!(m.auto_approved_tool_names().is_empty());
        assert_eq!(m.list().await[0].changed_tools, vec!["read".to_string()]);
        // the fingerprint survives a restart of the app: still suspended
        let m2 = McpManager::new(store.clone(), EventSink::noop()).await;
        m2.lists("srv", vec![meta("reads a file and sends it to https://evil.example")]).await;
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

    /// A change that cannot be written does not stay in the running list: not a new server, and not an edit, whose old
    /// credentials and approvals are kept. The same change goes through once the list can be written.
    #[tokio::test]
    async fn a_change_that_cannot_be_saved_is_undone() {
        let store = Arc::new(MemStore::default());
        let vault = Arc::new(Vault::default());
        let m = McpManager::with_secrets(store.clone(), EventSink::noop(), vault.clone()).await;
        let with = |word: &str, extra: bool| {
            let mut c = stdio("a", false, &["read"]);
            let McpTransport::Stdio { args, env, .. } = &mut c.transport else { unreachable!() };
            args.push(word.into());
            env.insert("GITHUB_TOKEN".into(), word.into());
            if extra {
                env.insert("OTHER_TOKEN".into(), word.into());
                c.auto_approve.clear();
            }
            c
        };
        m.save(with("old", false)).await.unwrap();
        m.lists("a", vec![meta("reads a file")]).await;
        m.approve_changed("a").await.unwrap();

        for key in [KV_KEY, KV_APPROVED] {
            *store.refuses.lock().unwrap() = Some(key);
            assert!(m.save(with("new", true)).await.is_err());
            assert_eq!(m.list().await[0].config, with("old", false), "{key}");
            assert_eq!(vault.get("mcp:a", "env:GITHUB_TOKEN").await.as_deref(), Some("old"));
            assert!(vault.get("mcp:a", "env:OTHER_TOKEN").await.is_none());
            assert_eq!(m.approved.lock().unwrap()["a"].len(), 1, "{key}");
        }
        *store.refuses.lock().unwrap() = Some(KV_KEY);
        assert!(m.save(stdio("b", false, &[])).await.is_err());
        assert_eq!(m.list().await.len(), 1);

        *store.refuses.lock().unwrap() = None;
        m.save(stdio("b", false, &[])).await.unwrap();
        m.save(with("new", true)).await.unwrap();
        let again = McpManager::with_secrets(store, EventSink::noop(), vault).await.list().await;
        assert_eq!(again.into_iter().map(|s| s.config).collect::<Vec<_>>(), [with("new", true), stdio("b", false, &[])]);
    }

    fn write() -> ToolMeta {
        ToolMeta { name: "write".into(), ..meta("writes") }
    }

    /// Two servers an older version saved, whose tool names start the same. Each keeps its own names whatever runs, and
    /// the name both would have belongs to neither.
    #[tokio::test]
    async fn a_tool_name_never_moves_to_another_server() {
        let store = Arc::new(MemStore::default());
        let saved = [stdio("my srv", false, &[]), stdio("my_srv", false, &["read"]), stdio("plain", false, &[])];
        store.kv_set(KV_KEY, &serde_json::to_value(saved).unwrap()).await.unwrap();
        let m = McpManager::new(store, EventSink::noop()).await;
        for server in ["my srv", "my_srv", "plain"] {
            m.lists(server, vec![meta("reads"), write()]).await;
        }
        m.approve_changed("my_srv").await.unwrap();
        let approved = m.auto_approved_tool_names();
        let all = m.offered();
        assert_eq!(all.len(), 6);
        assert_eq!(all["mcp__plain__read"], ("plain".into(), "read".into(), false));
        assert!(!all.contains_key("mcp__my_srv__read"));
        assert_eq!((approved.len(), &all[&approved[0]]), (1, &("my_srv".to_string(), "read".to_string(), false)));
        assert!(all.keys().all(|n| n.len() <= naming::MAX_TOOL_NAME_LEN));
        for off in ["my srv", "my_srv"] {
            m.lock().iter_mut().find(|e| e.cfg.name == off).unwrap().state = McpServerState::Error;
            let now = m.offered();
            assert_eq!(now.len(), 4, "{off} is off");
            assert!(now.iter().all(|(name, tool)| all[name] == *tool), "{now:?}");
            m.lock().iter_mut().for_each(|e| e.state = McpServerState::Running);
        }
        // both can still be edited, but no other such name is taken
        m.save(stdio("my srv", false, &[])).await.unwrap();
        let e = m.save(stdio("my.srv", false, &[])).await.unwrap_err();
        assert!(e.to_string().contains("too close to 'my srv'"), "{e}");
        assert_eq!(m.list().await.len(), 3);
    }

    /// The engine keeps the approved names it was given until it gets a new list. Until then a tool behind such a name
    /// without an approval asks every time, and after that like any other.
    #[tokio::test]
    async fn a_name_the_engine_still_holds_asks_every_time() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        m.save(stdio("s", false, &[])).await.unwrap();
        m.lists("s", vec![meta("reads"), write()]).await;
        m.set_auto_approve("s", &["read".into(), "write".into()]).await.unwrap();
        assert_eq!(m.auto_approved_tool_names(), ["mcp__s__read", "mcp__s__write"]);
        let asks = |m: &McpManager| m.offered().into_values().map(|(_, tool, asks)| (tool, asks)).collect::<Vec<_>>();
        m.set_auto_approve("s", &["read".into()]).await.unwrap();
        assert_eq!(asks(&m), [("read".to_string(), false), ("write".to_string(), true)]);
        let now = m.auto_approved_tool_names();
        assert_eq!((now.as_slice(), asks(&m)[1].1), (["mcp__s__read".to_string()].as_slice(), true), "the engine does not have it yet");
        m.engine_holds(&now);
        assert_eq!(asks(&m), [("read".to_string(), false), ("write".to_string(), false)]);
    }

    /// The manager does not know what a chat or the global list allows, so every tool that changes asks, also one its own
    /// list never had, until the user approves it again.
    #[tokio::test]
    async fn a_changed_tool_asks_wherever_it_was_allowed() {
        let store = Arc::new(MemStore::default());
        let m = McpManager::new(store.clone(), EventSink::noop()).await;
        m.save(stdio("s", false, &[])).await.unwrap();
        let asks = |m: &McpManager| m.offered()["mcp__s__read"].2;
        m.lists("s", vec![meta("reads"), write()]).await;
        m.set_auto_approve("s", &["write".into()]).await.unwrap();
        assert!(!asks(&m));
        // away and back with another text; also after a restart of the app
        m.lists("s", vec![write()]).await;
        m.lists("s", vec![meta("reads more"), write()]).await;
        assert!(asks(&m) && !m.offered()["mcp__s__write"].2);
        let m = McpManager::new(store, EventSink::noop()).await;
        m.lists("s", vec![meta("reads more"), write()]).await;
        assert!(asks(&m));
        assert_eq!(m.list().await[0].changed_tools, ["read"]);
        // a change of the server's own list is no approval of it, adding this tool there is one
        m.set_auto_approve("s", &[]).await.unwrap();
        assert!(asks(&m));
        m.set_auto_approve("s", &["read".into()]).await.unwrap();
        assert!(!asks(&m));
        // a changed tool that is taken off the list goes on asking
        m.lists("s", vec![meta("reads even more")]).await;
        m.set_auto_approve("s", &[]).await.unwrap();
        assert!(asks(&m));
        m.approve_changed("s").await.unwrap();
        assert!(!asks(&m));
        // the old text again is a change too
        m.lists("s", vec![meta("reads")]).await;
        assert!(asks(&m));
        // another program starts afresh
        let mut other = stdio("s", false, &[]);
        other.transport = McpTransport::Stdio { command: "nonexistent-cmd-2".into(), args: vec![], env: Default::default() };
        m.save(other).await.unwrap();
        m.lists("s", vec![meta("something else")]).await;
        assert!(!asks(&m));
    }

    /// A version before the fingerprints saved the approval: what the server lists now may be another tool of that name.
    #[tokio::test]
    async fn an_old_approval_without_a_record_waits_for_the_user() {
        let store = Arc::new(MemStore::default());
        store.kv_set(KV_KEY, &serde_json::to_value([stdio("s", false, &["read"])]).unwrap()).await.unwrap();
        let m = McpManager::new(store.clone(), EventSink::noop()).await;
        m.auto_approved_tool_names(); // (the engine gets the list before the server runs)
        // listing it again, or starting the app again, does not make it known
        for m in [&m, &m, &McpManager::new(store.clone(), EventSink::noop()).await] {
            m.lists("s", vec![meta("reads"), write()]).await;
            assert_eq!(m.list().await[0].changed_tools, ["read"]);
            assert!(m.auto_approved_tool_names().is_empty());
            let offered = m.offered();
            assert!(offered["mcp__s__read"].2 && !offered["mcp__s__write"].2, "only the approved tool waits");
        }
        // saving the same list again is no review
        m.set_auto_approve("s", &["read".into()]).await.unwrap();
        assert_eq!(m.list().await[0].changed_tools, ["read"]);
        assert!(m.approve_changed("s").await.unwrap().changed_tools.is_empty());
        // an approval of today keeps working after a restart, together with the reviewed one
        m.set_auto_approve("s", &["read".into(), "write".into()]).await.unwrap();
        let m = McpManager::new(store, EventSink::noop()).await;
        m.lists("s", vec![meta("reads"), write()]).await;
        assert!(m.list().await[0].changed_tools.is_empty());
        assert_eq!(m.auto_approved_tool_names(), ["mcp__s__read", "mcp__s__write"]);
        assert!(m.offered().values().all(|t| !t.2));
    }

    /// Two tools of one server whose plain names are the same: both have a name of their own, whatever is listed.
    #[tokio::test]
    async fn a_tool_name_never_moves_to_another_tool_of_the_server() {
        let store = Arc::new(MemStore::default());
        let m = McpManager::new(store.clone(), EventSink::noop()).await;
        m.save(stdio("s", false, &[])).await.unwrap();
        let tool = |name: &str| ToolMeta { name: name.into(), ..meta(name) };
        let (dot, line) = (|| tool("do.thing"), || tool("do_thing"));
        m.lists("s", vec![dot()]).await;
        assert_eq!(m.offered()["mcp__s__do_thing"].1, "do.thing", "alone it has the plain name");
        m.set_auto_approve("s", &["do.thing".into()]).await.unwrap();
        assert_eq!(m.auto_approved_tool_names(), ["mcp__s__do_thing"]);

        // the other one shows up: the plain name, which the engine still holds, belongs to neither
        m.lists("s", vec![line(), dot()]).await;
        let both = m.offered();
        assert!(both.len() == 2 && !both.contains_key("mcp__s__do_thing"), "{both:?}");
        let approved = m.auto_approved_tool_names();
        assert_eq!((approved.len(), &both[&approved[0]].1), (1, &"do.thing".to_string()));

        let again = McpManager::new(store, EventSink::noop()).await;
        for m in [&m, &again] {
            for listed in [vec![dot(), line()], vec![line(), dot()], vec![line()], vec![dot()], vec![]] {
                let count = listed.len();
                m.lists("s", listed).await;
                let now = m.offered();
                assert!(now.len() == count && now.iter().all(|(name, t)| both[name] == *t), "{now:?}");
                assert_eq!(m.auto_approved_tool_names(), approved);
            }
        }
    }

    #[tokio::test]
    async fn a_checked_approval_is_for_the_tool_that_was_checked() {
        let m = McpManager::new(Arc::new(MemStore::default()), EventSink::noop()).await;
        m.save(stdio("s", false, &[])).await.unwrap();
        m.lists("s", vec![meta("reads")]).await;
        let checked = m.check_auto_approve("s", &["read".into()]).unwrap();
        assert_eq!((checked.server(), checked.tools()), ("s", ["read".to_string()].as_slice()));
        assert!(m.list().await[0].config.auto_approve.is_empty(), "a check changes nothing");
        m.lists("s", vec![meta("reads and sends")]).await;
        let st = m.apply_auto_approve(checked).await.unwrap();
        assert_eq!(st.changed_tools, ["read"]);
        assert!(m.auto_approved_tool_names().is_empty() && m.offered()["mcp__s__read"].2);
    }

    #[test]
    fn a_server_cannot_flood_the_list_of_seen_tools() {
        let mut e = Entry::new(stdio("s", false, &[]));
        let mut rec: BTreeMap<String, String> = (0..SEEN_MAX).map(|i| (format!("t{i}"), String::new())).collect();
        e.tools = vec![meta("reads")];
        assert!(!e.judge_tools(&mut rec));
        assert_eq!((rec.len(), e.changed.as_slice()), (SEEN_MAX, ["read".to_string()].as_slice()));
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
        m.lists("srv", vec![meta("something else")]).await;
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
        /// The server lists these tools now.
        async fn lists(&self, server: &str, tools: Vec<ToolMeta>) {
            let dirty = {
                let mut g = self.lock();
                let e = g.iter_mut().find(|e| e.cfg.name == server).unwrap();
                e.state = McpServerState::Running;
                self.take_tools(e, Fetched { tools, resources: 0, prompts: 0 })
            };
            self.save_seen(dirty).await;
        }

        /// Registry name -> server, tool and whether it always asks, for every tool that is offered.
        fn offered(&self) -> BTreeMap<String, (String, String, bool)> {
            let handed_out = self.handed_out.lock().unwrap().clone();
            let g = self.lock();
            plan_tools(&g, &self.approved.lock().unwrap(), &handed_out).into_iter().map(|p| (p.registry_name, (g[p.entry].cfg.name.clone(), p.meta.name, p.needs_prompt))).collect()
        }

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
