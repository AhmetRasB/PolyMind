//! `polymind.roles.*`: permission roles. A role is an auto-approve matrix plus a tool allowlist.
//!
//! * assigned to an **agent**: the agent's tool allowlist becomes the role's (the engine only offers those tools to
//!   that agent), and the role's matrix is set on the agent's sessions (existing ones now, new ones when they are made);
//! * assigned to a **project**: the matrix is set on the project's sessions the same way;
//! * assigned as the **global** default: it becomes the app-wide auto-approve matrix.
//!
//! A chat whose rules the user chose (a permission mode, or a switch of its own) keeps them: no role is put over them, and
//! taking a role away or changing it leaves them. Who set the rules of a chat is noted next to it (`sessions::RulesFrom`).
//!
//! A chat opened by its folder belongs to the closest registered project above it. That is looked up when the chat gets its
//! role, and the project is noted with the rules: the chat keeps that role while its folder cannot be found (a missing
//! link, a drive that is not there), and also when a closer project is registered later. Only a role put on the closer
//! project replaces it, and when that one goes the earlier one is back. A change of the roles touches only the chats whose
//! role it changes.
//!
//! The same goes for the global rules: what the user changes in the approvals settings while the global role is on is
//! noted next to the assignment (`byHand`) and stays when the role goes.
//!
//! Roles never carry YOLO: "approve everything including dangerous actions" stays a deliberate, acknowledged switch in
//! the approvals settings. Taking a role away, editing or deleting it never turns YOLO on either, for every chat or for
//! one, whatever was stored before the role; the answer says so.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use pm_types::{AgentProfile, AutoApprove, SessionMeta};
use serde_json::{json, Map, Value};

use super::{kv_object, kv_put};
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::methods::feat_channels::{hidden_in_text, nothing_to_see, WRONG_TYPE};
use crate::methods::sessions::{inherit_rules_from, is_internal, only_fields, project_not_found, rules_from, rules_lock, set_rules_from, unknown_field, RulesFrom};
use crate::translate::prefers_turkish;
use crate::wire::*;

const KV_ROLES: &str = "access/roles";
const KV_ASSIGN: &str = "access/role-assign";

const READ_TOOLS: &[&str] = &["read_file", "list_dir", "glob", "grep", "todo_write"];
const CODER_EXTRA: &[&str] = &["write_file", "edit_file", "bash", "bash_output", "kill_job", "web_fetch", "web_search", "spawn_agent", "run_parallel"];

/// Most characters in the name of a role.
const NAME_MAX: usize = 60;

/// A refusal in the language of the window that asked, with its stable code.
fn refuse(ctx: &UiCtx, code: &'static str, en: impl Into<String>, tr: impl Into<String>) -> RpcError {
    RpcError::invalid(if prefers_turkish(ctx) { tr.into() } else { en.into() }).with_detail_code(code)
}

fn unknown_role(ctx: &UiCtx) -> RpcError {
    refuse(ctx, "ROLE_NOT_FOUND", "unknown role", "Bu rol artık yok.")
}

#[derive(Clone)]
pub(crate) struct Role {
    pub id: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
    pub aa: AutoApprove,
    pub tools: Vec<String>,
}

impl Role {
    fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "description": self.description,
            "builtin": self.builtin,
            "autoApprove": serde_json::to_value(&self.aa).unwrap_or(Value::Null),
            "tools": self.tools,
            "allTools": self.tools.is_empty(),
        })
    }
}

fn no_yolo(mut a: AutoApprove) -> AutoApprove {
    a.yolo = false;
    a
}

pub(crate) fn builtin_roles() -> Vec<Role> {
    let read_only = AutoApprove { read_project: true, notify: true, ..off() };
    let coder = AutoApprove { read_project: true, edit_project: true, execute_safe: true, notify: true, ..off() };
    // Everything a person can switch on, except YOLO: dangerous actions (rm -rf, force push...) still ask.
    let full = AutoApprove {
        read_project: true,
        read_all: true,
        edit_project: true,
        edit_all: true,
        execute_safe: true,
        execute_all: true,
        browser: true,
        network: true,
        mcp: true,
        notify: true,
        ..off()
    };
    let mut coder_tools: Vec<String> = READ_TOOLS.iter().map(|s| s.to_string()).collect();
    coder_tools.extend(CODER_EXTRA.iter().map(|s| s.to_string()));
    vec![
        Role { id: "read-only".into(), name: "Read-only".into(), description: "Looks at files and searches; changes nothing.".into(), builtin: true, aa: read_only, tools: READ_TOOLS.iter().map(|s| s.to_string()).collect() },
        Role { id: "coder".into(), name: "Coder".into(), description: "Reads and edits inside the project and runs safe commands.".into(), builtin: true, aa: coder, tools: coder_tools },
        Role { id: "full".into(), name: "Full".into(), description: "Every tool, every toggle on. Dangerous actions still ask.".into(), builtin: true, aa: full, tools: vec![] },
    ]
}

/// Everything off (the built-in `Default` has project reads on).
fn off() -> AutoApprove {
    AutoApprove {
        read_project: false,
        read_all: false,
        edit_project: false,
        edit_all: false,
        execute_safe: false,
        execute_all: false,
        browser: false,
        network: false,
        mcp: false,
        mcp_tool_allowlist: vec![],
        notify: true,
        yolo: false,
    }
}

async fn custom_roles(ctx: &UiCtx) -> Vec<Role> {
    let m = kv_object(ctx, KV_ROLES).await;
    let mut out: Vec<Role> = m
        .values()
        .filter_map(|v| {
            let aa: AutoApprove = serde_json::from_value(v.get("autoApprove")?.clone()).ok()?;
            let id = v.get("id")?.as_str()?.to_string();
            Some(Role {
                // a name saved before the name rule: what can be seen of it
                name: pm_remote_proto::names::clean_name(v.get("name")?.as_str()?, NAME_MAX).unwrap_or_else(|| format!("({})", if nothing_to_see(&id) { "?" } else { &id })),
                id,
                description: v.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                builtin: false,
                aa: no_yolo(aa),
                tools: v.get("tools").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
            })
        })
        .collect();
    out.sort_by_key(|r| r.name.to_lowercase());
    out
}

pub(crate) async fn all_roles(ctx: &UiCtx) -> Vec<Role> {
    let mut v = builtin_roles();
    v.extend(custom_roles(ctx).await);
    v
}

async fn role_by_id(ctx: &UiCtx, id: &str) -> Option<Role> {
    all_roles(ctx).await.into_iter().find(|r| r.id == id)
}

/// Case-blind name comparison that also folds non-ASCII letters ("İş" and "iş", "Ünal" and "ünal").
fn same_name(a: &str, b: &str) -> bool {
    let fold = |s: &str| s.trim().chars().flat_map(|c| if c == 'İ' { 'i'.to_lowercase() } else { c.to_lowercase() }).collect::<String>();
    fold(a) == fold(b)
}

fn slug(name: &str) -> String {
    let s: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    s.chars().take(40).collect()
}

/// `{agents:{id:{roleId,previousTools}}, projects:{id:{roleId}}, global:{roleId,previous,byHand?}}`.
async fn assignments(ctx: &UiCtx) -> Map<String, Value> {
    let mut m = kv_object(ctx, KV_ASSIGN).await;
    for k in ["agents", "projects"] {
        if !m.get(k).is_some_and(Value::is_object) {
            m.insert(k.into(), json!({}));
        }
    }
    m
}

fn tool_catalog(ctx: &UiCtx) -> Vec<Value> {
    let reg: Arc<dyn pm_types::ToolRegistry> = match &ctx.deps.tools {
        Some(t) => t.clone(),
        None => ctx.deps.mcp.clone(),
    };
    let mut names: Vec<String> = reg.specs().into_iter().map(|s| s.name).collect();
    // Orchestration tools the engine adds itself.
    for n in ["spawn_agent", "run_parallel", "council", "switch_mode"] {
        if !names.iter().any(|x| x == n) {
            names.push(n.to_string());
        }
    }
    names.sort();
    names.into_iter().map(|n| json!({ "name": n, "mcp": n.starts_with("mcp__") })).collect()
}

pub(super) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let roles = all_roles(ctx).await;
    let asg = assignments(ctx).await;
    let agents = ctx.load_agents().await;
    let projects = ctx.deps.store.list_projects().await?;
    let a_map = asg.get("agents").and_then(Value::as_object).cloned().unwrap_or_default();
    let p_map = asg.get("projects").and_then(Value::as_object).cloned().unwrap_or_default();
    let role_of = |m: &Map<String, Value>, id: &str| m.get(id).and_then(|v| v.get("roleId")).and_then(Value::as_str).filter(|r| roles.iter().any(|x| x.id == *r)).map(str::to_string);
    let agent_rows: Vec<Value> = agents
        .iter()
        .map(|a| json!({ "id": a.id, "handle": a.handle, "name": a.name, "builtin": a.builtin, "toolCount": a.tools.len(), "allTools": a.tools.is_empty(), "roleId": role_of(&a_map, &a.id) }))
        .collect();
    let project_rows: Vec<Value> = projects.iter().map(|p| json!({ "id": p.id, "name": p.name, "path": p.path.display().to_string(), "roleId": role_of(&p_map, &p.id) })).collect();
    let global = asg.get("global").and_then(|v| v.get("roleId")).and_then(Value::as_str).filter(|r| roles.iter().any(|x| x.id == *r)).map(str::to_string);
    Ok(json!({
        "roles": roles.iter().map(Role::to_value).collect::<Vec<_>>(),
        "agents": agent_rows,
        "projects": project_rows,
        "globalRoleId": global,
        "globalAutoApprove": serde_json::to_value(ctx.deps.engine.config().auto_approve).unwrap_or(Value::Null),
        "tools": tool_catalog(ctx),
    }))
}

fn wrong_type(ctx: &UiCtx, k: &str) -> RpcError {
    refuse(ctx, WRONG_TYPE, format!("{k} has a value of the wrong type"), format!("{k} türü yanlış bir değer içeriyor"))
}

/// A setting of the wrong type is refused. For the tools this matters most: a list that could not be read counted as
/// empty, and an empty list means every tool.
fn check_types(ctx: &UiCtx, p: &Value) -> Result<(), RpcError> {
    let wrong = |k: &str| {
        p.get(k).is_some_and(|v| match k {
            "tools" => !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
            "autoApprove" => !v.is_object(),
            _ => !v.is_null() && !v.is_string(),
        })
    };
    ["id", "name", "description", "tools", "autoApprove"].into_iter().find(|k| wrong(k)).map_or(Ok(()), |k| Err(wrong_type(ctx, k)))
}

pub(super) async fn save(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    only_fields(ctx, p, &["id", "name", "description", "autoApprove", "tools"])?;
    check_types(ctx, p)?;
    let name = p_str(p, "name").ok_or_else(|| refuse(ctx, "name_required", "name required", "Bir ad yazın."))?;
    if name.chars().count() > NAME_MAX {
        return Err(refuse(ctx, "name_too_long", format!("The name is too long ({NAME_MAX} characters at most)."), format!("Ad çok uzun (en çok {NAME_MAX} karakter).")));
    }
    if pm_remote_proto::names::valid_name(name, NAME_MAX).is_none() {
        return Err(crate::methods::users::hidden_chars_error(prefers_turkish(ctx)));
    }
    let description = p_str(p, "description").unwrap_or("");
    if hidden_in_text(description) {
        return Err(refuse(ctx, "ROLE_BAD_DESCRIPTION", "The description contains invisible or text-direction characters.", "Açıklamada görünmeyen ya da yazı yönünü değiştiren karakterler var."));
    }
    let description: String = description.chars().take(300).collect();
    // Switches not mentioned stay off (the default matrix only has "read in the project" on).
    let mut base = serde_json::to_value(AutoApprove { read_project: false, ..AutoApprove::default() }).unwrap_or(Value::Null);
    if let (Some(b), Some(given)) = (base.as_object_mut(), p.get("autoApprove").and_then(Value::as_object)) {
        for (k, v) in given {
            // a misspelled switch would be dropped and the role saved without it
            if !b.contains_key(k) {
                return Err(unknown_field(ctx, k));
            }
            b.insert(k.clone(), v.clone());
        }
    }
    let aa: AutoApprove = serde_json::from_value(base).map_err(|_| wrong_type(ctx, "autoApprove"))?;
    // answered "ok" and saved without it, the caller would believe the role has it
    if aa.yolo {
        return Err(refuse(ctx, "ROLE_NO_YOLO", "A role cannot turn YOLO on. Turn it on in the approvals settings.", "Bir rol YOLO'yu açamaz. YOLO'yu onay ayarlarından açın."));
    }
    let tools: Vec<String> = p_str_list(p, "tools");
    let unreadable = |t: &String| t.chars().count() > 120 || pm_remote_proto::names::has_hidden(t) || nothing_to_see(t);
    if tools.len() > 300 || tools.iter().chain(&aa.mcp_tool_allowlist).any(unreadable) {
        return Err(refuse(ctx, "ROLE_BAD_TOOLS", "invalid tool list", "Araç listesi geçerli değil."));
    }
    let existing_id = p_str(p, "id");
    if existing_id.is_some_and(|i| builtin_roles().iter().any(|b| b.id == i)) {
        return Err(refuse(ctx, "ROLE_BUILTIN", "built-in roles cannot be changed, make a copy instead", "Hazır roller değiştirilemez; bir kopyasını oluşturun."));
    }
    let _g = ctx.config_lock.lock().await;
    let before = Book::load(ctx).await;
    let mut m = kv_object(ctx, KV_ROLES).await;
    let id = match existing_id {
        Some(i) if m.contains_key(i) => i.to_string(),
        Some(_) => return Err(unknown_role(ctx)),
        None => {
            let base = slug(name);
            let base = if base.is_empty() { "role".to_string() } else { base };
            let mut id = base.clone();
            let mut n = 2;
            while m.contains_key(&id) || builtin_roles().iter().any(|b| b.id == id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            id
        }
    };
    if custom_roles(ctx).await.iter().any(|r| same_name(&r.name, name) && r.id != id) {
        return Err(refuse(ctx, "ROLE_NAME_TAKEN", "a role with this name exists already", "Bu adda bir rol zaten var."));
    }
    m.insert(id.clone(), json!({ "id": id, "name": name, "description": description, "autoApprove": serde_json::to_value(&aa).unwrap_or(Value::Null), "tools": tools }));
    kv_put(ctx, KV_ROLES, m).await?;
    let role = role_by_id(ctx, &id).await.ok_or_else(|| RpcError::invalid("role not saved"))?;
    // Everything that uses this role follows the edit.
    let touched = reapply(ctx, before, &role).await?.changed;
    drop(_g);
    super::changed(ctx, "roles");
    Ok(json!({ "role": role.to_value(), "reapplied": touched }))
}

pub(super) async fn delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    if builtin_roles().iter().any(|b| b.id == id) {
        return Err(refuse(ctx, "ROLE_BUILTIN", "built-in roles cannot be deleted", "Hazır roller silinemez."));
    }
    let _g = ctx.config_lock.lock().await;
    let before = Book::load(ctx).await;
    if before.role(id).is_none() {
        return Err(unknown_role(ctx));
    }
    // Detach it first so no agent is left with the tool list of a role that no longer exists. An agent that was deleted
    // meanwhile only loses its row, otherwise a later role with the same id would silently inherit the assignment.
    let mut asg = before.asg.clone();
    for (kind, key) in [("agent", "agents"), ("project", "projects")] {
        for target in before.targets(key, id) {
            if let Err(e) = detach(ctx, &before, kind, &target, &mut asg).await {
                tracing::warn!("role removed from a {kind} that could not be restored: {}", e.message);
            }
            if let Some(o) = asg.get_mut(key).and_then(Value::as_object_mut) {
                o.remove(&target);
            }
        }
    }
    let mut global_held = false;
    if before.global_role_id() == Some(id) {
        global_held = detach(ctx, &before, "global", "", &mut asg).await?;
    }
    // the chats before the role itself: when that fails the role is still there to be deleted again
    let done = commit(ctx, &before, asg, None).await?;
    let mut m = kv_object(ctx, KV_ROLES).await;
    m.remove(id);
    kv_put(ctx, KV_ROLES, m).await?;
    drop(_g);
    super::changed(ctx, "roles");
    let mut out = json!({ "deleted": id });
    say_yolo_stayed_off(ctx, &mut out, global_held, done.yolo_held);
    Ok(out)
}

/// The roles and who they are assigned to, at one moment.
struct Book {
    asg: Map<String, Value>,
    roles: Vec<Role>,
}

impl Book {
    async fn load(ctx: &UiCtx) -> Book {
        Book { asg: assignments(ctx).await, roles: all_roles(ctx).await }
    }

    fn role(&self, id: &str) -> Option<&Role> {
        self.roles.iter().find(|r| r.id == id)
    }

    /// The role assigned to one agent (`key` = "agents") or project ("projects").
    fn assigned(&self, key: &str, target: &str) -> Option<&Role> {
        self.role(self.asg.get(key)?.get(target)?.get("roleId")?.as_str()?)
    }

    /// Everything of one kind that has this role.
    fn targets(&self, key: &str, role: &str) -> Vec<String> {
        let rows = self.asg.get(key).and_then(Value::as_object);
        rows.map(|o| o.iter().filter(|(_, v)| v.get("roleId").and_then(Value::as_str) == Some(role)).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
    }

    fn global_role_id(&self) -> Option<&str> {
        self.asg.get("global")?.get("roleId")?.as_str()
    }

    /// The global rules were changed by hand since the global role was put on them: they are the user's, not the role's.
    /// Noted by [`note_global_choice`]; other values than the role's show it too (`config.patch` leaves no note).
    fn global_changed_by_hand(&self, now: &AutoApprove) -> bool {
        let noted = self.asg.get("global").and_then(|g| g.get("byHand")).and_then(Value::as_bool) == Some(true);
        self.global_role_id().and_then(|id| self.role(id)).is_some_and(|r| noted || r.aa != *now)
    }

    fn has_project_roles(&self) -> bool {
        self.asg.get("projects").and_then(Value::as_object).is_some_and(|m| !m.is_empty())
    }

    /// The rules a role gives this chat: the role of its agent first, then of its project, then of the project it got its
    /// role from.
    fn own(&self, s: &SessionMeta, homes: &Homes) -> Option<&AutoApprove> {
        let agent = s.agent_profile_id.as_deref().and_then(|a| self.assigned("agents", a));
        let of = |p: Option<&String>| p.and_then(|p| self.assigned("projects", p));
        agent.or_else(|| of(s.project_id.as_ref())).or_else(|| of(homes.get(&s.id))).map(|r| &r.aa)
    }

    /// Like [`Book::own`], and else those of the chats above it: a chat made under another one starts with its rules.
    fn own_or_parents(&self, by_id: &HashMap<String, SessionMeta>, homes: &Homes, s: &SessionMeta) -> Option<&AutoApprove> {
        let mut seen = HashSet::new();
        let mut at = Some(s);
        while let Some(c) = at.filter(|c| seen.insert(c.id.clone())) {
            if let Some(r) = self.own(c, homes) {
                return Some(r);
            }
            at = c.parent_id.as_ref().and_then(|p| by_id.get(p));
        }
        None
    }
}

/// What tells one folder from another: the folder itself, however its path is written.
#[cfg(unix)]
fn folder_key(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(p).ok().filter(|m| m.is_dir()).map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn folder_key(p: &Path) -> Option<String> {
    std::fs::canonicalize(p).ok().filter(|p| p.is_dir()).map(|p| p.to_string_lossy().to_lowercase())
}

/// The project whose folder is `folder` or the closest one above it.
fn project_of_folder(folder: &Path, projects: &[(String, PathBuf)]) -> Option<String> {
    let keys: Vec<_> = projects.iter().map(|(_, p)| folder_key(p)).collect();
    let real = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    real.ancestors().find_map(|at| {
        let key = folder_key(at);
        let same = |i: &usize| projects[*i].1 == at || (key.is_some() && keys[*i] == key);
        (0..projects.len()).find(same).map(|i| projects[i].0.clone())
    })
}

/// Chat id -> the project a chat belongs to, also while its folder cannot be found.
type Homes = HashMap<String, String>;

/// A chat opened by its folder belongs to the project of that folder, and so does one with the id of a project that is
/// gone: name the project in these copies of the chats (the stored ones are left as they are). Returns the project each
/// chat belongs to: the one noted when it got its role as long as that is registered, else the one found now.
async fn fill_projects(ctx: &UiCtx, chats: &mut [SessionMeta]) -> Result<Homes, RpcError> {
    let projects: Vec<(String, PathBuf)> = ctx.deps.store.list_projects().await?.into_iter().map(|p| (p.id, p.path)).collect();
    let known: HashSet<String> = projects.iter().map(|(id, _)| id.clone()).collect();
    let by_folder = |s: &SessionMeta| if s.project_id.as_ref().is_none_or(|p| !known.contains(p)) && !is_internal(s) { s.cwd.clone() } else { None };
    let folders: HashSet<PathBuf> = chats.iter().filter_map(by_folder).collect();
    let find = move || folders.into_iter().filter_map(|f| project_of_folder(&f, &projects).map(|id| (f, id))).collect::<HashMap<_, _>>();
    let found = tokio::task::spawn_blocking(find).await.map_err(|e| RpcError::invalid(e.to_string()))?;
    let mut homes = Homes::new();
    for s in chats {
        if let Some(id) = by_folder(s).and_then(|f| found.get(&f)) {
            s.project_id = Some(id.clone());
        }
        let noted = match s.auto_approve {
            Some(_) => rules_from(ctx, &s.id).await?.and_then(|f| f.project().map(str::to_string)),
            None => None,
        };
        let registered = noted.as_ref().is_some_and(|p| known.contains(p));
        if let Some(home) = if registered { noted } else { s.project_id.clone().or(noted) } {
            homes.insert(s.id.clone(), home);
        }
    }
    Ok(homes)
}

/// Only what both sets of rules allow.
fn stricter(a: &AutoApprove, b: &AutoApprove) -> AutoApprove {
    let both = |f: fn(&AutoApprove) -> bool| (a.yolo || f(a)) && (b.yolo || f(b));
    let list = match (a.yolo, b.yolo) {
        (true, _) => b.mcp_tool_allowlist.clone(),
        (false, true) => a.mcp_tool_allowlist.clone(),
        _ => a.mcp_tool_allowlist.iter().filter(|t| b.mcp_tool_allowlist.contains(t)).cloned().collect(),
    };
    AutoApprove {
        read_project: both(|r| r.read_project),
        read_all: both(|r| r.read_all),
        edit_project: both(|r| r.edit_project),
        edit_all: both(|r| r.edit_all),
        execute_safe: both(|r| r.execute_safe),
        execute_all: both(|r| r.execute_all),
        browser: both(|r| r.browser),
        network: both(|r| r.network),
        mcp: both(|r| r.mcp),
        mcp_tool_allowlist: list,
        notify: a.notify || b.notify,
        yolo: a.yolo && b.yolo,
    }
}

/// The new rules of a chat and the note about who set them.
type Settled = (Option<AutoApprove>, Option<RulesFrom>);

/// What a change of the roles does to one chat. `was` and `now` are the rules a role gives it before and after the change,
/// `global` the global ones. `None`: the chat stays as it is. While YOLO is on for every chat, a chat whose role goes
/// does not go back to following the global rules: it gets them without YOLO, still noted as not the user's choice.
fn settle(current: Option<&AutoApprove>, from: Option<&RulesFrom>, was: Option<&AutoApprove>, now: Option<&AutoApprove>, global: &AutoApprove) -> Option<Settled> {
    let role = |r: &AutoApprove| (Some(r.clone()), Some(RulesFrom::Role(r.clone(), None)));
    let Some(current) = current else { return now.map(role) };
    match from {
        // no role before and none after: this change is not about this chat
        Some(_) if was.is_none() && now.is_none() => None,
        Some(RulesFrom::Role(written, _)) if written == current => {
            let held = (now.is_none() && global.yolo).then(|| no_yolo(global.clone()));
            let now = now.or(held.as_ref());
            (now != Some(current)).then(|| now.map_or((None, None), role))
        }
        // chosen by the user, or changed after the role wrote it
        Some(_) => None,
        // Not noted (a chat from before notes were kept) and just what the role gave: the role's, or the same choice made
        // by the user. It never gets more than it has now, and it does not go back to following the global rules.
        None if was == Some(current) => Some(stricter(current, now.unwrap_or(global))).filter(|s| s != current).map(|s| (Some(s), None)),
        None => None,
    }
}

/// Settle one chat. Call with [`rules_lock`] held. Returns the chat when its rules changed. `yolo_held` counts a chat
/// that lost its role and would run everything unasked if it followed the global rules again. `home`: the project it
/// belongs to, noted with the rules a role gives it.
async fn settle_chat(ctx: &UiCtx, id: &str, home: Option<&String>, was: Option<&AutoApprove>, now: Option<&AutoApprove>, yolo_held: &mut usize) -> Result<Option<SessionMeta>, RpcError> {
    // read again: the list was read before the lock was taken
    let Some(meta) = ctx.deps.store.get_session(id).await? else { return Ok(None) };
    let from = rules_from(ctx, id).await?;
    let global = ctx.deps.engine.config().auto_approve;
    if let (Some(current), Some(was), None, true) = (&meta.auto_approve, was, now, global.yolo) {
        let by_role = match &from {
            Some(RulesFrom::Role(written, _)) => written == current,
            Some(RulesFrom::User) => false,
            None => was == current,
        };
        *yolo_held += usize::from(by_role);
    }
    let Some((rules, mut note)) = settle(meta.auto_approve.as_ref(), from.as_ref(), was, now, &global) else {
        // the same rules, now from the role of another project
        if let (Some(RulesFrom::Role(written, noted)), Some(_)) = (from, home) {
            if noted.as_ref() != home && meta.auto_approve.as_ref() == Some(&written) {
                set_rules_from(ctx, id, Some(&RulesFrom::Role(written, home.cloned()))).await?;
            }
        }
        return Ok(None);
    };
    if let Some(RulesFrom::Role(_, project)) = &mut note {
        *project = home.cloned();
    }
    // The note first: when the second write fails the chat has other rules than the note says and counts as the user's.
    if rules.is_some() {
        set_rules_from(ctx, id, note.as_ref()).await?;
    }
    let read = meta.auto_approve;
    let set = move |m: &mut SessionMeta| {
        let same = m.auto_approve == read;
        if same {
            m.auto_approve = rules;
        }
        same
    };
    match ctx.deps.engine.update_session(id, set).await {
        Ok((meta, true)) => {
            if meta.auto_approve.is_none() {
                set_rules_from(ctx, id, None).await?;
            }
            Ok(Some(meta))
        }
        Ok((_, false)) => Ok(None),
        // deleted meanwhile
        Err(pm_types::PmError::NotFound(_)) => {
            set_rules_from(ctx, id, None).await?;
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// What a change of the roles did to the chats.
#[derive(Default)]
struct Done {
    /// Chats that got other rules.
    changed: usize,
    /// Chats that lost their role while YOLO is on for every chat, and still ask.
    yolo_held: usize,
}

/// Store the assignments and bring every chat in line with them, as one step: a chat made meanwhile gets its role either
/// from here or from [`apply_to_new_session`]. `before` is how it was. Every role change ends here. A chat
/// without rules of its own only gets some when it belongs to `assigned`, the target a role was just put on (`("agents" |
/// "projects", id)`): on any other change it follows the global rules because the user said so. A chat this change gives
/// no other role is left alone.
async fn commit(ctx: &UiCtx, before: &Book, asg: Map<String, Value>, assigned: Option<(&str, &str)>) -> Result<Done, RpcError> {
    let _rules = rules_lock().lock().await;
    kv_put(ctx, KV_ASSIGN, asg).await?;
    let after = Book::load(ctx).await;
    let mut chats = ctx.deps.store.list_sessions(None, true).await?;
    let homes = if before.has_project_roles() || after.has_project_roles() { fill_projects(ctx, &mut chats).await? } else { Homes::new() };
    let by_id: HashMap<String, SessionMeta> = chats.iter().map(|s| (s.id.clone(), s.clone())).collect();
    let mut done = Done::default();
    for s in &chats {
        let member = match assigned {
            Some(("agents", id)) => s.agent_profile_id.as_deref() == Some(id),
            Some((_, id)) => s.project_id.as_deref() == Some(id),
            None => false,
        };
        let (was, now) = match s.auto_approve {
            Some(_) => (before.own_or_parents(&by_id, &homes, s), after.own_or_parents(&by_id, &homes, s)),
            None if member => (None, after.own(s, &homes)),
            None => continue,
        };
        if was == now && !member {
            continue;
        }
        if let Some(meta) = settle_chat(ctx, &s.id, homes.get(&s.id), was, now, &mut done.yolo_held).await? {
            ctx.emit_session_changed(&meta, "patch").await;
            done.changed += 1;
        }
    }
    Ok(done)
}

/// Says in the answer of a call that took a role away that YOLO was not turned on by it: for every chat (`global`), or
/// for the `chats` that had the role while YOLO is on for every chat.
fn say_yolo_stayed_off(ctx: &UiCtx, out: &mut Value, global: bool, chats: usize) {
    out["yoloStayedOff"] = json!(global || chats > 0);
    out["yoloStayedOffChats"] = json!(chats);
    let tr = prefers_turkish(ctx);
    if global {
        out["notice"] = json!(if tr {
            "YOLO kapalı kaldı: bir rolü kaldırmak onu yeniden açmaz. İsterseniz onay ayarlarından açın."
        } else {
            "YOLO stayed off: taking a role away does not turn it back on. Turn it on in the approvals settings if you want it."
        });
    } else if chats > 0 {
        out["notice"] = json!(if tr {
            format!("YOLO açık, ama bu role sahip sohbetlerde kapalı kaldı ({chats}). İsterseniz sohbetin onay ayarlarından açın.")
        } else {
            format!("YOLO is on, but it stayed off in the chats that had this role ({chats}). Turn it on in the approvals settings of a chat if you want it.")
        });
    }
}

/// The user is about to change the global rules. While a global role is on they are the user's from then on, also when
/// they end up equal to the role's. Call with `config_lock` held.
pub(crate) async fn note_global_choice(ctx: &UiCtx) -> Result<(), RpcError> {
    let mut asg = kv_object(ctx, KV_ASSIGN).await;
    let Some(g) = asg.get_mut("global").and_then(Value::as_object_mut) else { return Ok(()) };
    g.insert("byHand".into(), json!(true));
    kv_put(ctx, KV_ASSIGN, asg).await
}

async fn find_agent(ctx: &UiCtx, key: &str) -> Option<AgentProfile> {
    let k = key.trim().trim_start_matches('@').to_lowercase();
    ctx.load_agents().await.into_iter().find(|a| a.id == key || a.handle.to_lowercase() == k)
}

async fn persist_global(ctx: &UiCtx, aa: &AutoApprove) -> Result<(), RpcError> {
    let mut cfg = ctx.deps.engine.config();
    cfg.auto_approve = aa.clone();
    ctx.deps.engine.update_config(cfg);
    let mut settings = kv_object(ctx, KV_SETTINGS).await;
    settings.insert("autoApprove".into(), serde_json::to_value(aa).unwrap_or(Value::Null));
    kv_put(ctx, KV_SETTINGS, settings).await
}

fn bad_kind() -> RpcError {
    RpcError::invalid("target kind must be agent, project or global")
}

/// Put `role` on one target in `asg`, without the chats ([`commit`] does those). Returns the target's id.
async fn attach(ctx: &UiCtx, before: &Book, role: &Role, kind: &str, target: &str, asg: &mut Map<String, Value>) -> Result<String, RpcError> {
    match kind {
        "agent" => {
            let mut a = find_agent(ctx, target).await.ok_or_else(|| RpcError::invalid("unknown agent"))?;
            // Remember the tool list the agent had before any role touched it, to give it back on removal.
            let previous = asg.get("agents").and_then(|m| m.get(&a.id)).and_then(|e| e.get("previousTools")).cloned().unwrap_or_else(|| json!(a.tools));
            a.tools = role.tools.clone();
            ctx.deps.store.upsert_agent(&a).await?;
            if let Some(m) = asg.get_mut("agents").and_then(Value::as_object_mut) {
                m.insert(a.id.clone(), json!({ "roleId": role.id, "previousTools": previous }));
            }
            Ok(a.id)
        }
        "project" => {
            let projects = ctx.deps.store.list_projects().await?;
            let proj = projects.iter().find(|p| p.id == target).ok_or_else(|| project_not_found(ctx, target))?;
            if let Some(m) = asg.get_mut("projects").and_then(Value::as_object_mut) {
                m.insert(proj.id.clone(), json!({ "roleId": role.id }));
            }
            Ok(proj.id.clone())
        }
        "global" => {
            let current = ctx.deps.engine.config().auto_approve;
            let previous = match asg.get("global").and_then(|g| g.get("previous")) {
                Some(p) if !before.global_changed_by_hand(&current) => p.clone(),
                _ => serde_json::to_value(&current).unwrap_or(Value::Null),
            };
            persist_global(ctx, &role.aa).await?;
            asg.insert("global".into(), json!({ "roleId": role.id, "previous": previous }));
            Ok(String::new())
        }
        _ => Err(bad_kind()),
    }
}

/// Take the role off one target in `asg`: the agent gets its old tool list back, the global matrix returns to what it was
/// unless it was changed by hand since, and never with YOLO. The chats are left to [`commit`]. `true`: YOLO was on for
/// every chat before the role and is off now.
async fn detach(ctx: &UiCtx, before: &Book, kind: &str, target: &str, asg: &mut Map<String, Value>) -> Result<bool, RpcError> {
    match kind {
        "agent" => {
            let mut a = find_agent(ctx, target).await.ok_or_else(|| RpcError::invalid("unknown agent"))?;
            if let Some(e) = asg.get_mut("agents").and_then(Value::as_object_mut).and_then(|m| m.remove(&a.id)) {
                a.tools = p_str_list(&e, "previousTools");
                ctx.deps.store.upsert_agent(&a).await?;
            }
        }
        "project" => {
            let removed = asg.get_mut("projects").and_then(Value::as_object_mut).and_then(|m| m.remove(target));
            // a project that is gone may still have its row
            if removed.is_none() && !ctx.deps.store.list_projects().await?.iter().any(|p| p.id == target) {
                return Err(project_not_found(ctx, target));
            }
        }
        "global" => {
            let by_hand = before.global_changed_by_hand(&ctx.deps.engine.config().auto_approve);
            let previous = asg.remove("global").and_then(|g| serde_json::from_value::<AutoApprove>(g.get("previous")?.clone()).ok());
            let Some(prev) = previous else { return Ok(false) };
            let had_yolo = prev.yolo;
            if !by_hand {
                persist_global(ctx, &no_yolo(prev)).await?;
            }
            return Ok(had_yolo && !ctx.deps.engine.config().auto_approve.yolo);
        }
        _ => return Err(bad_kind()),
    }
    Ok(false)
}

/// After a role was edited: bring every agent / project / global target that uses it up to date.
async fn reapply(ctx: &UiCtx, before: Book, role: &Role) -> Result<Done, RpcError> {
    let mut asg = before.asg.clone();
    for id in before.targets("agents", &role.id) {
        // an agent that is gone keeps its row until the role is removed
        let _ = attach(ctx, &before, role, "agent", &id, &mut asg).await;
    }
    if before.global_role_id() == Some(role.id.as_str()) && !before.global_changed_by_hand(&ctx.deps.engine.config().auto_approve) {
        attach(ctx, &before, role, "global", "", &mut asg).await?;
    }
    commit(ctx, &before, asg, None).await
}

pub(super) async fn assign(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let role_id = p_str(p, "roleId").ok_or_else(|| RpcError::invalid("roleId required"))?;
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (agent | project | global)"))?;
    let target = if kind == "global" { "" } else { p_str(p, "target").ok_or_else(|| RpcError::invalid("target required"))? };
    let _g = ctx.config_lock.lock().await;
    let role = role_by_id(ctx, role_id).await.ok_or_else(|| unknown_role(ctx))?;
    let before = Book::load(ctx).await;
    let mut asg = before.asg.clone();
    let id = attach(ctx, &before, &role, kind, target, &mut asg).await?;
    let assigned = match kind {
        "agent" => Some(("agents", id.as_str())),
        "project" => Some(("projects", id.as_str())),
        _ => None,
    };
    let n = commit(ctx, &before, asg, assigned).await?.changed;
    drop(_g);
    super::changed(ctx, "roles");
    Ok(json!({ "roleId": role.id, "kind": kind, "target": target, "sessionsUpdated": n }))
}

pub(super) async fn unassign(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (agent | project | global)"))?;
    let target = if kind == "global" { "" } else { p_str(p, "target").ok_or_else(|| RpcError::invalid("target required"))? };
    let _g = ctx.config_lock.lock().await;
    let before = Book::load(ctx).await;
    let mut asg = before.asg.clone();
    let global_held = detach(ctx, &before, kind, target, &mut asg).await?;
    let done = commit(ctx, &before, asg, None).await?;
    drop(_g);
    super::changed(ctx, "roles");
    let mut out = json!({ "kind": kind, "target": target });
    say_yolo_stayed_off(ctx, &mut out, global_held, done.yolo_held);
    Ok(out)
}

/// New chats that got the role of their agent or project already (`<boot id>/<chat id>`). A role is put on a new chat
/// once: after that the user may take the rules off it again. Only changed with [`rules_lock`] held.
fn settled() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// When this server started (epoch ms).
fn started_ms(ctx: &UiCtx) -> i64 {
    now() - ctx.started.elapsed().as_millis() as i64 - 1
}

/// Something about this chat was announced. A chat made without a call of a window (an automation, a channel, a webhook)
/// is announced like any change, not as "created": it is new when it was made since the server started and has not been
/// looked at yet.
pub(super) async fn on_session_announced(ctx: &UiCtx, session_id: &str, created: bool) {
    if let Some(meta) = put_role_on_new(ctx, session_id, if created { i64::MIN } else { started_ms(ctx) }).await {
        ctx.emit_session_changed(&meta, "patch").await;
    }
}

/// Look at every chat made since the server started: those made before anybody listened, or whose event was missed.
pub(super) async fn catch_up(ctx: &UiCtx) {
    let since = started_ms(ctx);
    match ctx.deps.store.list_sessions(None, true).await {
        Ok(all) => {
            for s in all.iter().filter(|s| s.created_at >= since) {
                on_session_announced(ctx, &s.id, false).await;
            }
        }
        Err(e) => tracing::warn!("the roles of new chats could not be checked: {e}"),
    }
}

/// A session was just created: give it the role policy of its agent (first) or project. A session that already has
/// its own matrix (made with an explicit permission mode) is left alone. Call it before the chat is announced and before
/// its first run.
pub(crate) async fn apply_to_new_session(ctx: &UiCtx, session_id: &str) {
    put_role_on_new(ctx, session_id, i64::MIN).await;
}

/// The chat when it got other rules. One made before `since` is not new: it is left alone.
async fn put_role_on_new(ctx: &UiCtx, session_id: &str, since: i64) -> Option<SessionMeta> {
    let mark = format!("{}/{session_id}", ctx.boot_id);
    let seen = || settled().lock().unwrap_or_else(|e| e.into_inner()).contains(&mark);
    if seen() {
        return None;
    }
    let r = async {
        let _rules = rules_lock().lock().await;
        if seen() {
            return Ok(None);
        }
        let Some(meta) = ctx.deps.store.get_session(session_id).await? else { return Ok(None) };
        let changed = if meta.created_at < since { None } else { settle_new(ctx, meta).await? };
        settled().lock().unwrap_or_else(|e| e.into_inner()).insert(mark.clone());
        Ok::<_, RpcError>(changed)
    };
    r.await.unwrap_or_else(|e| {
        tracing::warn!("the role of a new chat could not be applied: {}", e.message);
        None
    })
}

async fn settle_new(ctx: &UiCtx, meta: SessionMeta) -> Result<Option<SessionMeta>, RpcError> {
    inherit_rules_from(ctx, &meta).await?;
    let book = Book::load(ctx).await;
    // the chat, then those above it
    let mut line = vec![meta];
    while let Some(up) = line.last().and_then(|c| c.parent_id.clone()).filter(|p| line.iter().all(|c| c.id != *p)) {
        let Some(chat) = ctx.deps.store.get_session(&up).await? else { break };
        line.push(chat);
    }
    let homes = if book.has_project_roles() { fill_projects(ctx, &mut line).await? } else { Homes::new() };
    let meta = line.remove(0);
    let above: HashMap<String, SessionMeta> = line.into_iter().map(|c| (c.id.clone(), c)).collect();
    let now = if meta.auto_approve.is_some() { book.own_or_parents(&above, &homes, &meta) } else { book.own(&meta, &homes) };
    settle_chat(ctx, &meta.id, homes.get(&meta.id), None, now, &mut 0).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_roles_never_carry_yolo_and_nest() {
        let r = builtin_roles();
        assert_eq!(r.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["read-only", "coder", "full"]);
        assert!(r.iter().all(|x| !x.aa.yolo));
        let (ro, coder, full) = (&r[0], &r[1], &r[2]);
        assert!(ro.aa.read_project && !ro.aa.edit_project && !ro.aa.execute_safe && !ro.aa.network);
        assert!(coder.aa.edit_project && coder.aa.execute_safe && !coder.aa.execute_all);
        assert!(full.aa.edit_all && full.aa.execute_all && full.aa.network && full.aa.mcp);
        // read-only offers no tool that writes or runs commands
        assert!(!ro.tools.iter().any(|t| ["write_file", "edit_file", "bash"].contains(&t.as_str())));
        assert!(coder.tools.iter().any(|t| t == "edit_file") && full.tools.is_empty());
        // Dangerous never auto-approves, not even for the widest role
        assert!(!full.aa.allows(pm_types::RiskLevel::Dangerous));
    }

    #[test]
    fn role_names_compare_without_case_in_any_script() {
        assert!(same_name("Reviewer", " reviewer "));
        assert!(same_name("İnceleyici", "inceleyici") && same_name("ÜNAL", "ünal"));
        assert!(!same_name("Coder", "Coders"));
    }

    #[test]
    fn a_role_change_never_takes_rules_the_user_chose() {
        let [ro, coder, full] = <[Role; 3]>::try_from(builtin_roles()).ok().unwrap().map(|r| r.aa);
        let guarded = AutoApprove::default();
        assert_eq!(guarded, ro, "the read-only role writes what Guarded writes, so equal rules prove nothing");
        let yolo = AutoApprove { yolo: true, ..guarded.clone() };
        let by_role = |r: &AutoApprove| Some(RulesFrom::Role(r.clone(), None));
        // chosen by the user, or changed after the role wrote it: every change leaves it
        for (was, now) in [(None, Some(&ro)), (Some(&ro), None), (Some(&ro), Some(&full)), (Some(&coder), Some(&ro))] {
            for chosen in [&guarded, &coder, &yolo] {
                assert_eq!(settle(Some(chosen), Some(&RulesFrom::User), was, now, &yolo), None);
            }
            assert_eq!(settle(Some(&guarded), by_role(&coder).as_ref(), was, now, &yolo), None);
        }
        // the role's own: follows it, and goes with it
        assert_eq!(settle(Some(&ro), by_role(&ro).as_ref(), Some(&ro), Some(&coder), &yolo), Some((Some(coder.clone()), by_role(&coder))));
        assert_eq!(settle(None, None, None, Some(&ro), &yolo), Some((Some(ro.clone()), by_role(&ro))));
        assert_eq!(settle(Some(&full), by_role(&full).as_ref(), Some(&full), None, &guarded), Some((None, None)));
        // but not to YOLO: it gets the global rules without it, and keeps them as long as YOLO is on
        let held = settle(Some(&coder), by_role(&coder).as_ref(), Some(&coder), None, &yolo);
        assert_eq!(held, Some((Some(guarded.clone()), by_role(&guarded))));
        assert_eq!(settle(Some(&guarded), by_role(&guarded).as_ref(), None, None, &yolo), None);
        assert_eq!(settle(Some(&guarded), by_role(&guarded).as_ref(), None, None, &coder), None, "a change that is not about this chat");
        // not known who set it: never more than it has, whatever comes after
        assert_eq!(settle(Some(&ro), None, Some(&ro), None, &yolo), None);
        assert_eq!(settle(Some(&ro), None, Some(&ro), Some(&full), &yolo), None);
        assert_eq!(settle(Some(&full), None, Some(&full), None, &guarded), Some((Some(guarded.clone()), None)));
        assert_eq!(settle(Some(&guarded), None, None, Some(&full), &yolo), None);
    }

    #[test]
    fn the_stricter_of_two_rules_allows_what_both_allow() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = AutoApprove { edit_project: true, network: true, mcp_tool_allowlist: list(&["x", "y"]), ..AutoApprove::default() };
        let b = AutoApprove { edit_project: true, browser: true, mcp_tool_allowlist: list(&["y", "z"]), ..AutoApprove::default() };
        let s = stricter(&a, &b);
        assert!(s.read_project && s.edit_project && !s.network && !s.browser && !s.yolo);
        assert_eq!(s.mcp_tool_allowlist, list(&["y"]));
        let yolo = AutoApprove { yolo: true, ..AutoApprove::default() };
        assert_eq!((stricter(&a, &yolo), stricter(&yolo, &a)), (a.clone(), a));
    }

    #[test]
    fn a_folder_belongs_to_the_closest_project_above_it() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("a").join("inner");
        std::fs::create_dir_all(inner.join("deep")).unwrap();
        let projects = vec![("outer".to_string(), dir.path().join("a")), ("inner".to_string(), inner.clone()), ("gone".to_string(), dir.path().join("gone"))];
        let of = |p: PathBuf| project_of_folder(&p, &projects);
        assert_eq!(of(dir.path().join("a")).as_deref(), Some("outer"));
        assert_eq!(of(inner.join("deep")).as_deref(), Some("inner"));
        assert_eq!(of(inner.join("..")).as_deref(), Some("outer"));
        assert_eq!(of(dir.path().to_path_buf()), None);
        // a folder that is not there any more: by its path
        assert_eq!(of(dir.path().join("gone").join("x")).as_deref(), Some("gone"));
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&inner, &link).unwrap();
            assert_eq!(of(link).as_deref(), Some("inner"));
        }
    }

    #[test]
    fn slugs_are_safe() {
        assert_eq!(slug("My  Review/Role!"), "my-review-role");
        assert_eq!(slug("!!!"), "");
    }
}
