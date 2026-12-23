//! `polymind.roles.*`: permission roles. A role is an auto-approve matrix plus a tool allowlist.
//!
//! * assigned to an **agent**: the agent's tool allowlist becomes the role's (the engine only offers those tools to
//!   that agent), and the role's matrix is set on the agent's sessions (existing ones now, new ones when they are made);
//! * assigned to a **project**: the matrix is set on the project's sessions the same way;
//! * assigned as the **global** default: it becomes the app-wide auto-approve matrix.
//!
//! Roles never carry YOLO: "approve everything including dangerous actions" stays a deliberate, acknowledged switch in
//! the approvals settings.

use std::sync::Arc;

use pm_types::{AgentProfile, AutoApprove, SessionMeta};
use serde_json::{json, Map, Value};

use super::{kv_object, kv_put};
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::methods::feat_channels::{hidden_in_text, nothing_to_see, WRONG_TYPE};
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

/// `{agents:{id:{roleId,previousTools}}, projects:{id:{roleId}}, global:{roleId,previous}}`.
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
            b.insert(k.clone(), v.clone());
        }
    }
    let aa: AutoApprove = serde_json::from_value(base).map_err(|_| wrong_type(ctx, "autoApprove"))?;
    let aa = no_yolo(aa);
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
    let touched = reapply(ctx, &role).await;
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
    let role = role_by_id(ctx, id).await.ok_or_else(|| unknown_role(ctx))?;
    // Detach it first so no agent is left with the tool list of a role that no longer exists.
    let asg = assignments(ctx).await;
    for (kind, key) in [("agent", "agents"), ("project", "projects")] {
        let ids: Vec<String> = asg.get(key).and_then(Value::as_object).map(|o| o.iter().filter(|(_, v)| v.get("roleId").and_then(Value::as_str) == Some(id)).map(|(k, _)| k.clone()).collect()).unwrap_or_default();
        for target in ids {
            let _ = detach(ctx, kind, &target).await;
        }
    }
    if asg.get("global").and_then(|v| v.get("roleId")).and_then(Value::as_str) == Some(id) {
        let _ = detach(ctx, "global", "").await;
    }
    // An agent that was deleted meanwhile cannot be detached: drop its row anyway, otherwise a later role with the same
    // id would silently inherit the old assignment.
    let mut left = assignments(ctx).await;
    let mut stale = false;
    for key in ["agents", "projects"] {
        if let Some(o) = left.get_mut(key).and_then(Value::as_object_mut) {
            let before = o.len();
            o.retain(|_, v| v.get("roleId").and_then(Value::as_str) != Some(id));
            stale |= o.len() != before;
        }
    }
    if stale {
        kv_put(ctx, KV_ASSIGN, left).await?;
    }
    let mut m = kv_object(ctx, KV_ROLES).await;
    m.remove(id);
    kv_put(ctx, KV_ROLES, m).await?;
    let _ = role;
    drop(_g);
    super::changed(ctx, "roles");
    Ok(json!({ "deleted": id }))
}

async fn set_sessions_policy(ctx: &UiCtx, sessions: Vec<SessionMeta>, aa: Option<&AutoApprove>, only_if_equal: Option<&AutoApprove>) -> usize {
    let mut n = 0;
    for s in sessions {
        // decided on the record as it is now: the list was read before
        let set = |m: &mut SessionMeta| {
            let current = m.auto_approve.as_ref();
            if only_if_equal.is_some_and(|eq| current != Some(eq)) || current == aa {
                return false;
            }
            m.auto_approve = aa.cloned();
            true
        };
        if let Ok((s, true)) = ctx.deps.engine.update_session(&s.id, set).await {
            ctx.emit_session_changed(&s, "patch").await;
            n += 1;
        }
    }
    n
}

async fn sessions_of_agent(ctx: &UiCtx, agent_id: &str) -> Vec<SessionMeta> {
    ctx.deps.store.list_sessions(None, true).await.unwrap_or_default().into_iter().filter(|s| s.agent_profile_id.as_deref() == Some(agent_id)).collect()
}

async fn sessions_of_project(ctx: &UiCtx, project_id: &str) -> Vec<SessionMeta> {
    ctx.deps.store.list_sessions(Some(project_id), true).await.unwrap_or_default()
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

/// Put `role` on one target. Returns how many existing sessions were updated.
async fn attach(ctx: &UiCtx, role: &Role, kind: &str, target: &str, asg: &mut Map<String, Value>) -> Result<usize, RpcError> {
    match kind {
        "agent" => {
            let mut a = find_agent(ctx, target).await.ok_or_else(|| RpcError::invalid("unknown agent"))?;
            let prev_entry = asg.get("agents").and_then(|m| m.get(&a.id)).cloned();
            // Remember the tool list the agent had before any role touched it, to give it back on removal.
            let previous: Value = match &prev_entry {
                Some(e) if e.get("previousTools").is_some() => e["previousTools"].clone(),
                _ => json!(a.tools),
            };
            a.tools = role.tools.clone();
            ctx.deps.store.upsert_agent(&a).await?;
            let n = set_sessions_policy(ctx, sessions_of_agent(ctx, &a.id).await, Some(&role.aa), None).await;
            if let Some(m) = asg.get_mut("agents").and_then(Value::as_object_mut) {
                m.insert(a.id.clone(), json!({ "roleId": role.id, "previousTools": previous }));
            }
            Ok(n)
        }
        "project" => {
            let projects = ctx.deps.store.list_projects().await?;
            let proj = projects.iter().find(|p| p.id == target).ok_or_else(|| RpcError::invalid("unknown project"))?;
            let n = set_sessions_policy(ctx, sessions_of_project(ctx, &proj.id).await, Some(&role.aa), None).await;
            if let Some(m) = asg.get_mut("projects").and_then(Value::as_object_mut) {
                m.insert(proj.id.clone(), json!({ "roleId": role.id }));
            }
            Ok(n)
        }
        "global" => {
            let current = ctx.deps.engine.config().auto_approve;
            let previous = match asg.get("global") {
                Some(g) if g.get("previous").is_some() => g["previous"].clone(),
                _ => serde_json::to_value(&current).unwrap_or(Value::Null),
            };
            persist_global(ctx, &role.aa).await?;
            asg.insert("global".into(), json!({ "roleId": role.id, "previous": previous }));
            Ok(0)
        }
        _ => Err(RpcError::invalid("target kind must be agent, project or global")),
    }
}

/// Take the role off one target: the agent gets its old tool list back, sessions that still carry exactly the
/// role's matrix go back to following the global setting, the global matrix returns to what it was.
async fn detach(ctx: &UiCtx, kind: &str, target: &str) -> Result<(), RpcError> {
    let mut asg = assignments(ctx).await;
    match kind {
        "agent" => {
            let a = find_agent(ctx, target).await.ok_or_else(|| RpcError::invalid("unknown agent"))?;
            let entry = asg.get("agents").and_then(|m| m.get(&a.id)).cloned();
            if let Some(e) = entry {
                let role = match e.get("roleId").and_then(Value::as_str) {
                    Some(r) => role_by_id(ctx, r).await,
                    None => None,
                };
                if let Some(r) = &role {
                    set_sessions_policy(ctx, sessions_of_agent(ctx, &a.id).await, None, Some(&r.aa)).await;
                }
                let mut a = a;
                a.tools = e.get("previousTools").and_then(Value::as_array).map(|t| t.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                ctx.deps.store.upsert_agent(&a).await?;
                if let Some(m) = asg.get_mut("agents").and_then(Value::as_object_mut) {
                    m.remove(&a.id);
                }
            }
        }
        "project" => {
            let entry = asg.get("projects").and_then(|m| m.get(target)).cloned();
            if let Some(e) = entry {
                if let Some(r) = match e.get("roleId").and_then(Value::as_str) {
                    Some(r) => role_by_id(ctx, r).await,
                    None => None,
                } {
                    set_sessions_policy(ctx, sessions_of_project(ctx, target).await, None, Some(&r.aa)).await;
                }
                if let Some(m) = asg.get_mut("projects").and_then(Value::as_object_mut) {
                    m.remove(target);
                }
            }
        }
        "global" => {
            if let Some(g) = asg.remove("global") {
                if let Some(prev) = g.get("previous").and_then(|v| serde_json::from_value::<AutoApprove>(v.clone()).ok()) {
                    persist_global(ctx, &prev).await?;
                }
            }
        }
        _ => return Err(RpcError::invalid("target kind must be agent, project or global")),
    }
    kv_put(ctx, KV_ASSIGN, asg).await
}

/// After a role was edited: bring every agent / project / global target that uses it up to date.
async fn reapply(ctx: &UiCtx, role: &Role) -> usize {
    let mut asg = assignments(ctx).await;
    let mut targets: Vec<(&str, String)> = vec![];
    for (kind, key) in [("agent", "agents"), ("project", "projects")] {
        if let Some(o) = asg.get(key).and_then(Value::as_object) {
            for (id, v) in o {
                if v.get("roleId").and_then(Value::as_str) == Some(role.id.as_str()) {
                    targets.push((kind, id.clone()));
                }
            }
        }
    }
    if asg.get("global").and_then(|v| v.get("roleId")).and_then(Value::as_str) == Some(role.id.as_str()) {
        targets.push(("global", String::new()));
    }
    let mut n = 0;
    for (kind, id) in targets {
        // The matrix or tool list may have changed: put the new version on the target (sessions included).
        if let Ok(c) = attach(ctx, role, kind, &id, &mut asg).await {
            n += c;
        }
    }
    let _ = kv_put(ctx, KV_ASSIGN, asg).await;
    n
}

pub(super) async fn assign(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let role_id = p_str(p, "roleId").ok_or_else(|| RpcError::invalid("roleId required"))?;
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (agent | project | global)"))?;
    let target = if kind == "global" { "" } else { p_str(p, "target").ok_or_else(|| RpcError::invalid("target required"))? };
    let _g = ctx.config_lock.lock().await;
    let role = role_by_id(ctx, role_id).await.ok_or_else(|| unknown_role(ctx))?;
    let mut asg = assignments(ctx).await;
    let n = attach(ctx, &role, kind, target, &mut asg).await?;
    kv_put(ctx, KV_ASSIGN, asg).await?;
    drop(_g);
    super::changed(ctx, "roles");
    Ok(json!({ "roleId": role.id, "kind": kind, "target": target, "sessionsUpdated": n }))
}

pub(super) async fn unassign(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (agent | project | global)"))?;
    let target = if kind == "global" { "" } else { p_str(p, "target").ok_or_else(|| RpcError::invalid("target required"))? };
    let _g = ctx.config_lock.lock().await;
    detach(ctx, kind, target).await?;
    drop(_g);
    super::changed(ctx, "roles");
    Ok(json!({ "kind": kind, "target": target }))
}

/// A session was just created: give it the role policy of its agent (first) or project. A session that already has
/// its own matrix (made with an explicit permission mode) is left alone.
pub(crate) async fn apply_to_new_session(ctx: &UiCtx, session_id: &str) {
    let Ok(Some(meta)) = ctx.deps.store.get_session(session_id).await else { return };
    if meta.auto_approve.is_some() {
        return;
    }
    let asg = assignments(ctx).await;
    let role_id = meta
        .agent_profile_id
        .as_deref()
        .and_then(|a| asg.get("agents").and_then(|m| m.get(a)))
        .or_else(|| meta.project_id.as_deref().and_then(|p| asg.get("projects").and_then(|m| m.get(p))))
        .and_then(|v| v.get("roleId"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let Some(role_id) = role_id else { return };
    let Some(role) = role_by_id(ctx, &role_id).await else { return };
    let set = move |m: &mut SessionMeta| {
        let free = m.auto_approve.is_none();
        if free {
            m.auto_approve = Some(role.aa);
        }
        free
    };
    if let Ok((meta, true)) = ctx.deps.engine.update_session(session_id, set).await {
        ctx.emit_session_changed(&meta, "patch").await;
    }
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
    fn slugs_are_safe() {
        assert_eq!(slug("My  Review/Role!"), "my-review-role");
        assert_eq!(slug("!!!"), "");
    }
}
