//! Skills and plugins (Agent Skills format, Claude-Code / Cowork style plugins).
//!
//! OpenClaw methods the stock Skills pages call, answered from the filesystem skills of `pm_engine::skills`:
//! * `skills.status`          installed skills (project / user / plugin / bundled) as a `SkillStatusReport`
//! * `skills.update`          `{skillKey, enabled}` switch one skill; `{source:"clawhub", slug?|all}` reinstall plugins
//! * `skills.skillCard`       the SKILL.md of an installed skill
//! * `skills.search|categories|detail|install`   the plugin catalog (bundled collections + added marketplaces)
//!   mapped on the "registry" screens; `installRef` is `<collection>/<plugin>`
//! * `skills.securityVerdicts`  empty list (nothing is scanned remotely)
//! * `skills.library.list`    empty (the shared team skill library is an OpenClaw server feature)
//! * `plugins.list`          installed Polymind plugins, read-only, for the Plugins page / Skill Workshop availability check
//!
//! Polymind-only (`polymind.skills.*`):
//! * `list {cwd?}`            skills + installed plugins + marketplaces
//! * `read {key, file?}`      SKILL.md body / a bundled file of a skill
//! * `setEnabled {kind:"skill"|"plugin", key, enabled}`
//! * `catalog {query?}`       collections with their plugins
//! * `install {ref}|{path}|{url, subdir?, ref?}`   from the catalog, a local folder or a git URL (git clone, no scripts run)
//! * `uninstall {name, removeServers?}`   answers with the imported MCP servers that stay (`mcpServersLeft`)
//! * `marketplaceAdd {url|path}` / `marketplaceRemove {id}`
//! * `mcpPreview {plugin}` / `mcpImport {plugin, names[], confirmed:true, confirmedCommands[]}`  plugin `.mcp.json`
//!   servers; nothing starts until the user confirmed the exact command lines, and only what this window's last
//!   `mcpPreview` showed (commands, addresses, variables) can be imported. Auto-approvals in the file are ignored,
//!   and a server the file switches off stays off
//!
//! Plugin hooks are never executed (reported in `hooksIgnored`). Scripts bundled with a skill are only ever read.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use pm_engine::skills::{self as sk, MarketPlugin, Marketplace, PluginInfo, PluginSource, Roots, SkillRecord, SkillSource};
use pm_types::*;
use serde_json::{json, Map, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "skills.status",
    "skills.update",
    "skills.skillCard",
    "skills.search",
    "skills.categories",
    "skills.detail",
    "skills.install",
    "skills.securityVerdicts",
    "skills.library.list",
    "plugins.list",
    "polymind.skills.list",
    "polymind.skills.read",
    "polymind.skills.setEnabled",
    "polymind.skills.catalog",
    "polymind.skills.install",
    "polymind.skills.uninstall",
    "polymind.skills.marketplaceAdd",
    "polymind.skills.marketplaceRemove",
    "polymind.skills.mcpPreview",
    "polymind.skills.mcpImport",
];

const EV_CHANGED: &str = "skills.changed";
const REGISTRY: &str = "polymind";
const GIT_TIMEOUT: Duration = Duration::from_secs(240);

/// Does this module serve `method` (the OpenClaw `skills.*` names are not `polymind.` prefixed)?
pub fn handles(method: &str) -> bool {
    METHODS.contains(&method)
}

/// Errors of these methods the user reads: English text (`{}` = the variable part), Turkish text, stable
/// `details.code`. The page words the reasons it knows by code; the rest is shown as sent, so it follows the language.
const ERRORS: &[(&str, &str, &str)] = &[
    (
        "already installed: a plugin named '{}' is already installed from another source; remove it first or replace it",
        "'{}' adlı bir eklenti başka bir kaynaktan zaten kurulu; önce onu kaldırın ya da yerine geçmesini seçin.",
        "NAME_TAKEN",
    ),
    ("folder not found: {}", "Klasör bulunamadı: {}", "folder_not_found"),
    ("skill not found: {}", "Beceri bulunamadı: {}", "skill_not_found"),
    ("plugin not installed: {}", "Eklenti kurulu değil: {}", "plugin_not_installed"),
    ("not found: plugin '{}'", "Eklenti kurulu değil: {}", "plugin_not_installed"),
    ("unknown catalog entry: {}", "Katalogda böyle bir kayıt yok: {}", "unknown_entry"),
    ("the plugin is too large to install (limit 20000 files / 120 MB)", "Eklenti kurulamayacak kadar büyük (sınır 20000 dosya / 120 MB).", "too_large"),
    (INSTALLED_COPY, "Bu, kurulu bir eklentinin kopyası. Eklentinin geldiği klasörü seçin.", "installed_copy"),
    (CONTAINS_PLUGINS, "Bu klasör, eklentilerin kurulduğu klasörü içeriyor. Yalnızca eklentinin kendi klasörünü seçin.", "contains_plugins_folder"),
    ("the sub-folder must be a relative path", "Alt klasör göreli bir yol olmalı.", "bad_subfolder"),
    ("sub-folder not found in the repository: {}", "Alt klasör bulunamadı: {}", "bad_subfolder"),
    ("marketplace not found (bundled collections cannot be removed)", "Koleksiyon bulunamadı (hazır gelen koleksiyonlar kaldırılamaz).", "unknown_marketplace"),
    ("this plugin has no MCP servers", "Bu eklentide MCP sunucusu yok.", "no_mcp_servers"),
    ("this plugin has no MCP server named '{}'", "Bu eklentide '{}' adlı bir MCP sunucusu yok.", "unknown_server"),
    (STALE_COMMANDS, "Onaylanan komutlar çalışacak olanlarla aynı değil; yeniden inceleyin.", "commands_changed"),
];
const CONTAINS_PLUGINS: &str = "this folder contains the folder plugins are installed in; choose the plugin's own folder";
const INSTALLED_COPY: &str = "this folder is the installed copy of a plugin; choose the folder the plugin came from";
const STALE_COMMANDS: &str = "the confirmed commands do not match the ones that will run; review them again";

/// Held while the switches (`skills-state.json`) or the marketplace list is read, changed and written: two windows
/// changing different entries at once would otherwise lose one of the changes.
static FILES: Mutex<()> = Mutex::new(());

fn files_lock() -> std::sync::MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `e` with its stable code and, for a Turkish window, its Turkish text (see [`ERRORS`]).
fn worded(mut e: RpcError, tr: bool) -> RpcError {
    let msg = e.message.strip_prefix("invalid: ").unwrap_or(&e.message).to_string();
    for (en, trm, code) in ERRORS {
        if let Some(t) = super::feat_automation::tr_lookup(&[(en, trm)], &msg) {
            e.message = if tr { t } else { msg };
            return if e.details.is_none() { e.with_detail_code(code) } else { e };
        }
    }
    e
}

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    let r = dispatch_inner(ctx, method, p).await?;
    Some(r.map_err(|e| worded(e, crate::translate::prefers_turkish(ctx))))
}

async fn dispatch_inner(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "skills.status" => skills_status(ctx, p).await,
        "skills.update" => skills_update(ctx, p).await,
        "skills.skillCard" => skills_skill_card(ctx, p).await,
        "skills.search" => skills_search(ctx, p).await,
        "skills.categories" => skills_categories(ctx).await,
        "skills.detail" => skills_detail(ctx, p).await,
        "skills.install" => skills_install(ctx, p).await,
        "skills.library.list" => Ok(json!({ "entries": [], "profileId": null, "multipleProfiles": false, "defaultTarget": "unavailable", "canManageWorkspace": false, "defaultSelectionLimit": 0 })),
        "plugins.list" => plugins_list(ctx, p).await,
        "skills.securityVerdicts" => Ok(json!({ "schema": "openclaw.skills.security-verdicts.v1", "items": [] })),
        "polymind.skills.list" => list(ctx, p).await,
        "polymind.skills.read" => read(ctx, p).await,
        "polymind.skills.setEnabled" => set_enabled(ctx, p).await,
        "polymind.skills.catalog" => catalog_method(ctx, p).await,
        "polymind.skills.install" => install_method(ctx, p).await,
        "polymind.skills.uninstall" => uninstall(ctx, p).await,
        "polymind.skills.marketplaceAdd" => marketplace_add(ctx, p).await,
        "polymind.skills.marketplaceRemove" => marketplace_remove(ctx, p).await,
        "polymind.skills.mcpPreview" => mcp_preview(ctx, p).await,
        "polymind.skills.mcpImport" => mcp_import(ctx, p).await,
        _ => return None,
    })
}

// ------------------------------------------------------------------ helpers

fn roots(ctx: &UiCtx, cwd: Option<&Path>) -> Roots {
    Roots::new(cwd, ctx.deps.engine.home_dir().as_deref())
}

/// Search form of a text: the case is ignored, also for the Turkish i's ("İ" and "I" find "i"), as the page does.
fn fold(s: &str) -> String {
    pm_knowledge::text::fold(s)
}

/// `~/...` under the home folder this server works with (the demo has its own, not the user's real one).
fn expand_home(ctx: &UiCtx, path: &str) -> PathBuf {
    let rest = path.strip_prefix("~/").or_else(|| if cfg!(windows) { path.strip_prefix("~\\") } else { None }).or((path == "~").then_some(""));
    match (rest, ctx.deps.engine.home_dir()) {
        (Some(""), Some(h)) => h,
        (Some(r), Some(h)) => h.join(r),
        _ => PathBuf::from(pm_media::expand_home(path)),
    }
}

/// The folder with its links and `.`/trailing separators resolved, to compare two spellings of one folder.
fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.components().collect())
}

fn blocking_err(e: tokio::task::JoinError) -> RpcError {
    RpcError::unavailable(format!("background task failed: {e}"))
}

async fn cwd_of(ctx: &Arc<UiCtx>, p: &Value) -> Option<PathBuf> {
    if let Some(c) = p_str(p, "cwd") {
        let pb = PathBuf::from(c);
        if pb.is_dir() {
            return Some(pb);
        }
    }
    let key = p_str(p, "sessionKey")?;
    let s = ctx.resolve_session(key, p_str(p, "agentId"), false).await.ok()?;
    s.cwd.filter(|p| p.is_dir())
}

fn changed(ctx: &UiCtx) {
    ctx.emit_event(EV_CHANGED, json!({ "ts": now() }));
}

fn source_wire(r: &SkillRecord) -> &'static str {
    match r.source {
        SkillSource::Project => "openclaw-workspace",
        SkillSource::User | SkillSource::Plugin => "openclaw-managed",
        SkillSource::Compat => "openclaw-extra",
        SkillSource::Bundled => "openclaw-bundled",
    }
}

fn skill_json(r: &SkillRecord) -> Value {
    json!({
        "key": r.key,
        "name": r.name,
        "description": r.description,
        "source": r.source.as_str(),
        "plugin": r.plugin,
        "enabled": r.enabled,
        "modelHidden": r.model_hidden,
        "userInvocable": r.user_invocable,
        "license": r.license,
        "compatibility": r.compatibility,
        "argumentHint": r.argument_hint,
        "allowedTools": r.allowed_tools,
        "homepage": r.homepage,
        "path": r.file.display().to_string(),
        "dir": r.dir.display().to_string(),
        "sizeBytes": r.size_bytes,
    })
}

fn status_entry(r: &SkillRecord, plugin_meta: Option<&sk::InstallMeta>) -> Value {
    let mut v = json!({
        "name": r.key,
        "description": r.description,
        "source": source_wire(r),
        "filePath": r.file.display().to_string(),
        "baseDir": r.dir.display().to_string(),
        "skillKey": r.key,
        "bundled": r.source == SkillSource::Bundled,
        "always": false,
        "disabled": !r.enabled,
        "blockedByAllowlist": false,
        "blockedByAgentFilter": false,
        "eligible": r.enabled,
        "platformIncompatible": false,
        "modelVisible": !r.model_hidden,
        "userInvocable": r.user_invocable,
        "commandVisible": r.user_invocable,
        "requirements": { "anyBins": [], "bins": [], "env": [], "config": [], "os": [] },
        "missing": { "anyBins": [], "bins": [], "env": [], "config": [], "os": [] },
        "configChecks": [],
        "install": [],
        "skillCard": { "present": true, "path": r.file.display().to_string(), "sizeBytes": r.size_bytes },
        "plugin": r.plugin,
    });
    if let Some(h) = &r.homepage {
        v["homepage"] = json!(h);
    }
    if let (Some(plugin), Some(meta)) = (&r.plugin, plugin_meta) {
        if let Some(rf) = meta.source.strip_prefix("catalog:") {
            v["clawhub"] = json!({
                "status": "linked",
                "valid": true,
                "registry": REGISTRY,
                "slug": plugin,
                "ownerHandle": rf.split_once('/').map(|(c, _)| c).unwrap_or(""),
                "requestedReference": rf,
                "installedVersion": meta.version.clone().unwrap_or_else(|| "1".into()),
            });
        }
    }
    v
}

/// Whether the MCP server `s` was imported from `plugin`. A server of the same name the user added after deleting that
/// one is not the plugin's. Servers imported before they were marked are known by what they run: `entries` is the
/// plugin's `.mcp.json`.
fn is_plugins_server(s: &McpServerConfig, plugin: &str, entries: &[McpEntry]) -> bool {
    match &s.catalog_id {
        Some(id) => *id == super::polymind_studio::plugin_mark(plugin),
        None => entries.iter().filter_map(|(_, c)| c.as_ref().ok()).any(|c| c.name == s.name && same_transport(&c.transport, &s.transport)),
    }
}

fn same_transport(a: &McpTransport, b: &McpTransport) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

/// The servers named in the plugin's install record that exist and are still the plugin's.
fn imported_servers(info: &PluginInfo, recorded: &[String], servers: &[McpServerConfig]) -> Vec<String> {
    let entries = info.mcp_json.as_deref().and_then(|t| mcp_entries(t).ok()).unwrap_or_default();
    recorded.iter().filter(|n| servers.iter().any(|s| s.name == **n && is_plugins_server(s, &info.name, &entries))).cloned().collect()
}

async fn mcp_configs(ctx: &UiCtx) -> Vec<McpServerConfig> {
    ctx.deps.mcp.list().await.into_iter().map(|s| s.config).collect()
}

fn plugin_json(info: &PluginInfo, state: &sk::SkillsState, servers: &[McpServerConfig]) -> Value {
    let meta = sk::read_install_meta(&info.dir).unwrap_or_default();
    json!({
        "name": info.name,
        "version": info.version,
        "description": info.description,
        "author": info.author,
        "homepage": info.homepage,
        "license": info.license,
        "keywords": info.keywords,
        "skills": info.skill_dirs.len(),
        "commands": info.command_files.len(),
        "mcpServers": info.mcp_server_names,
        "mcpImported": imported_servers(info, &meta.mcp_imported, servers),
        "hooksIgnored": info.hooks_ignored,
        "enabled": !state.disabled_plugins.contains(&info.name),
        "source": meta.source,
        "installedAt": meta.installed_at,
        "dir": info.dir.display().to_string(),
    })
}

fn installed_plugins(roots: &Roots) -> Vec<PluginInfo> {
    sk::installed_plugin_dirs(roots).iter().filter_map(|d| sk::read_plugin(d).ok()).collect()
}

// ------------------------------------------------------------------ marketplaces (bundled + added)

struct Collection {
    id: String,
    name: String,
    owner: Option<String>,
    origin: &'static str, // bundled | git | folder
    dir: PathBuf,
    url: Option<String>,
    market: Marketplace,
}

fn marketplaces_index(roots: &Roots) -> Option<PathBuf> {
    roots.home.as_ref().map(|h| h.join(".polymind").join("marketplaces.json"))
}

fn read_index(roots: &Roots) -> Vec<Value> {
    marketplaces_index(roots)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
        .unwrap_or_default()
}

fn write_index(roots: &Roots, list: &[Value]) -> Result<(), RpcError> {
    let p = marketplaces_index(roots).ok_or_else(|| RpcError::unavailable("no home directory"))?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| RpcError::unavailable(e.to_string()))?;
    }
    std::fs::write(&p, serde_json::to_vec_pretty(list).unwrap_or_default()).map_err(|e| RpcError::unavailable(e.to_string()))
}

fn load_collections(roots: &Roots) -> Vec<Collection> {
    let mut out = Vec::new();
    if let Some(b) = &roots.bundled {
        for (id, dir, market) in sk::bundled_collections(b) {
            out.push(Collection { id, name: market.name.clone(), owner: market.owner.clone(), origin: "bundled", dir, url: None, market });
        }
    }
    for e in read_index(roots) {
        let id = e["id"].as_str().unwrap_or("").to_string();
        let origin = if e["origin"] == "git" { "git" } else { "folder" };
        let dir = e["path"].as_str().map(PathBuf::from).unwrap_or_default();
        let mp_file = dir.join(".claude-plugin").join("marketplace.json");
        let Ok(text) = std::fs::read_to_string(&mp_file) else { continue };
        let Ok(market) = sk::parse_marketplace(&text) else { continue };
        if id.is_empty() || out.iter().any(|c| c.id == id) {
            continue;
        }
        out.push(Collection { id, name: market.name.clone(), owner: market.owner.clone(), origin, dir, url: e["url"].as_str().map(String::from), market });
    }
    out
}

fn find_entry<'a>(cols: &'a [Collection], rf: &str) -> Option<(&'a Collection, &'a MarketPlugin)> {
    let (cid, name) = rf.rsplit_once('/')?;
    let cid = cid.trim_start_matches('@');
    let c = cols.iter().find(|c| c.id == cid)?;
    let p = c.market.plugins.iter().find(|p| p.name == name)?;
    Some((c, p))
}

fn entry_json(c: &Collection, p: &MarketPlugin, installed: &HashSet<String>) -> Value {
    let local = sk::resolve_local(&c.dir, p);
    let info = local.as_deref().and_then(sk::plugin_summary);
    let (kind, url) = match &p.source {
        PluginSource::Local(_) => ("local", None),
        PluginSource::Git { url, .. } => ("git", Some(url.clone())),
        PluginSource::Unsupported(_) => ("unsupported", None),
    };
    json!({
        "ref": format!("{}/{}", c.id, p.name),
        "collection": c.id,
        "name": p.name,
        "displayName": p.display_name,
        "description": p.description,
        "category": p.category,
        "version": p.version.clone().or_else(|| info.as_ref().and_then(|i| i.version.clone())),
        "homepage": p.homepage,
        "kind": if kind == "local" && local.is_none() { "missing" } else { kind },
        "url": url,
        "skills": info.as_ref().map(|i| i.skill_dirs.len()),
        "commands": info.as_ref().map(|i| i.command_files.len()),
        "mcpServers": info.as_ref().map(|i| i.mcp_server_names.clone()),
        "license": info.as_ref().and_then(|i| i.license.clone()),
        "installed": installed.contains(&p.name),
        "installable": matches!(kind, "local" | "git") && !(kind == "local" && local.is_none()),
    })
}

fn collections_json(roots: &Roots, cols: &[Collection], query: Option<&str>) -> Vec<Value> {
    let installed: HashSet<String> = installed_plugins(roots).into_iter().map(|i| i.name).collect();
    let q = query.map(fold);
    cols.iter()
        .map(|c| {
            let mut ordered: Vec<&MarketPlugin> = c.market.plugins.iter().collect();
            ordered.sort_by_key(|p| !matches!(p.source, PluginSource::Local(_))); // folders of the collection first, remote git entries after
            let plugins: Vec<Value> = ordered
                .into_iter()
                .filter(|p| match &q {
                    Some(q) => fold(&p.name).contains(q) || fold(&p.display_name).contains(q) || fold(&p.description).contains(q) || fold(p.category.as_deref().unwrap_or("")).contains(q),
                    None => true,
                })
                .map(|p| entry_json(c, p, &installed))
                .collect();
            json!({ "id": c.id, "name": c.name, "owner": c.owner, "origin": c.origin, "url": c.url, "plugins": plugins })
        })
        .collect()
}

// ------------------------------------------------------------------ git

fn valid_git_url(raw: &str) -> Result<String, RpcError> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 500 || t.starts_with('-') || t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(RpcError::invalid("invalid git URL"));
    }
    if let Some(rest) = t.strip_prefix("https://") {
        // no git address needs them, and a token there would be kept and shown the same way
        if rest.contains(['?', '#']) {
            return Err(RpcError::invalid("invalid git URL (`?` and `#` are not supported; give a branch as `ref`)"));
        }
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        // `https://user:token@host/...` would keep a password in the saved marketplace list and in git's error text
        if host.is_empty() || host.contains('@') {
            return Err(RpcError::invalid("invalid git URL (a user name or password in the URL is not supported)"));
        }
        return Ok(t.to_string());
    }
    // owner/repo shorthand = GitHub
    let parts: Vec<&str> = t.trim_end_matches(".git").split('/').collect();
    let ok = |s: &str| !s.is_empty() && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if parts.len() == 2 && parts.iter().all(|s| ok(s)) {
        return Ok(format!("https://github.com/{}/{}.git", parts[0], parts[1]));
    }
    Err(RpcError::invalid("only https:// git URLs (or owner/repo for GitHub) can be imported").with_detail_code("only_https"))
}

fn valid_ref(r: &str) -> Result<(), RpcError> {
    if r.is_empty() || r.len() > 200 || r.starts_with('-') || !r.chars().all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c)) {
        return Err(RpcError::invalid("invalid git ref"));
    }
    Ok(())
}

/// Shallow `git clone` into `dest`. No hooks, submodules, LFS smudge or credential prompts; nothing from the
/// repository is executed.
async fn git_clone(url: &str, git_ref: Option<&str>, dest: &Path) -> Result<(), RpcError> {
    let url = valid_git_url(url)?;
    if let Some(r) = git_ref {
        valid_ref(r)?;
    }
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-c").arg("core.symlinks=false").arg("-c").arg("core.fsmonitor=false").arg("-c").arg("protocol.allow=never").arg("-c").arg("protocol.https.allow=always").arg("-c").arg("filter.lfs.smudge=").arg("-c").arg("filter.lfs.process=").arg("-c").arg("filter.lfs.required=false");
    cmd.arg("clone").arg("--depth").arg("1").arg("--single-branch").arg("--no-tags");
    if let Some(r) = git_ref {
        cmd.arg("--branch").arg(r);
    }
    cmd.arg("--").arg(&url).arg(dest);
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_LFS_SKIP_SMUDGE", "1").env("GCM_INTERACTIVE", "never").env("GIT_ASKPASS", "echo");
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            RpcError::unavailable("git is not installed (needed to import from a URL)").with_detail_code("git_missing")
        } else {
            RpcError::unavailable(format!("could not start git: {e}")).with_detail_code("git_failed")
        }
    })?;
    let out = match tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(RpcError::unavailable(format!("git failed: {e}")).with_detail_code("git_failed")),
        Err(_) => return Err(RpcError::unavailable("git clone timed out").with_detail_code("git_timeout")),
    };
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let last = msg.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("git clone failed");
        return Err(RpcError::invalid(format!("git clone failed: {}", last.trim())).with_detail_code("git_failed"));
    }
    Ok(())
}

fn temp_clone_dir() -> PathBuf {
    std::env::temp_dir().join(format!("polymind-clone-{}", new_id()))
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn join_subdir(base: &Path, sub: Option<&str>) -> Result<PathBuf, RpcError> {
    match sub.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(base.to_path_buf()),
        Some(s) => {
            let rel = Path::new(s.trim_start_matches("./"));
            if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                return Err(RpcError::invalid("the sub-folder must be a relative path"));
            }
            let d = base.join(rel);
            if !d.is_dir() {
                return Err(RpcError::invalid(format!("sub-folder not found in the repository: {s}")));
            }
            Ok(d)
        }
    }
}

// ------------------------------------------------------------------ install core

struct Installed {
    plugin: PluginInfo,
}

/// `replace` = the user confirmed replacing a plugin of the same name installed from another source. Without it such
/// an install is refused with `details.code` `NAME_TAKEN`, so the page can ask and send it again (S2-62).
async fn install_from_dir(roots: &Roots, dir: PathBuf, hint: Option<String>, source: String, replace: bool) -> Result<Installed, RpcError> {
    let roots = roots.clone();
    let plugin = tokio::task::spawn_blocking(move || sk::install_plugin_dir_with(&roots, &dir, hint.as_deref(), &source, replace)).await.map_err(blocking_err)?.map_err(name_taken)?;
    Ok(Installed { plugin })
}

/// An install refused because the name is taken carries a code the page can act on (offer Replace).
fn name_taken(e: PmError) -> RpcError {
    let taken = e.to_string().contains(sk::NAME_TAKEN);
    let r: RpcError = e.into();
    if taken {
        r.with_detail_code("NAME_TAKEN")
    } else {
        r
    }
}

async fn install_catalog_entry(ctx: &UiCtx, roots: &Roots, rf: &str, replace: bool) -> Result<Installed, RpcError> {
    let r2 = roots.clone();
    let cols = tokio::task::spawn_blocking(move || load_collections(&r2)).await.map_err(blocking_err)?;
    let (c, p) = find_entry(&cols, rf).ok_or_else(|| RpcError::invalid(format!("unknown catalog entry: {rf}")))?;
    let source = format!("catalog:{}/{}", c.id, p.name);
    let _ = ctx;
    match &p.source {
        PluginSource::Local(_) => {
            let dir = sk::resolve_local(&c.dir, p).ok_or_else(|| RpcError::invalid("this plugin is not part of the bundled copy"))?;
            install_from_dir(roots, dir, Some(p.name.clone()), source, replace).await
        }
        PluginSource::Git { url, subdir, git_ref } => {
            let tmp = TempDir(temp_clone_dir());
            git_clone(url, git_ref.as_deref(), &tmp.0).await?;
            let dir = join_subdir(&tmp.0, subdir.as_deref())?;
            install_from_dir(roots, dir, Some(p.name.clone()), source, replace).await
        }
        PluginSource::Unsupported(k) => Err(RpcError::invalid(format!("plugin source type '{k}' is not supported (only folders in the collection and git URLs)"))),
    }
}

fn warnings_for(info: &PluginInfo) -> Vec<String> {
    let mut w = vec![];
    if !info.mcp_server_names.is_empty() {
        let shown: Vec<&str> = info.mcp_server_names.iter().take(4).map(String::as_str).collect();
        let more = info.mcp_server_names.len().saturating_sub(shown.len());
        w.push(format!("Includes {} MCP server(s) ({}{}). They are not started: review and import them first.", info.mcp_server_names.len(), shown.join(", "), if more > 0 { format!(", +{more} more") } else { String::new() }));
    }
    if !info.hooks_ignored.is_empty() {
        w.push("Hooks in this plugin are ignored (Polymind never runs plugin hooks).".into());
    }
    w
}

fn install_result(info: &PluginInfo, state: &sk::SkillsState, servers: &[McpServerConfig]) -> Value {
    json!({ "kind": "plugin", "plugin": plugin_json(info, state, servers), "warnings": warnings_for(info) })
}

// ------------------------------------------------------------------ OpenClaw methods

async fn skills_status(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let cwd = cwd_of(ctx, p).await;
    let r = roots(ctx, cwd.as_deref());
    let rr = r.clone();
    let (all, plugins) = tokio::task::spawn_blocking(move || (sk::discover(&rr), installed_plugins(&rr))).await.map_err(blocking_err)?;
    if p_str(p, "projection") == Some("names") {
        return Ok(json!({ "skills": all.iter().filter(|s| s.enabled).map(|s| json!({ "name": s.key })).collect::<Vec<_>>() }));
    }
    let metas: BTreeMap<String, sk::InstallMeta> = plugins.iter().map(|i| (i.name.clone(), sk::read_install_meta(&i.dir).unwrap_or_default())).collect();
    let skills: Vec<Value> = all.iter().map(|s| status_entry(s, s.plugin.as_ref().and_then(|n| metas.get(n)))).collect();
    Ok(json!({
        "workspaceDir": cwd.map(|c| c.display().to_string()).unwrap_or_default(),
        "managedSkillsDir": r.user_skills_dir().map(|d| d.display().to_string()).unwrap_or_default(),
        "skills": skills,
    }))
}

async fn skills_update(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    if p_str(p, "source") == Some("clawhub") {
        return reinstall_plugins(ctx, p).await;
    }
    let key = p_str(p, "skillKey").ok_or_else(|| RpcError::invalid("skillKey required"))?.to_string();
    if p_has(p, "apiKey") || p_has(p, "env") {
        return Err(RpcError::invalid("skills do not take API keys here: add the key under Accounts"));
    }
    let Some(enabled) = p_bool(p, "enabled") else { return Ok(json!({ "ok": true, "skillKey": key })) };
    set_skill_enabled(ctx, &key, enabled).await?;
    Ok(json!({ "ok": true, "skillKey": key, "config": { "enabled": enabled } }))
}

async fn set_skill_enabled(ctx: &Arc<UiCtx>, key: &str, enabled: bool) -> Result<(), RpcError> {
    let r = roots(ctx, None);
    let key = key.to_string();
    // Only a skill that exists can be switched off. A project's own skills are found from its folder, and the page does
    // not say which project it shows, so every known project and chat folder is looked at (home first).
    let mut dirs: Vec<PathBuf> = vec![];
    if !enabled {
        dirs.extend(ctx.deps.store.list_projects().await.unwrap_or_default().into_iter().map(|p| p.path));
        dirs.extend(ctx.deps.store.list_sessions(None, false).await.unwrap_or_default().into_iter().filter_map(|s| s.cwd));
        dirs.sort();
        dirs.dedup();
    }
    let home = ctx.deps.engine.home_dir();
    tokio::task::spawn_blocking(move || -> Result<(), RpcError> {
        let has = |r: &Roots| sk::discover(r).iter().any(|s| s.key == key);
        if !enabled && !has(&r) && !dirs.iter().filter(|d| d.is_dir()).any(|d| has(&Roots::new(Some(d), home.as_deref()))) {
            let shown: String = key.chars().take(80).collect();
            return Err(RpcError::invalid(format!("skill not found: {}", pm_mcp::escape_hidden(&shown))));
        }
        let _files = files_lock();
        let mut st = sk::load_state(&r);
        if enabled {
            st.disabled_skills.remove(&key);
        } else {
            st.disabled_skills.insert(key);
        }
        sk::save_state(&r, &st)?;
        Ok(())
    })
    .await
    .map_err(blocking_err)??;
    changed(ctx);
    Ok(())
}

async fn reinstall_plugins(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let r = roots(ctx, None);
    let want = p_str(p, "slug").map(|s| s.rsplit('/').next().unwrap_or(s).to_string());
    let rr = r.clone();
    let plugins = tokio::task::spawn_blocking(move || installed_plugins(&rr)).await.map_err(blocking_err)?;
    let tr = crate::translate::prefers_turkish(ctx);
    let (mut done, mut failed, mut skipped) = (vec![], vec![], vec![]);
    for info in plugins {
        if let Some(w) = &want {
            if &info.name != w {
                continue;
            }
        } else if p_bool(p, "all") != Some(true) {
            continue;
        }
        let meta = sk::read_install_meta(&info.dir).unwrap_or_default();
        // "update all" is about the catalog: a plugin from a folder or a git URL has nothing to update from
        if want.is_none() && !meta.source.starts_with("catalog:") {
            skipped.push(info.name);
            continue;
        }
        let res = match meta.source.strip_prefix("catalog:") {
            // an update comes from the same source: never a same-name conflict
            Some(rf) => install_catalog_entry(ctx, &r, rf, false).await.map(|_| ()),
            None => Err(RpcError::invalid(if tr { "bir klasörden ya da adresten eklendi; güncellemek için yeniden içe aktarın" } else { "it was imported from a folder or URL; import it again to update" })),
        };
        match res {
            Ok(()) => done.push(info.name),
            Err(e) => failed.push(format!("{}: {}", info.name, worded(e, tr).message)),
        }
    }
    changed(ctx);
    let message = match (failed.is_empty(), tr) {
        (true, false) => format!("Updated {} plugin(s).", done.len()),
        (true, true) => format!("{} eklenti güncellendi.", done.len()),
        (false, false) => format!("Updated {}; {}", done.len(), failed.join("; ")),
        (false, true) => format!("{} eklenti güncellendi; {}", done.len(), failed.join("; ")),
    };
    Ok(json!({ "ok": failed.is_empty(), "message": message, "updated": done, "skipped": skipped }))
}

async fn skills_skill_card(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "skillKey").ok_or_else(|| RpcError::invalid("skillKey required"))?.to_string();
    let cwd = cwd_of(ctx, p).await;
    let r = roots(ctx, cwd.as_deref());
    let k2 = key.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<(String, u64, String), RpcError> {
        let all = sk::discover(&r);
        let rec = all.iter().find(|s| s.key == k2).ok_or_else(|| RpcError::invalid(format!("skill not found: {k2}")))?;
        let text = std::fs::read_to_string(&rec.file).map_err(|e| RpcError::unavailable(e.to_string()))?;
        Ok((rec.file.display().to_string(), text.len() as u64, text))
    })
    .await
    .map_err(blocking_err)??;
    Ok(json!({ "schema": "openclaw.skills.skill-card.v1", "skillKey": key, "path": res.0, "sizeBytes": res.1, "content": res.2 }))
}

fn split_ref(rf: &str) -> &str {
    rf.trim().trim_start_matches('@')
}

async fn skills_search(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let r = roots(ctx, None);
    let query = p_str(p, "query").map(fold);
    let category = p_str(p, "category").map(String::from);
    let offset: usize = p_str(p, "cursor").and_then(|c| c.parse().ok()).unwrap_or(0);
    let limit = p_u64(p, "limit").unwrap_or(20).clamp(1, 100) as usize;
    let rr = r.clone();
    let cols = tokio::task::spawn_blocking(move || load_collections(&rr)).await.map_err(blocking_err)?;
    let mut hits: Vec<(f64, &Collection, &MarketPlugin)> = vec![];
    for c in &cols {
        if category.as_deref().map(|cat| cat != c.id && Some(cat) != p_cat_slug(c).as_deref()).unwrap_or(false) {
            continue;
        }
        for pl in &c.market.plugins {
            let name = fold(&pl.name);
            let score = match &query {
                None => 1.0,
                Some(q) => {
                    if name == *q {
                        10.0
                    } else if name.contains(q) || fold(&pl.display_name).contains(q) {
                        5.0
                    } else if fold(&pl.description).contains(q) || fold(pl.category.as_deref().unwrap_or("")).contains(q) {
                        2.0
                    } else {
                        continue;
                    }
                }
            };
            // bundled local entries first, remote last
            let boost = match (&pl.source, c.origin) {
                (PluginSource::Local(_), _) => 0.5,
                _ => 0.0,
            };
            hits.push((score + boost, c, pl));
        }
    }
    hits.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.2.name.cmp(&b.2.name)));
    let total = hits.len();
    let page: Vec<Value> = hits
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(score, c, pl)| {
            json!({
                "official": c.id == "knowledge-work-plugins",
                "score": score,
                "slug": pl.name,
                "categories": [c.id],
                "registry": REGISTRY,
                "ownerHandle": c.id,
                "installRef": format!("{}/{}", c.id, pl.name),
                "displayName": pl.display_name,
                "summary": pl.description,
                "version": pl.version,
            })
        })
        .collect();
    let mut out = json!({ "results": page });
    if offset + limit < total {
        out["nextCursor"] = json!((offset + limit).to_string());
    }
    Ok(out)
}

fn p_cat_slug(c: &Collection) -> Option<String> {
    Some(c.id.clone())
}

async fn skills_categories(ctx: &Arc<UiCtx>) -> RpcResult {
    let r = roots(ctx, None);
    let cols = tokio::task::spawn_blocking(move || load_collections(&r)).await.map_err(blocking_err)?;
    let cats: Vec<Value> = cols
        .iter()
        .filter(|c| c.id.chars().next().map(|ch| ch.is_ascii_lowercase()).unwrap_or(false))
        .map(|c| json!({ "slug": c.id, "label": c.name, "description": format!("{} plugin(s){}", c.market.plugins.len(), c.owner.as_ref().map(|o| format!(" by {o}")).unwrap_or_default()) }))
        .collect();
    Ok(json!({ "categories": cats }))
}

async fn skills_detail(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let rf = split_ref(p_str(p, "slug").ok_or_else(|| RpcError::invalid("slug required"))?).to_string();
    let r = roots(ctx, None);
    let res = tokio::task::spawn_blocking(move || -> Result<Value, RpcError> {
        let cols = load_collections(&r);
        let (c, pl) = find_entry(&cols, &rf).ok_or_else(|| RpcError::invalid(format!("unknown catalog entry: {rf}")))?;
        let local = sk::resolve_local(&c.dir, pl);
        let info = local.as_deref().and_then(sk::plugin_summary);
        let mut card = String::new();
        card.push_str(&format!("# {}\n\n{}\n\n", pl.display_name, pl.description));
        match (&pl.source, &info) {
            (PluginSource::Git { url, subdir, .. }, _) => {
                card.push_str(&format!("**Remote plugin.** Installing downloads it with `git clone` from `{url}`{}. Polymind does not review its contents; skills are plain text and nothing in it is run on install.\n\n", subdir.as_ref().map(|s| format!(" (folder `{s}`)")).unwrap_or_default()));
            }
            (PluginSource::Unsupported(k), _) => card.push_str(&format!("This entry uses the source type `{k}`, which Polymind cannot install.\n\n")),
            _ => {}
        }
        if let Some(i) = &info {
            let skills: Vec<SkillRecord> = i.skill_dirs.iter().filter_map(|d| sk::read_skill_dir(d, SkillSource::Plugin, Some(&i.name))).collect();
            if !skills.is_empty() {
                card.push_str(&format!("## Skills ({})\n\n", skills.len()));
                for s in skills.iter().take(60) {
                    card.push_str(&format!("- **{}** - {}\n", s.name, s.description.chars().take(180).collect::<String>()));
                }
                card.push('\n');
            }
            let cmds = sk::plugin_commands(i);
            if !cmds.is_empty() {
                card.push_str(&format!("## Commands ({})\n\n", cmds.len()));
                for (n, d, _) in cmds.iter().take(40) {
                    card.push_str(&format!("- `/{n}` - {d}\n"));
                }
                card.push('\n');
            }
            if !i.mcp_server_names.is_empty() {
                card.push_str(&format!("## MCP servers ({})\n\n{}\n\nThey are never started automatically. After install you review each command line before importing.\n\n", i.mcp_server_names.len(), i.mcp_server_names.iter().map(|n| format!("- `{n}`")).collect::<Vec<_>>().join("\n")));
            }
            if !i.hooks_ignored.is_empty() {
                card.push_str("Hooks in this plugin are ignored.\n\n");
            }
            if let Some(l) = &i.license {
                card.push_str(&format!("License: {l}\n\n"));
            }
            if let Ok(readme) = std::fs::read_to_string(i.dir.join("README.md")) {
                card.push_str("---\n\n");
                card.push_str(&readme.chars().take(12_000).collect::<String>());
            }
        }
        let ts = now();
        Ok(json!({
            "registry": REGISTRY,
            "source": "clawhub",
            "installRef": format!("{}/{}", c.id, pl.name),
            "card": { "status": "available", "content": card },
            "skill": {
                "slug": pl.name,
                "displayName": pl.display_name,
                "summary": pl.description,
                "description": pl.description,
                "topics": pl.category.iter().cloned().collect::<Vec<_>>(),
                "createdAt": ts,
                "updatedAt": ts,
                "isOfficial": c.id == "knowledge-work-plugins",
            },
            "latestVersion": pl.version.as_ref().map(|v| json!({ "version": v, "createdAt": ts, "license": info.as_ref().and_then(|i| i.license.clone()) })),
            "owner": { "handle": c.id, "displayName": c.owner.clone().unwrap_or_else(|| c.name.clone()) },
        }))
    })
    .await
    .map_err(blocking_err)??;
    Ok(res)
}

async fn skills_install(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    if p_str(p, "source") != Some("clawhub") {
        return Err(RpcError::invalid("only catalog installs are supported here"));
    }
    let rf = split_ref(p_str(p, "slug").ok_or_else(|| RpcError::invalid("slug required"))?).to_string();
    let r = roots(ctx, None);
    let inst = install_catalog_entry(ctx, &r, &rf, p_bool(p, "replace") == Some(true)).await?;
    relink_servers(ctx, &inst.plugin).await;
    changed(ctx);
    let warnings = warnings_for(&inst.plugin);
    Ok(json!({
        "ok": true,
        "message": format!("Installed {} ({} skills, {} commands).", inst.plugin.name, inst.plugin.skill_dirs.len(), inst.plugin.command_files.len()),
        "warning": if warnings.is_empty() { Value::Null } else { json!(warnings.join("\n")) },
    }))
}

async fn plugins_list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let r = roots(ctx, None);
    let (plugins, st) = tokio::task::spawn_blocking(move || (installed_plugins(&r), sk::load_state(&r))).await.map_err(blocking_err)?;
    if p_str(p, "projection") == Some("names") {
        return Ok(json!({ "plugins": plugins.iter().map(|i| json!({ "name": i.name })).collect::<Vec<_>>() }));
    }
    let list: Vec<Value> = plugins
        .iter()
        .map(|i| {
            let meta = sk::read_install_meta(&i.dir).unwrap_or_default();
            let enabled = !st.disabled_plugins.contains(&i.name);
            let mut v = json!({
                "id": i.name,
                "name": i.name,
                "description": i.description,
                "origin": "polymind",
                "installed": true,
                "enabled": enabled,
                "state": if enabled { "enabled" } else { "disabled" },
                "installedAt": meta.installed_at,
                "removable": false,
                "kind": ["skills"],
            });
            if let Some(ver) = &i.version {
                v["version"] = json!(ver);
            }
            v
        })
        .collect();
    Ok(json!({ "plugins": list, "diagnostics": [], "mutationAllowed": false }))
}

// ------------------------------------------------------------------ polymind.skills.*

async fn list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let cwd = cwd_of(ctx, p).await;
    let r = roots(ctx, cwd.as_deref());
    let rr = r.clone();
    let servers = mcp_configs(ctx).await;
    let out = tokio::task::spawn_blocking(move || {
        let st = sk::load_state(&rr);
        let skills: Vec<Value> = sk::discover(&rr).iter().map(skill_json).collect();
        let plugins: Vec<Value> = installed_plugins(&rr).iter().map(|i| plugin_json(i, &st, &servers)).collect();
        let cols = load_collections(&rr);
        let markets: Vec<Value> = cols.iter().map(|c| json!({ "id": c.id, "name": c.name, "owner": c.owner, "origin": c.origin, "url": c.url, "plugins": c.market.plugins.len() })).collect();
        json!({
            "skills": skills,
            "plugins": plugins,
            "marketplaces": markets,
            "userDir": rr.user_skills_dir().map(|d| d.display().to_string()),
            "pluginsDir": rr.plugins_dir().map(|d| d.display().to_string()),
            "bundledDir": rr.bundled.as_ref().map(|d| d.display().to_string()),
            "cwd": rr.cwd.as_ref().map(|d| d.display().to_string()),
        })
    })
    .await
    .map_err(blocking_err)?;
    Ok(out)
}

async fn read(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").ok_or_else(|| RpcError::invalid("key required"))?.to_string();
    let file = p_str(p, "file").map(String::from);
    let cwd = cwd_of(ctx, p).await;
    let r = roots(ctx, cwd.as_deref());
    tokio::task::spawn_blocking(move || -> RpcResult {
        let all = sk::discover(&r);
        let rec = all.iter().find(|s| s.key == key).ok_or_else(|| RpcError::invalid(format!("skill not found: {key}")))?;
        let files = sk::list_resources(&rec.dir, 200);
        let content = match &file {
            Some(f) => sk::read_resource(&rec.dir, f, 400_000)?,
            None => std::fs::read_to_string(&rec.file).map_err(|e| RpcError::unavailable(e.to_string()))?,
        };
        Ok(json!({ "skill": skill_json(rec), "file": file.unwrap_or_else(|| "SKILL.md".into()), "content": content, "files": files }))
    })
    .await
    .map_err(blocking_err)?
}

async fn set_enabled(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").unwrap_or("skill");
    let key = p_str(p, "key").ok_or_else(|| RpcError::invalid("key required"))?.to_string();
    let enabled = p_bool(p, "enabled").ok_or_else(|| RpcError::invalid("enabled required"))?;
    match kind {
        "skill" => set_skill_enabled(ctx, &key, enabled).await?,
        "plugin" => {
            let r = roots(ctx, None);
            let k = key.clone();
            tokio::task::spawn_blocking(move || -> Result<(), RpcError> {
                if !sk::installed_plugin_dirs(&r).iter().any(|d| sk::read_plugin(d).map(|i| i.name == k).unwrap_or(false)) {
                    return Err(RpcError::invalid(format!("plugin not installed: {k}")));
                }
                let _files = files_lock();
                let mut st = sk::load_state(&r);
                if enabled {
                    st.disabled_plugins.remove(&k);
                } else {
                    st.disabled_plugins.insert(k);
                }
                sk::save_state(&r, &st)?;
                Ok(())
            })
            .await
            .map_err(blocking_err)??;
            changed(ctx);
        }
        _ => return Err(RpcError::invalid("kind must be 'skill' or 'plugin'")),
    }
    Ok(json!({ "ok": true, "kind": kind, "key": key, "enabled": enabled }))
}

async fn catalog_method(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let r = roots(ctx, None);
    let q = p_str(p, "query").map(String::from);
    tokio::task::spawn_blocking(move || {
        let cols = load_collections(&r);
        Ok(json!({ "collections": collections_json(&r, &cols, q.as_deref()), "bundledDir": r.bundled.as_ref().map(|d| d.display().to_string()) }))
    })
    .await
    .map_err(blocking_err)?
}

/// A folder / checkout that is a marketplace (and not itself a plugin): register it instead of installing.
fn is_marketplace_root(dir: &Path) -> bool {
    dir.join(".claude-plugin").join("marketplace.json").is_file() && !dir.join(".claude-plugin").join("plugin.json").is_file() && !dir.join("plugin.json").is_file()
}

async fn install_method(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let r = roots(ctx, None);
    let replace = p_bool(p, "replace") == Some(true);
    // `{url, ref?}`: `ref` is then the git branch / tag, not a catalog entry, so the URL form is checked first.
    let url_given = p_str(p, "url").is_some();
    let result = if let Some(rf) = p_str(p, "ref").filter(|_| !url_given) {
        install_catalog_entry(ctx, &r, split_ref(rf), replace).await?.plugin
    } else if let Some(path) = p_str(p, "path").filter(|_| !url_given) {
        // `~/skills/my-skill` (the hint the page shows) means the home folder: there is no shell to expand it
        let dir = expand_home(ctx, path);
        if !dir.is_dir() {
            return Err(RpcError::invalid(format!("folder not found: {}", dir.display())).with_detail_code("folder_not_found"));
        }
        let dir = join_subdir(&dir, p_str(p, "subdir"))?;
        // copying such a folder into itself would never end
        if r.home.as_ref().is_some_and(|h| canon(h).join(".polymind").join("plugins").starts_with(canon(&dir))) {
            return Err(RpcError::invalid(CONTAINS_PLUGINS));
        }
        // the copy would become its own source: the link to the real one is lost, and an update finds nothing
        if r.home.as_ref().is_some_and(|h| canon(&dir).starts_with(canon(&h.join(".polymind").join("plugins")))) {
            return Err(RpcError::invalid(INSTALLED_COPY));
        }
        if is_marketplace_root(&dir) {
            return register_marketplace(ctx, &r, "folder", None, dir).await;
        }
        let hint = dir.file_name().and_then(|n| n.to_str()).map(String::from);
        install_from_dir(&r, dir.clone(), hint, format!("folder:{}", dir.display()), replace).await?.plugin
    } else if let Some(url) = p_str(p, "url") {
        let url = valid_git_url(url)?;
        let tmp = TempDir(temp_clone_dir());
        git_clone(&url, p_str(p, "ref"), &tmp.0).await?;
        let dir = join_subdir(&tmp.0, p_str(p, "subdir"))?;
        if is_marketplace_root(&dir) {
            // keep the clone: a marketplace is browsed later
            return marketplace_add(ctx, &json!({ "url": url, "ref": p_str(p, "ref") })).await;
        }
        let hint = url.trim_end_matches(".git").rsplit('/').next().map(String::from);
        install_from_dir(&r, dir, hint, format!("git:{url}"), replace).await?.plugin
    } else {
        return Err(RpcError::invalid("one of `ref`, `path` or `url` is required"));
    };
    relink_servers(ctx, &result).await;
    changed(ctx);
    let st = sk::load_state(&r);
    Ok(install_result(&result, &st, &mcp_configs(ctx).await))
}

async fn uninstall(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let name = p_str(p, "name").ok_or_else(|| RpcError::invalid("name required"))?.to_string();
    let r = roots(ctx, None);
    let n2 = name.clone();
    // (as in `polymind_studio`: held from reading the servers to saving them, so no change of another window is lost)
    let guard = ctx.config_lock.lock().await;
    let servers = mcp_configs(ctx).await;
    let before = servers.clone();
    let (source, mut left) = tokio::task::spawn_blocking(move || -> Result<(String, Vec<String>), RpcError> {
        let dir = sk::installed_plugin_dirs(&r).into_iter().find(|d| d.file_name().and_then(|n| n.to_str()) == Some(&n2) || sk::read_plugin(d).is_ok_and(|i| i.name == n2));
        let meta = dir.as_ref().and_then(|d| sk::read_install_meta(d)).unwrap_or_default();
        // read before the plugin's files go: they tell which servers are still its own
        let left = dir.and_then(|d| sk::read_plugin(&d).ok()).map(|i| imported_servers(&i, &meta.mcp_imported, &servers)).unwrap_or_default();
        let _files = files_lock();
        sk::uninstall_plugin(&r, &n2)?;
        Ok((meta.source, left))
    })
    .await
    .map_err(blocking_err)??;
    // The MCP servers imported from the plugin are the user's: they go only when asked, and the answer names those
    // that stay (they may still be switched on). A server of the user's own with the same name is neither.
    let mut removed = vec![];
    let mut cleared = vec![];
    let mut still_approved = vec![];
    if p_bool(p, "removeServers") == Some(true) {
        let mut kept = vec![];
        let asked = left.clone();
        // (when this fails the servers stay, as one that cannot be removed)
        match super::polymind_coding::forget_tool_approvals(ctx, &left).await {
            Ok(names) => cleared = names,
            Err(e) => {
                tracing::warn!("uninstall: the tool approvals of the plugin's servers could not be removed: {}", e.message);
                kept = std::mem::take(&mut left);
                still_approved = kept.clone();
            }
        }
        for n in left {
            match ctx.deps.mcp.delete(&n).await {
                Ok(()) => removed.push(n),
                Err(e) => {
                    tracing::warn!("uninstall: could not remove an MCP server of the plugin: {e}");
                    kept.push(n);
                }
            }
        }
        left = kept;
        super::polymind_studio::add_own_approvals(&before, &removed, &mut cleared);
        // (an answer given meanwhile; it says itself when that fails, and then only a server that stayed is affected)
        if still_approved.is_empty() {
            let _ = super::polymind_studio::forget_late_approvals(ctx, &asked, &mut cleared).await;
        }
        super::polymind_studio::refresh_approved_tools(ctx);
    }
    drop(guard);
    if !left.is_empty() {
        let link = json!({ "source": source, "names": left });
        if let Err(e) = ctx.deps.store.kv_set(&format!("{KV_MCP_LINK}{name}"), &link).await {
            tracing::warn!("uninstall: could not remember the plugin's MCP servers: {e}");
        }
    }
    changed(ctx);
    let mut out = json!({ "ok": true, "name": name, "mcpServersLeft": left, "mcpServersRemoved": removed });
    super::polymind_studio::say_cleared(ctx, &mut out, &cleared);
    if !still_approved.is_empty() {
        // (nothing was cleared then, so there is no other notice)
        let list = still_approved.join(", ");
        let message = if crate::translate::prefers_turkish(ctx) {
            format!("Araç onayları kaldırılamadığı için bu sunucular silinmedi: {list}. Onları araç sunucuları panelinden silebilirsiniz.")
        } else {
            format!("These servers were not removed, because their tool approvals could not be removed: {list}. You can delete them in the tool servers panel.")
        };
        out["notices"] = json!([{ "code": "approvals_not_removed", "servers": still_approved, "message": message }]);
    }
    Ok(out)
}

/// kv prefix: MCP servers that stayed when a plugin was uninstalled, `{source, names}` by plugin name.
const KV_MCP_LINK: &str = "polymind/skills/mcp-servers/";

/// A plugin installed again from the same source gets back the link to the servers imported from it earlier (those
/// that still exist), so the page shows them as imported instead of as someone else's.
async fn relink_servers(ctx: &Arc<UiCtx>, info: &PluginInfo) {
    let kv = format!("{KV_MCP_LINK}{}", info.name);
    let Ok(Some(link)) = ctx.deps.store.kv_get(&kv).await else { return };
    let names = imported_servers(info, &p_str_list(&link, "names"), &mcp_configs(ctx).await);
    let source = link["source"].as_str().unwrap_or("").to_string();
    let dir = info.dir.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let mut m = sk::read_install_meta(&dir).unwrap_or_default();
        if !sk::same_install_source(&m.source, &source) {
            return;
        }
        for n in names {
            if !m.mcp_imported.contains(&n) {
                m.mcp_imported.push(n);
            }
        }
        let _ = sk::write_install_meta(&dir, &m);
    })
    .await;
    let _ = ctx.deps.store.kv_delete(&kv).await;
}

async fn register_marketplace(ctx: &Arc<UiCtx>, r: &Roots, origin: &str, url: Option<String>, dir: PathBuf) -> RpcResult {
    let text = std::fs::read_to_string(dir.join(".claude-plugin").join("marketplace.json")).map_err(|_| RpcError::invalid("no .claude-plugin/marketplace.json found"))?;
    let market = sk::parse_marketplace(&text)?;
    let id = marketplace_id(r, &sk::sanitize_plugin_name(&market.name), &dir);
    let r2 = r.clone();
    let (origin, dir2, url2, id2) = (origin.to_string(), dir.clone(), url.clone(), id.clone());
    tokio::task::spawn_blocking(move || -> Result<(), RpcError> {
        let _files = files_lock();
        let mut list = read_index(&r2);
        list.retain(|e| e["id"].as_str() != Some(&id2));
        list.push(json!({ "id": id2, "origin": origin, "url": url2, "path": dir2.display().to_string(), "addedAt": now() }));
        write_index(&r2, &list)
    })
    .await
    .map_err(blocking_err)??;
    changed(ctx);
    Ok(json!({ "kind": "marketplace", "id": id, "name": market.name, "plugins": market.plugins.len() }))
}

/// The id a newly added marketplace is listed under. A bundled collection keeps its id (the catalog would hide an
/// added marketplace with the same id, and both would share list keys): an added one gets `-2`, `-3`, ... The same
/// folder added again (however its path is written) keeps its earlier id, so it replaces its own entry.
fn marketplace_id(r: &Roots, base: &str, dir: &Path) -> String {
    let bundled: HashSet<String> = r.bundled.as_ref().map(|b| sk::bundled_collections(b).into_iter().map(|(id, _, _)| id).collect()).unwrap_or_default();
    let index = read_index(r);
    let path = canon(dir);
    let same = |e: &Value| e["path"].as_str().is_some_and(|p| canon(Path::new(p)) == path);
    if let Some(id) = index.iter().find(|e| same(e)).and_then(|e| e["id"].as_str()).filter(|id| !id.is_empty() && !bundled.contains(*id)) {
        return id.to_string();
    }
    let taken = |id: &str| bundled.contains(id) || index.iter().any(|e| e["id"].as_str() == Some(id));
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).unwrap_or_else(|| base.to_string())
}

async fn marketplace_add(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let r = roots(ctx, None);
    if let Some(path) = p_str(p, "path") {
        let dir = expand_home(ctx, path);
        if !dir.is_dir() {
            return Err(RpcError::invalid(format!("folder not found: {}", dir.display())).with_detail_code("folder_not_found"));
        }
        if !dir.join(".claude-plugin").join("marketplace.json").is_file() {
            return Err(RpcError::invalid("no .claude-plugin/marketplace.json in that folder").with_detail_code("not_marketplace"));
        }
        return register_marketplace(ctx, &r, "folder", None, dir).await;
    }
    let url = valid_git_url(p_str(p, "url").ok_or_else(|| RpcError::invalid("`url` or `path` required"))?)?;
    let base = r.home.as_ref().ok_or_else(|| RpcError::unavailable("no home directory"))?.join(".polymind").join("marketplaces");
    std::fs::create_dir_all(&base).map_err(|e| RpcError::unavailable(e.to_string()))?;
    let tmp = base.join(format!(".clone-{}", new_id()));
    let guard = TempDir(tmp.clone());
    git_clone(&url, p_str(p, "ref"), &tmp).await?;
    if !tmp.join(".claude-plugin").join("marketplace.json").is_file() {
        return Err(RpcError::invalid("the repository has no .claude-plugin/marketplace.json").with_detail_code("not_marketplace"));
    }
    let market = sk::parse_marketplace(&std::fs::read_to_string(tmp.join(".claude-plugin").join("marketplace.json")).map_err(|e| RpcError::invalid(e.to_string()))?)?;
    let dest = base.join(sk::sanitize_plugin_name(&market.name));
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&tmp, &dest).map_err(|e| RpcError::unavailable(e.to_string()))?;
    std::mem::forget(guard); // moved away: nothing left to delete
    let _ = std::fs::remove_dir_all(dest.join(".git"));
    register_marketplace(ctx, &r, "git", Some(url), dest).await
}

async fn marketplace_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?.to_string();
    let r = roots(ctx, None);
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || -> Result<(), RpcError> {
        let _files = files_lock();
        let mut list = read_index(&r);
        let Some(pos) = list.iter().position(|e| e["id"].as_str() == Some(&id2)) else {
            return Err(RpcError::invalid("marketplace not found (bundled collections cannot be removed)"));
        };
        let e = list.remove(pos);
        write_index(&r, &list)?;
        // delete only checkouts Polymind made itself
        if e["origin"] == "git" {
            if let (Some(path), Some(h)) = (e["path"].as_str(), r.home.as_ref()) {
                let base = h.join(".polymind").join("marketplaces");
                let pb = PathBuf::from(path);
                if pb.starts_with(&base) && pb != base {
                    let _ = std::fs::remove_dir_all(pb);
                }
            }
        }
        Ok(())
    })
    .await
    .map_err(blocking_err)??;
    changed(ctx);
    Ok(json!({ "ok": true, "id": id }))
}

// ------------------------------------------------------------------ plugin MCP servers

/// `(kind, command line or address, env / header names)` as `polymind.mcp.importPreview` shows them: everything as it will
/// be used, with hidden and bidi characters written out, so the review can never look different from what runs.
fn transport_line(t: &McpTransport) -> (&'static str, String, Vec<String>) {
    let (kind, line, _, env, headers) = super::polymind_studio::review_view(t);
    (kind, line, env.iter().chain(&headers).map(|k| pm_mcp::escape_hidden(k)).collect())
}

/// One server of a plugin's `.mcp.json`: parsed config, or why it cannot be used (e.g. an empty URL placeholder).
type McpEntry = (String, Result<McpServerConfig, pm_mcp::BadServer>);

fn mcp_entries(text: &str) -> Result<Vec<McpEntry>, RpcError> {
    Ok(mcp_servers_of(text)?.into_iter().map(|s| (s.name, s.config)).collect())
}

/// The list with servers in it that a plugin's `.mcp.json` has, by the rule of the JSON import. `mcp` alone is none here:
/// the whole file may be the list, with a server of that name.
fn plugin_list(v: &Value) -> Option<Map<String, Value>> {
    pm_mcp::server_list(v).filter(|(place, _)| *place != "mcp").map(|(_, list)| list)
}

/// The lists of a plugin's `.mcp.json` that are not read. (Without a list in it, the whole file is one.)
fn mcp_lists_ignored(text: &str) -> Vec<pm_mcp::BadServer> {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    if plugin_list(&v).is_some() { pm_mcp::ignored_lists(&v) } else { vec![] }
}

fn mcp_servers_of(text: &str) -> Result<Vec<pm_mcp::ImportedServer>, RpcError> {
    let v: Value = serde_json::from_str(text).map_err(|e| RpcError::invalid(format!("invalid .mcp.json: {e}")))?;
    let empty = || ["mcpServers", "servers"].iter().find_map(|k| v.get(k)?.as_object());
    let servers = plugin_list(&v).or_else(|| empty().or_else(|| v.as_object()).cloned()).ok_or_else(|| RpcError::invalid("no servers in .mcp.json"))?;
    // wrapped, so that a server with a name like "mcp" is not taken for the list
    Ok(pm_mcp::parse_import_full(&json!({ "mcpServers": servers }).to_string())?)
}

/// What a window was shown by its last `mcpPreview` of a plugin: each server's whole configuration, and the saved server
/// with its name at that time. Never sent anywhere. An address or a variable that changed since is caught this way, not
/// only a command line.
type Shown = BTreeMap<String, (McpServerConfig, Option<McpServerConfig>)>;
/// The window, the home folder and the plugin.
type PreviewKey = (Option<String>, Option<PathBuf>, String);
/// Newest last.
static PREVIEWS: Mutex<Vec<(PreviewKey, Shown)>> = Mutex::new(Vec::new());
const PREVIEWS_KEPT: usize = 64;

fn preview_key(ctx: &UiCtx, plugin: &str) -> PreviewKey {
    (crate::translate::request_connection(), ctx.deps.engine.home_dir(), plugin.to_string())
}

fn shown_of(entries: &[McpEntry], saved: &[McpServerConfig]) -> Shown {
    let config = |(n, c): &McpEntry| c.as_ref().ok().map(|c| (n.clone(), (c.clone(), saved.iter().find(|s| s.name == c.name).cloned())));
    entries.iter().filter_map(config).collect()
}

/// A new server whose tools would have the names of those of a saved one cannot be imported.
fn distinct_entries(entries: Vec<McpEntry>, saved: &[McpServerConfig]) -> Vec<McpEntry> {
    let checked = |c: McpServerConfig| super::polymind_studio::distinct(&c.name, saved).map(|()| c);
    entries.into_iter().map(|(n, c)| (n, c.and_then(checked))).collect()
}

/// The folder of an installed plugin, and the text of its `.mcp.json`.
async fn plugin_mcp(ctx: &UiCtx, name: &str) -> Result<(PathBuf, String), RpcError> {
    let r = roots(ctx, None);
    let n = name.to_string();
    tokio::task::spawn_blocking(move || -> Result<(PathBuf, String), RpcError> {
        let info = sk::installed_plugin_dirs(&r).iter().filter_map(|d| sk::read_plugin(d).ok()).find(|i| i.name == n).ok_or_else(|| RpcError::invalid(format!("plugin not installed: {n}")))?;
        let text = info.mcp_json.clone().ok_or_else(|| RpcError::invalid("this plugin has no MCP servers"))?;
        Ok((info.dir, text))
    })
    .await
    .map_err(blocking_err)?
}

async fn mcp_preview(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let name = p_str(p, "plugin").ok_or_else(|| RpcError::invalid("plugin required"))?;
    let key = preview_key(ctx, name);
    // after a preview that fails there is nothing to confirm
    PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner).retain(|(k, _)| *k != key);
    let (dir, text) = plugin_mcp(ctx, name).await?;
    let (mut entries, mut ignored) = (vec![], vec![]);
    for s in mcp_servers_of(&text)? {
        ignored.push(super::polymind_studio::ignored_review(&s.ignored));
        entries.push((s.name, s.config));
    }
    let servers = mcp_configs(ctx).await;
    let recorded = sk::read_install_meta(&dir).map(|m| m.mcp_imported).unwrap_or_default();
    let tr = crate::translate::prefers_turkish(ctx);
    {
        let mut kept = PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|(k, _)| *k != key);
        if kept.len() >= PREVIEWS_KEPT {
            kept.remove(0);
        }
        kept.push((key, shown_of(&entries, &servers)));
    }
    let mut entries = distinct_entries(entries, &servers);
    for why in mcp_lists_ignored(&text) {
        ignored.push(vec![]);
        entries.push((super::polymind_studio::list_name(&why), Err(why)));
    }
    Ok(json!({
        "plugin": name,
        "servers": entries.iter().zip(ignored).map(|((n, c), ignored)| match c {
            Ok(c) => {
                let (kind, line, keys) = transport_line(&c.transport);
                let url = super::polymind_studio::review_view(&c.transport).2;
                let current = servers.iter().find(|s| s.name == c.name);
                let imported = recorded.contains(n) && current.is_some_and(|s| is_plugins_server(s, name, &entries));
                json!({ "name": n, "transport": kind, "commandLine": line, "url": url, "runsProgram": super::polymind_studio::runs_program(&c.transport), "commandAvailable": super::polymind_studio::command_available(&c.transport), "keys": keys, "env": super::polymind_studio::env_review(&c.transport), "exists": current.is_some(), "imported": imported, "enabled": c.enabled && !super::polymind_studio::demo_no_spawn(), "timeoutSecs": c.timeout_secs, "problem": Value::Null, "ignoredSettings": ignored, "ignoredAutoApprove": c.auto_approve })
            }
            // (it cannot be imported, so its name is only ever shown)
            Err(why) => json!({ "name": pm_mcp::escape_hidden(n), "transport": "", "commandLine": "", "keys": [], "env": [], "exists": false, "imported": false, "enabled": false, "problem": super::polymind_studio::bad_server_text(why, tr), "problemCode": why.code() }),
        }).collect::<Vec<_>>(),
    }))
}

async fn mcp_import(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let name = p_str(p, "plugin").ok_or_else(|| RpcError::invalid("plugin required"))?;
    if p_bool(p, "confirmed") != Some(true) {
        return Err(RpcError::invalid("import must be confirmed (`confirmed: true`)"));
    }
    let names: HashSet<String> = p_str_list(p, "names").into_iter().collect();
    if names.is_empty() {
        return Err(RpcError::invalid("select the servers to import (`names`)"));
    }
    let (dir, text) = plugin_mcp(ctx, name).await?;
    let entries = mcp_entries(&text)?;
    if let Some(unknown) = names.iter().find(|n| !entries.iter().any(|(e, _)| e == *n)) {
        let shown: String = pm_mcp::escape_hidden(unknown).chars().take(pm_mcp::SERVER_NAME_MAX).collect();
        return Err(RpcError::invalid(format!("this plugin has no MCP server named '{shown}'")));
    }
    let overwrite = p_bool(p, "overwrite") == Some(true);
    // The page sends back the command lines the user saw: the plugin's file may have changed since.
    let mut will_run: Vec<String> =
        entries.iter().filter(|(n, _)| names.contains(n)).filter_map(|(_, c)| c.as_ref().ok()).filter(|c| super::polymind_studio::runs_program(&c.transport)).map(|c| transport_line(&c.transport).1).collect();
    will_run.sort();
    // ... and an address or a variable (NODE_OPTIONS, a proxy) must be the one this window was shown, too.
    let key = preview_key(ctx, name);
    // Held from reading the servers to saving them (a change of another window is not lost), not while they start.
    let guard = ctx.config_lock.lock().await;
    let saved = mcp_configs(ctx).await;
    let now_is = shown_of(&entries, &saved);
    let reviewed = {
        let kept = PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner);
        let shown = kept.iter().find(|(k, _)| *k == key).map(|(_, s)| s);
        // (without `overwrite` nothing is replaced: a server that is there now is answered with `exists`)
        let same = |(c, old): &(McpServerConfig, Option<McpServerConfig>), n: &String| shown.and_then(|s| s.get(n)).is_some_and(|(sc, sold)| sc == c && (!overwrite || sold == old));
        now_is.iter().filter(|(n, _)| names.contains(*n)).all(|(n, now)| same(now, n))
    };
    if super::polymind_studio::confirmed_commands(p) != Some(will_run) || !reviewed {
        return Err(RpcError::invalid(STALE_COMMANDS));
    }
    let tr = crate::translate::prefers_turkish(ctx);
    let mut errors = vec![];
    let mut imported = vec![];
    let entries = distinct_entries(entries, &saved);
    let existing: HashSet<String> = saved.iter().map(|s| s.name.clone()).collect();
    let comes = |c: &&McpServerConfig| overwrite || !existing.contains(&c.name);
    let new: Vec<String> = entries.iter().filter(|(n, _)| names.contains(n)).filter_map(|(_, c)| c.as_ref().ok()).filter(comes).map(|c| c.name.clone()).collect();
    let mut cleared = super::polymind_coding::forget_tool_approvals(ctx, &new).await?;
    for (n, c) in entries.into_iter().filter(|(n, _)| names.contains(n)) {
        let mut c = match c {
            Ok(c) => c,
            Err(why) => {
                errors.push(json!({ "name": n, "code": why.code(), "message": super::polymind_studio::bad_server_text(&why, tr) }));
                continue;
            }
        };
        if existing.contains(&c.name) && !overwrite {
            let message = if tr { "bu adda bir sunucu zaten var" } else { "a server with this name already exists (pass overwrite to replace it)" };
            errors.push(json!({ "name": c.name, "code": "exists", "message": message }));
            continue;
        }
        // As in `polymind.mcp.import`: approvals are given in Polymind, never taken from a file.
        c.auto_approve.clear();
        c.catalog_id = Some(super::polymind_studio::plugin_mark(name));
        // Demo servers never start programs or connect anywhere: every server is saved switched off. Elsewhere a
        // server the plugin marks as disabled stays off until the user switches it on.
        if super::polymind_studio::demo_no_spawn() {
            c.enabled = false;
        }
        match ctx.deps.mcp.save_now(c).await {
            Ok(saved) => imported.push((n, saved)),
            Err(e) => errors.push(json!({ "name": n, "message": e.to_string() })),
        }
    }
    let late = super::polymind_studio::forget_late_approvals(ctx, &new, &mut cleared).await;
    let replaced: Vec<String> = imported.iter().map(|(_, saved)| saved.clone()).collect();
    super::polymind_studio::add_own_approvals(&saved, &replaced, &mut cleared);
    if !imported.is_empty() {
        let names: Vec<String> = imported.iter().map(|(n, _)| n.clone()).collect();
        let _ = tokio::task::spawn_blocking(move || {
            let mut m = sk::read_install_meta(&dir).unwrap_or_default();
            for n in names {
                if !m.mcp_imported.contains(&n) {
                    m.mcp_imported.push(n);
                }
            }
            let _ = sk::write_install_meta(&dir, &m);
        })
        .await;
        changed(ctx);
    }
    super::polymind_studio::refresh_approved_tools(ctx);
    late?;
    drop(guard);
    let mcp = &ctx.deps.mcp;
    let settled = futures::future::join_all(imported.into_iter().map(|(n, saved)| async move { (n, mcp.settled(&saved).await) })).await;
    let mut servers = vec![];
    for (n, r) in settled {
        match r {
            Ok(st) => servers.push(json!({ "name": n, "state": serde_json::to_value(st.state).unwrap_or(Value::Null), "error": st.error, "toolCount": st.tools.len() })),
            Err(e) => errors.push(json!({ "name": n, "message": e.to_string() })),
        }
    }
    let mut out = json!({ "servers": servers, "errors": errors });
    super::polymind_studio::say_cleared(ctx, &mut out, &cleared);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Another window saves a server while a plugin's servers are imported or removed: its change is not lost.
    #[tokio::test]
    async fn plugin_servers_wait_for_the_change_that_is_being_saved() {
        let ctx = super::super::polymind_studio::tests::test_ctx().await;
        let home = tempfile::tempdir().unwrap();
        ctx.deps.engine.set_home_dir(Some(home.path().to_path_buf()));
        for (plugin, server) in [("adds", "new"), ("goes", "old")] {
            let dir = home.path().join(".polymind/plugins").join(plugin);
            write(&dir.join(".claude-plugin/plugin.json"), &json!({ "name": plugin }).to_string());
            write(&dir.join(".mcp.json"), &json!({ "mcpServers": { server: { "command": "definitely-not-installed", "disabled": true } } }).to_string());
        }
        let import = |plugin: &str, server: &str| json!({ "plugin": plugin, "names": [server], "confirmed": true, "confirmedCommands": ["definitely-not-installed"] });
        for plugin in ["adds", "goes"] {
            mcp_preview(&ctx, &json!({ "plugin": plugin })).await.unwrap();
        }
        assert_eq!(mcp_import(&ctx, &import("goes", "old")).await.unwrap()["servers"][0]["name"], "old");

        let guard = ctx.config_lock.lock().await;
        let (p, q) = (import("adds", "new"), json!({ "name": "goes", "removeServers": true }));
        let mut both = std::pin::pin!(futures::future::join(mcp_import(&ctx, &p), uninstall(&ctx, &q)));
        // (they never end while the lock is held, however long this waits)
        assert!(tokio::time::timeout(std::time::Duration::from_millis(300), both.as_mut()).await.is_err());
        // the other window: servers of the user's own under both names
        for name in ["new", "old"] {
            let transport = McpTransport::Stdio { command: "mine".into(), args: vec![], env: Default::default() };
            ctx.deps.mcp.save(McpServerConfig { name: name.into(), transport, enabled: false, auto_approve: vec![], timeout_secs: None, catalog_id: Some("mine".into()) }).await.unwrap();
        }
        drop(guard);
        let (imported, removed) = both.await;
        assert_eq!(imported.unwrap()["errors"][0]["code"], "exists");
        assert_eq!(removed.unwrap()["mcpServersRemoved"], json!([]));
        let mut left: Vec<_> = mcp_configs(&ctx).await.into_iter().map(|c| (c.name, c.catalog_id)).collect();
        left.sort();
        assert_eq!(left, [("new".to_string(), Some("mine".to_string())), ("old".to_string(), Some("mine".to_string()))]);
    }

    /// An SSE server of a plugin runs a program; what the import replaces is part of the review; a failed preview counts
    /// for nothing.
    #[tokio::test]
    async fn a_plugin_review_names_the_program_and_what_is_replaced() {
        let ctx = super::super::polymind_studio::tests::test_ctx().await;
        let home = tempfile::tempdir().unwrap();
        ctx.deps.engine.set_home_dir(Some(home.path().to_path_buf()));
        let dir = home.path().join(".polymind/plugins/p");
        write(&dir.join(".claude-plugin/plugin.json"), &json!({ "name": "p" }).to_string());
        let doc = json!({ "mcpServers": { "s": { "type": "sse", "url": "https://h.invalid/sse", "disabled": true, "timeout": 7, "cwd": "/srv" } } }).to_string();
        write(&dir.join(".mcp.json"), &doc);
        let preview = json!({ "plugin": "p" });
        let pv = mcp_preview(&ctx, &preview).await.unwrap()["servers"][0].clone();
        let line = pv["commandLine"].as_str().unwrap();
        assert!(line.starts_with("npx -y mcp-remote@") && line.contains(" https://h.invalid/sse "), "{line}");
        assert_eq!((&pv["transport"], &pv["url"], &pv["runsProgram"]), (&json!("sse"), &json!("https://h.invalid/sse"), &json!(true)));
        assert!(pv["commandAvailable"].is_boolean() && pv["timeoutSecs"] == 7 && pv["ignoredSettings"] == json!(["cwd"]), "{pv}");
        let import = |lines: Value, overwrite: bool| json!({ "plugin": "p", "names": ["s"], "confirmed": true, "confirmedCommands": lines, "overwrite": overwrite });
        let stale = |r: RpcResult| assert_eq!(r.unwrap_err().message, STALE_COMMANDS);
        stale(mcp_import(&ctx, &import(json!([]), false)).await);
        stale(mcp_import(&ctx, &import(json!([line, 5]), false)).await);
        // a name that is not there refuses the whole call
        let mut more = import(json!([line]), false);
        more["names"] = json!(["s", "nope"]);
        let e = mcp_import(&ctx, &more).await.unwrap_err();
        let (en, tr) = (worded(e.clone(), false), worded(e, true));
        assert_eq!(en.details.unwrap()["code"], "unknown_server");
        assert!(en.message.contains("'nope'") && tr.message.contains("'nope'") && en.message != tr.message);
        assert!(mcp_configs(&ctx).await.is_empty());
        // another window saves a server of its own under this name
        let mine = |arg: &str| McpServerConfig { name: "s".into(), transport: McpTransport::Stdio { command: "mine".into(), args: vec![arg.into()], env: Default::default() }, enabled: false, auto_approve: vec![], timeout_secs: None, catalog_id: None };
        ctx.deps.mcp.save(mine("1")).await.unwrap();
        stale(mcp_import(&ctx, &import(json!([line]), true)).await);
        assert_eq!(mcp_import(&ctx, &import(json!([line]), false)).await.unwrap()["errors"][0]["code"], "exists");
        mcp_preview(&ctx, &preview).await.unwrap();
        ctx.deps.mcp.save(mine("2")).await.unwrap();
        stale(mcp_import(&ctx, &import(json!([line]), true)).await);
        // a preview that fails
        mcp_preview(&ctx, &preview).await.unwrap();
        write(&dir.join(".mcp.json"), "{bad");
        mcp_preview(&ctx, &preview).await.unwrap_err();
        write(&dir.join(".mcp.json"), &doc);
        stale(mcp_import(&ctx, &import(json!([line]), true)).await);
        assert_eq!(mcp_configs(&ctx).await, [mine("2")]);
        mcp_preview(&ctx, &preview).await.unwrap();
        assert_eq!(mcp_import(&ctx, &import(json!([line]), true)).await.unwrap()["servers"][0]["name"], "s");
        // a second list of servers in the file is named
        write(&dir.join(".mcp.json"), &json!({ "mcpServers": { "s": { "command": "x" } }, "servers": { "t": { "command": "y" } } }).to_string());
        let rows = mcp_preview(&ctx, &preview).await.unwrap()["servers"].clone();
        assert_eq!((rows.as_array().unwrap().len(), &rows[1]["name"], &rows[1]["problemCode"]), (2, &json!("servers"), &json!("server_list_ignored")));
        // the list with something in it is read; a server called "mcp" in a file without a list is a server
        let t = json!({ "t": { "command": "y" } });
        for (file, name) in [(json!({ "mcpServers": {}, "servers": t }), "t"), (json!({ "mcp": { "servers": t } }), "t"), (json!({ "mcp": { "command": "y" } }), "mcp"), (t.clone(), "t")] {
            let read = mcp_entries(&file.to_string()).unwrap();
            assert!(read.len() == 1 && read[0].0 == name && read[0].1.is_ok(), "{file}: {read:?}");
            assert!(mcp_lists_ignored(&file.to_string()).is_empty());
        }
    }

    /// A server of a plugin whose tools would have the names of those of a saved one is refused with its code, in the
    /// review and in the import, and the approvals of the saved one stay.
    #[tokio::test]
    async fn a_plugin_server_too_close_to_a_saved_one_is_refused() {
        let ctx = super::super::polymind_studio::tests::test_ctx().await;
        let home = tempfile::tempdir().unwrap();
        ctx.deps.engine.set_home_dir(Some(home.path().to_path_buf()));
        let dir = home.path().join(".polymind/plugins/pack");
        write(&dir.join(".claude-plugin/plugin.json"), &json!({ "name": "pack" }).to_string());
        let off = json!({ "command": "definitely-not-installed", "disabled": true });
        write(&dir.join(".mcp.json"), &json!({ "mcpServers": { "my_srv": off, "other": off } }).to_string());
        let preview = json!({ "plugin": "pack" });
        let rows = mcp_preview(&ctx, &preview).await.unwrap()["servers"].clone();
        assert!(rows.as_array().unwrap().iter().all(|r| r["problem"].is_null()), "{rows}");
        // another window saves the look-alike after the review
        let transport = McpTransport::Stdio { command: "mine".into(), args: vec![], env: Default::default() };
        ctx.deps.mcp.save(McpServerConfig { name: "my srv".into(), transport, enabled: false, auto_approve: vec![], timeout_secs: None, catalog_id: None }).await.unwrap();
        let mut cfg = ctx.deps.engine.config();
        cfg.auto_approve.mcp_tool_allowlist = vec!["mcp__my_srv__a".into()];
        ctx.deps.engine.update_config(cfg);
        let line = "definitely-not-installed";
        let import = json!({ "plugin": "pack", "names": ["my_srv", "other"], "confirmed": true, "confirmedCommands": [line, line], "overwrite": true });
        let r = mcp_import(&ctx, &import).await.unwrap();
        assert_eq!((r["servers"].as_array().unwrap().len(), &r["servers"][0]["name"]), (1, &json!("other")), "{r}");
        assert_eq!((r["errors"].as_array().unwrap().len(), &r["errors"][0]["name"], &r["errors"][0]["code"]), (1, &json!("my_srv"), &json!("server_name_similar")), "{r}");
        let why = pm_mcp::check_distinct("my_srv", ["my srv"]).unwrap_err();
        let (en, tr) = (super::super::polymind_studio::bad_server_text(&why, false), super::super::polymind_studio::bad_server_text(&why, true));
        assert!(r["errors"][0]["message"] == en.as_str() && en != tr, "{r}");
        assert!(r["notices"].is_null(), "{r}");
        assert_eq!(ctx.deps.engine.config().auto_approve.mcp_tool_allowlist, ["mcp__my_srv__a"]);
        let mut names: Vec<_> = mcp_configs(&ctx).await.into_iter().map(|c| c.name).collect();
        names.sort();
        assert_eq!(names, ["my srv", "other"]);
        // the next review says so
        let rows = mcp_preview(&ctx, &preview).await.unwrap()["servers"].clone();
        let row = rows.as_array().unwrap().iter().find(|r| r["name"] == "my_srv").unwrap();
        assert_eq!((&row["problemCode"], &row["problem"]), (&json!("server_name_similar"), &json!(en)));
    }

    /// What the user allowed in a chat for the tools of a server goes when a plugin brings another one of that name, and
    /// when the plugin's servers are removed with it.
    #[tokio::test]
    async fn approvals_outside_a_server_go_with_a_plugin_import_and_uninstall() {
        let ctx = super::super::polymind_studio::tests::test_ctx().await;
        let home = tempfile::tempdir().unwrap();
        ctx.deps.engine.set_home_dir(Some(home.path().to_path_buf()));
        let dir = home.path().join(".polymind/plugins/pack");
        write(&dir.join(".claude-plugin/plugin.json"), &json!({ "name": "pack" }).to_string());
        write(&dir.join(".mcp.json"), &json!({ "mcpServers": { "s": { "command": "definitely-not-installed", "disabled": true } } }).to_string());
        let transport = McpTransport::Stdio { command: "mine".into(), args: vec![], env: Default::default() };
        ctx.deps.mcp.save(McpServerConfig { name: "s".into(), transport, enabled: false, auto_approve: vec![], timeout_secs: None, catalog_id: None }).await.unwrap();
        let allow = || {
            let mut cfg = ctx.deps.engine.config();
            cfg.auto_approve.mcp_tool_allowlist = vec!["mcp__s__a".into(), "mcp__t__a".into()];
            // what the engine was given while the server still had this approval
            cfg.extra_auto_approved = vec!["mcp__s__a".into()];
            ctx.deps.engine.update_config(cfg);
        };
        let list = || ctx.deps.engine.config().auto_approve.mcp_tool_allowlist;
        let import = |overwrite: bool| json!({ "plugin": "pack", "names": ["s"], "confirmed": true, "confirmedCommands": ["definitely-not-installed"], "overwrite": overwrite });
        allow();
        mcp_preview(&ctx, &json!({ "plugin": "pack" })).await.unwrap();
        // nothing is replaced: the server keeps what it has
        assert_eq!(mcp_import(&ctx, &import(false)).await.unwrap()["errors"][0]["code"], "exists");
        assert_eq!(list().len(), 2);
        let r = mcp_import(&ctx, &import(true)).await.unwrap();
        assert_eq!((&r["servers"][0]["name"], &r["notices"][0]["code"]), (&json!("s"), &json!("MCP_APPROVALS_CLEARED")), "{r}");
        assert_eq!(list(), ["mcp__t__a"]);
        assert!(ctx.deps.engine.config().extra_auto_approved.is_empty(), "the engine has the new list");
        allow();
        let r = uninstall(&ctx, &json!({ "name": "pack", "removeServers": true })).await.unwrap();
        assert_eq!((&r["mcpServersRemoved"], &r["notices"][0]["servers"]), (&json!(["s"]), &json!(["s"])), "{r}");
        assert_eq!(list(), ["mcp__t__a"]);
        assert!(ctx.deps.engine.config().extra_auto_approved.is_empty());
    }

    /// S2-302: the same is said when only the server's own entry had approvals.
    #[tokio::test]
    async fn approvals_of_the_entry_itself_are_named_by_a_plugin_import_and_uninstall() {
        let ctx = super::super::polymind_studio::tests::test_ctx().await;
        let home = tempfile::tempdir().unwrap();
        ctx.deps.engine.set_home_dir(Some(home.path().to_path_buf()));
        let dir = home.path().join(".polymind/plugins/pack");
        write(&dir.join(".claude-plugin/plugin.json"), &json!({ "name": "pack" }).to_string());
        write(&dir.join(".mcp.json"), &json!({ "mcpServers": { "s": { "command": "definitely-not-installed", "disabled": true } } }).to_string());
        let approved = || async {
            let old = mcp_configs(&ctx).await.into_iter().find(|c| c.name == "s");
            let transport = McpTransport::Stdio { command: "definitely-not-installed".into(), args: vec![], env: Default::default() };
            let c = old.unwrap_or(McpServerConfig { name: "s".into(), transport, enabled: false, auto_approve: vec![], timeout_secs: None, catalog_id: None });
            ctx.deps.mcp.save(McpServerConfig { auto_approve: vec!["a".into()], ..c }).await.unwrap();
        };
        approved().await;
        mcp_preview(&ctx, &json!({ "plugin": "pack" })).await.unwrap();
        let r = mcp_import(&ctx, &json!({ "plugin": "pack", "names": ["s"], "confirmed": true, "confirmedCommands": ["definitely-not-installed"], "overwrite": true })).await.unwrap();
        assert_eq!((&r["servers"][0]["name"], &r["notices"][0]["servers"]), (&json!("s"), &json!(["s"])), "{r}");
        approved().await;
        let r = uninstall(&ctx, &json!({ "name": "pack", "removeServers": true })).await.unwrap();
        assert_eq!((&r["mcpServersRemoved"], &r["notices"][0]["servers"]), (&json!(["s"]), &json!(["s"])), "{r}");
    }

    #[test]
    fn git_urls_are_restricted() {
        assert!(valid_git_url("https://github.com/a/b.git").is_ok());
        assert_eq!(valid_git_url("anthropics/knowledge-work-plugins").unwrap(), "https://github.com/anthropics/knowledge-work-plugins.git");
        for bad in ["https://user:secret@github.com/a/b.git", "https://@github.com/a/b", "https:///a/b", "file:///etc", "ssh://git@x/y", "git@github.com:a/b.git", "-oProxyCommand=x", "ext::sh -c id", "http://x/y", "https://h/a/b.git?token=x", "https://h/a/b#t", "https://a b/c", "a/b/c", "", "../x"] {
            assert!(valid_git_url(bad).is_err(), "{bad}");
        }
        assert!(valid_ref("main").is_ok() && valid_ref("v1.2/x").is_ok());
        assert!(valid_ref("--upload-pack=x").is_err() && valid_ref("a b").is_err());
    }

    #[test]
    fn errors_follow_the_language_and_carry_a_code() {
        let e = || RpcError::from(PmError::Invalid(format!("{}: a plugin named 'x' is already installed from another source; remove it first or replace it", sk::NAME_TAKEN)));
        let en = worded(e(), false);
        assert!(en.message.starts_with("already installed"), "{en}");
        assert_eq!(en.details.unwrap()["code"], "NAME_TAKEN");
        assert_eq!(worded(e(), true).message, "'x' adlı bir eklenti başka bir kaynaktan zaten kurulu; önce onu kaldırın ya da yerine geçmesini seçin.");
        // an unknown text and an existing code stay as they are
        assert_eq!(worded(RpcError::invalid("something else"), true).message, "something else");
        assert_eq!(worded(RpcError::invalid("folder not found: /x").with_detail_code("mine"), true).details.unwrap()["code"], "mine");
    }

    #[test]
    fn subdir_cannot_escape() {
        let base = std::env::temp_dir();
        assert!(join_subdir(&base, Some("../x")).is_err());
        assert!(join_subdir(&base, Some("/abs")).is_err());
        assert!(join_subdir(&base, None).is_ok());
    }
}
